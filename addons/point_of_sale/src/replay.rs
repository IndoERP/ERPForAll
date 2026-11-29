// SPDX-License-Identifier: MIT OR Apache-2.0
//! Durable, bounded admission for disconnected cash registers. Job payloads contain only an inbox ID.
use crate::{
    models::PosSession,
    operations::{advance, response, session_env, state},
    pricing, wire,
};
use erp_sdk::{
    ApiKeyId, ErrorKind,
    auth::apikey_manage::{background_user_key_for, require_background_user_key_for},
    jobs::{EnqueueRequest, HandlerRef, JobKey, JobKindDecl, StepArgs, StepOutcome},
    prelude::*,
    serde_json::{Value as J, json},
};
use std::{collections::BTreeSet, num::NonZeroU32};

const KIND: &str = "point_of_sale.replay_cash";
const MAX_RECEIPTS: usize = 32;
const MAX_ACTIVE_BATCHES: i32 = 256;

erp_sdk::jobs::register_job_kind!(
    REPLAY_CASH,
    JobKindDecl::new(
        "point_of_sale",
        KIND,
        HandlerRef::Step {
            model: "pos.session",
            method: "_replay_cash_step"
        }
    )
    .max_attempts(8)
    .max_concurrency(NonZeroU32::MIN.saturating_add(3))
);

// Internal storage. Access flows through the authenticated shift RPCs below.
#[model(name="pos.replay.batch", description="Offline POS Replay Batch", rec_name="key",
    company_access=parent(edge="session_id"),
    constraints=[("_key","unique(session_id,key)","This shift already has this replay batch."),
                 ("_slot","unique(active_register_id)","A replay is already in progress for this register."),
                 ("_capacity","unique(capacity_slot)","The offline replay queue is full."),
                 ("_valid_slot","CHECK ((capacity_slot IS NULL AND active_register_id IS NULL) OR (capacity_slot IS NOT NULL AND capacity_slot BETWEEN 0 AND 255 AND active_register_id IS NOT NULL))","Invalid replay capacity slot.")])]
pub struct PosReplayBatch {
    #[field(char, required = true, size = 96)]
    pub key: Option<Arc<str>>,
    #[field(
        many2one,
        required = true,
        comodel = "pos.session",
        ondelete = "restrict"
    )]
    pub session_id: Option<RecId>,
    #[field(many2one, comodel = "pos.config", ondelete = "restrict")]
    pub active_register_id: Option<RecId>,
    #[field(integer)]
    pub capacity_slot: Option<i32>,
    #[field(
        many2one,
        required = true,
        comodel = "res.users",
        ondelete = "restrict"
    )]
    pub operator_id: Option<RecId>,
    // Keep the key ID after revocation so a queued page cannot silently become a session job.
    #[field(bigint, groups = ".")]
    pub operator_key: Option<BigInt>,
    #[field(char, required = true, size = 64)]
    pub fingerprint: Option<Arc<str>>,
    #[field(json, groups = ".")]
    pub carts: Option<J>,
    #[field(json, required = true, groups = ".")]
    pub outcomes: Option<J>,
    // Queue rows are removed when they finish. This is an identifier, not a foreign key.
    #[field(bigint, readonly = true)]
    pub job_row: BigInt,
}

fn batch_key(s: &str) -> Result<()> {
    wire::key(&J::String(s.to_owned())).map(|_| ())
}

fn parse_page(payload: &str) -> Result<Vec<J>> {
    let input = wire::json(payload)?;
    let rows = wire::array(&input, MAX_RECEIPTS)?;
    if rows.is_empty() {
        return Err(Error::validation("Send at least one offline receipt."));
    }
    let mut keys = BTreeSet::new();
    for row in rows {
        wire::Cart::validate(row)?;
        if !keys.insert(wire::key(&row["key"])?) {
            return Err(Error::validation(
                "Receipt keys in a replay batch must be unique.",
            ));
        }
        if row["catalog_id"].is_null() || row["expected_total"].is_null() || row["invoice"] == true
        {
            return Err(Error::validation(
                "Offline cash replay requires the original catalog and expected total and cannot issue invoices.",
            ));
        }
        let tenders = wire::array(&row["payments"], 16)?;
        if tenders.is_empty()
            || tenders
                .iter()
                .any(|p| !p["voucher_id"].is_null() || !p["reservation"].is_null())
        {
            return Err(Error::validation(
                "Offline replay accepts cash tenders only.",
            ));
        }
    }
    Ok(rows.to_vec())
}

fn ledger(c: Cell) -> Result<Vec<J>> {
    match c {
        Cell::Json(j) => j
            .as_array()
            .cloned()
            .ok_or_else(|| Error::invariant("Invalid POS replay items.")),
        _ => Err(Error::invariant("Missing POS replay items.")),
    }
}

async fn require_submit_policy(session: &Records, tx: &mut Transaction) -> Result<()> {
    let company = wire::relation(session.cell(tx, "company_id").await?)?;
    session
        .env()
        .records("ir.approval.policy")?
        .call(
            tx,
            "_require_background_call",
            ("pos.session".to_owned(), "submit_v1".to_owned(), company),
        )
        .await
}

async fn find(session: &Records, tx: &mut Transaction, key: &str) -> Result<Records> {
    batch_key(key)?;
    session
        .env()
        .sudo(true)
        .records("pos.replay.batch")?
        .search(
            tx,
            &(Domain::field("session_id")?.eq(session.int()?) & Domain::field("key")?.eq(key)),
        )
        .await
}

pub(crate) async fn has_pending(session: &Records, tx: &mut Transaction) -> Result<bool> {
    let register = wire::relation(session.cell(tx, "config_id").await?)?;
    Ok(!session
        .env()
        .sudo(true)
        .records("pos.replay.batch")?
        .search(
            tx,
            &(Domain::field("session_id")?.eq(session.int()?)
                & Domain::field("active_register_id")?.eq(register)),
        )
        .await?
        .is_empty())
}

// Only project the state of the job attached to this authorized batch.
async fn queue_state(batch: &Records, tx: &mut Transaction) -> Result<String> {
    if batch.cell(tx, "active_register_id").await?.is_null() {
        return Ok("complete".to_owned());
    }
    let Cell::BigInt(id) = batch.cell(tx, "job_row").await? else {
        return Err(Error::invariant("Missing POS replay job ID."));
    };
    let job = batch
        .env()
        .records("ir.job")?
        .browse([id.get()])?
        .exists(tx)
        .await?;
    if job.is_empty() {
        return Ok("interrupted".to_owned());
    }
    wire::text(job.cell(tx, "state").await?)
}

async fn status(batch: &Records, tx: &mut Transaction) -> Result<Value> {
    Ok(response(json!({
        "version":1, "batch_key":wire::text(batch.cell(tx,"key").await?)?,
        "state":queue_state(batch,tx).await?, "outcomes":ledger(batch.cell(tx,"outcomes").await?)?
    })))
}

async fn schedule(batch: &Records, shift: &Records, tx: &mut Transaction) -> Result<()> {
    let register = wire::relation(shift.cell(tx, "config_id").await?)?;
    let job = tx
        .enqueue(
            shift.env(),
            EnqueueRequest::new(KIND)
                .payload(&json!({"batch_id":batch.int()?}))?
                .singleton(JobKey::new(&format!("pos.replay.register:{register}"))?),
        )
        .await?
        .job();
    batch
        .write(
            tx,
            RawVals::new().set_cell("job_row", Cell::BigInt(BigInt::from_i64(job.id()))),
        )
        .await
}

#[methods(PosSession, addon = "point_of_sale")]
impl PosSession {
    #[method]
    #[rpc(effect=write)]
    async fn enqueue_replay_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        batch_key: String,
        payload: String,
    ) -> Result<Value> {
        let shift = this.ensure_one()?.as_records();
        let source_key =
            background_user_key_for(shift.env().principal(), "pos.session", "enqueue_replay_v1")?
                .map(|id| id.get());
        let shift = shift.with_env(session_env(shift, tx, false).await?);
        let carts = parse_page(&payload)?;
        let digest: String = tx
            .query(
                "SELECT encode(sha256(convert_to(($1::text)::jsonb::text, 'UTF8')), 'hex')",
                &[&J::Array(carts.clone()).to_string()],
            )
            .await?
            .first()
            .ok_or_else(|| Error::invariant("Missing POS batch fingerprint."))?
            .try_get(0)
            .map_err(|_| Error::invariant("Invalid POS batch fingerprint."))?;
        let existing = find(&shift, tx, &batch_key).await?;
        if !existing.is_empty() {
            if existing.cell(tx, "fingerprint").await? != Cell::Str(digest.into()) {
                return Err(Error::conflict(
                    "This batch key was already used with different receipts.",
                ));
            }
            return status(&existing, tx).await;
        }
        require_submit_policy(this.ensure_one()?.as_records(), tx).await?;
        if !matches!(state(&shift, tx).await?.as_str(), "open" | "closed") {
            return Err(Error::validation(
                "Replay requires an open or previously closed shift.",
            ));
        }
        let register = wire::relation(shift.cell(tx, "config_id").await?)?;
        tx.flush().await?;
        // Pick any free slot, spreading simultaneous admissions by register. The two UNIQUE
        // indexes arbitrate concurrent inserts even when both transactions saw the same snapshot.
        // A busy reply accepts nothing. Idle capacity is shared by all registers.
        let inserted = tx.query(
            "INSERT INTO pos_replay_batch
             (key,session_id,active_register_id,capacity_slot,operator_id,operator_key,fingerprint,carts,outcomes,job_row,
              create_uid,write_uid,create_date,write_date)
             SELECT $1,$2,$3,slot,$4,$8,$5,$6,'[]'::jsonb,0,$4,$4,now() AT TIME ZONE 'UTC',now() AT TIME ZONE 'UTC'
             FROM generate_series(0,$7::int4-1) AS slots(slot)
             WHERE NOT EXISTS (SELECT 1 FROM pos_replay_batch WHERE active_register_id=$3)
               AND NOT EXISTS (SELECT 1 FROM pos_replay_batch AS b WHERE b.capacity_slot=slots.slot)
             ORDER BY (slot + $7 - ($3::int8 % $7)) % $7 LIMIT 1
             ON CONFLICT DO NOTHING RETURNING id",
            &[&batch_key,&shift.int()?,&register,&shift.env().uid(),&digest,&J::Array(carts),&MAX_ACTIVE_BATCHES,&source_key]).await?;
        let Some(inserted) = inserted.first() else {
            return Ok(response(
                json!({"version":1,"state":"busy","batch_key":batch_key,"retry_after_ms":2000}),
            ));
        };
        let row_id: i64 = inserted
            .try_get(0)
            .map_err(|_| Error::invariant("Invalid replay batch ID."))?;
        let row = shift
            .env()
            .sudo(true)
            .records("pos.replay.batch")?
            .browse([row_id])?;
        // Order admission against shift close (including repeatable-read snapshot races).
        advance(&shift, tx).await?;
        schedule(&row, &shift, tx).await?;
        status(&row, tx).await
    }

    #[method]
    #[rpc(effect=read)]
    async fn replay_status_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        batch_key: String,
    ) -> Result<Value> {
        let s = this.ensure_one()?.as_records();
        let shift = s.with_env(session_env(s, tx, false).await?);
        let batch = find(&shift, tx, &batch_key).await?;
        if batch.is_empty() {
            return Ok(response(
                json!({"version":1,"batch_key":batch_key,"state":"missing","outcomes":[]}),
            ));
        }
        status(&batch, tx).await
    }

    // A cancelled/discarded job may leave partly processed commands. An explicit decision
    // can resume under the original cashier or release the slot with visible cancellations.
    #[method]
    #[rpc(effect=write)]
    async fn recover_replay_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        batch_key: String,
        action: String,
    ) -> Result<Value> {
        let s = this.ensure_one()?.as_records();
        let source_key =
            background_user_key_for(s.env().principal(), "pos.session", "enqueue_replay_v1")?;
        let cancel = match action.as_str() {
            "cancel_remaining" => true,
            "resume" => false,
            _ => return Err(Error::validation("Choose resume or cancel_remaining.")),
        };
        let shift = s.with_env(session_env(s, tx, cancel).await?);
        let batch = find(&shift, tx, &batch_key).await?;
        batch.ensure_one()?;
        batch.lock_for_update(tx, true).await?;
        if queue_state(&batch, tx).await? != "interrupted" {
            return Err(Error::conflict(
                "Only an interrupted replay can be recovered. Manage held or dead jobs in the job queue.",
            ));
        }
        if cancel {
            let mut outcomes = ledger(batch.cell(tx, "outcomes").await?)?;
            let carts = ledger(batch.cell(tx, "carts").await?)?;
            for cart in carts.iter().skip(outcomes.len()) {
                outcomes.push(json!({"key":cart["key"],"state":"cancelled"}));
            }
            finish(&batch, tx, outcomes, true).await?;
        } else {
            if batch.cell(tx, "operator_id").await? != Cell::Id(shift.env().uid()) {
                return Err(Error::access("Resume replay using the original cashier."));
            }
            batch
                .write(
                    tx,
                    RawVals::new().set_cell(
                        "operator_key",
                        source_key
                            .map_or(Cell::Null, |id| Cell::BigInt(BigInt::from_i64(id.get()))),
                    ),
                )
                .await?;
            schedule(&batch, &shift, tx).await?;
        }
        status(&batch, tx).await
    }

    #[method]
    async fn _replay_cash_step(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        args: StepArgs,
    ) -> Result<StepOutcome> {
        let id = wire::id(&args.payload["batch_id"])?;
        let batch = this
            .env()
            .sudo(true)
            .records("pos.replay.batch")?
            .browse([id])?;
        batch.lock_for_update(tx, true).await?;
        if batch.cell(tx, "active_register_id").await?.is_null() {
            return Ok(StepOutcome::done(json!({}), 0));
        }
        if batch.cell(tx, "operator_id").await? != Cell::Id(this.env().uid()) {
            return Err(Error::access(
                "The replay job must run as its submitting cashier.",
            ));
        }
        match batch.cell(tx, "operator_key").await? {
            Cell::Null => {}
            Cell::BigInt(key) => {
                require_background_user_key_for(
                    tx,
                    ApiKeyId::new(key.get())?,
                    "pos.session",
                    "enqueue_replay_v1",
                )
                .await?
            }
            _ => return Err(Error::invariant("Invalid stored operator key.")),
        }
        let shift = this
            .env()
            .records("pos.session")?
            .browse([wire::relation(batch.cell(tx, "session_id").await?)?])?;
        let authorized = session_env(&shift, tx, false).await?;
        require_submit_policy(&shift, tx).await?;
        let shift = shift.with_env(authorized);
        let carts = ledger(batch.cell(tx, "carts").await?)?;
        let mut outcomes = ledger(batch.cell(tx, "outcomes").await?)?;
        let cart = carts
            .get(outcomes.len())
            .ok_or_else(|| Error::invariant("Invalid POS replay position."))?;
        let result = tx
            .savepoint(async |tx| settle_cash(&shift, tx, cart).await)
            .await;
        let outcome = match result {
            Ok(result) => {
                json!({"key":cart["key"],"state":result["state"],"order_id":result["order_id"]})
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::Validation
                        | ErrorKind::UserError
                        | ErrorKind::Missing
                        | ErrorKind::Conflict
                ) =>
            {
                json!({"key":cart["key"],"state":"rejected","message":e.message().chars().take(320).collect::<String>()})
            }
            Err(e) => return Err(e),
        };
        outcomes.push(outcome);
        let done = outcomes.len();
        let left = carts.len() - done;
        finish(&batch, tx, outcomes, left == 0).await?;
        let progress = json!({"processed":done});
        Ok(if left == 0 {
            StepOutcome::done(progress, 1)
        } else {
            StepOutcome::more(progress, 1, Some(left as u64))
        })
    }
}

async fn finish(
    batch: &Records,
    tx: &mut Transaction,
    outcomes: Vec<J>,
    complete: bool,
) -> Result<()> {
    let mut vals = RawVals::new().set_cell("outcomes", Cell::Json(Arc::new(J::Array(outcomes))));
    if complete {
        vals = vals
            .set_cell("active_register_id", Cell::Null)
            .set_cell("capacity_slot", Cell::Null)
            .set_cell("carts", Cell::Null);
    }
    batch.write(tx, vals).await
}

async fn settle_cash(shift: &Records, tx: &mut Transaction, cart: &J) -> Result<J> {
    let existing =
        crate::checkout::lookup(shift.env(), tx, shift.int()?, wire::key(&cart["key"])?).await?;
    if !existing.is_empty() {
        return crate::checkout::replay(&existing, tx, cart).await;
    }
    let register = wire::relation(shift.cell(tx, "config_id").await?)?;
    for tender in wire::array(&cart["payments"], 16)? {
        let method =
            pricing::method(shift.env(), tx, register, wire::id(&tender["method_id"])?).await?;
        if method.cell(tx, "kind").await? != Cell::Str("cash".into()) {
            return Err(Error::validation(
                "Use the online terminal for non-cash payments.",
            ));
        }
    }
    let result: Value = shift.call(tx, "submit_v1", (cart.to_string(),)).await?;
    match result {
        Value::Json(result) => Ok((*result).clone()),
        _ => Err(Error::invariant("Invalid POS submit result.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cart(key: &str) -> J {
        json!({"key":key,"catalog_id":7,"expected_total":"10000","lines":[{"key":"1","product_id":17,"qty":"1"}],"payments":[{"method_id":3,"amount":"10000"}]})
    }

    #[test]
    fn replay_pages_are_bounded_ordered_and_have_unique_receipt_keys() -> Result<()> {
        let carts: Vec<_> = (0..MAX_RECEIPTS).map(|n| cart(&n.to_string())).collect();
        assert_eq!(parse_page(&json!(carts).to_string())?, carts);
        let mut too_many = carts.clone();
        too_many.push(cart("another"));
        for invalid in [
            json!(too_many),
            json!([]),
            json!([cart("r"), cart("r")]),
            json!({}),
        ] {
            assert!(parse_page(&invalid.to_string()).is_err());
        }
        assert!(parse_page(&" ".repeat(256 * 1024 + 1)).is_err());
        assert!(batch_key(&"k".repeat(97)).is_err());
        assert!(batch_key("bad/key").is_err());
        Ok(())
    }

    #[test]
    fn offline_replay_refuses_missing_snapshot_or_total_and_online_only_operations() {
        for (field, value) in [
            ("catalog_id", J::Null),
            ("expected_total", J::Null),
            ("expected_total", json!(10)),
            ("invoice", json!(true)),
            ("payments", json!([])),
            (
                "payments",
                json!([{"method_id":8,"amount":"10000","voucher_id":9}]),
            ),
            (
                "payments",
                json!([{"method_id":8,"amount":"10000","reservation":"reserved"}]),
            ),
            ("actor", json!(1)),
        ] {
            let mut row = cart("k");
            row[field] = value;
            assert!(parse_page(&json!([row]).to_string()).is_err(), "{field}");
        }
    }
}
