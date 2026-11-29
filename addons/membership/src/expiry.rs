// SPDX-License-Identifier: MIT OR Apache-2.0
//! Release outstanding benefits in the program operator's books on the local expiry date.
use crate::{ledger::*, models::Program};
use erp_sdk::{
    jobs::{HandlerRef, JobKindDecl, Schedule, StepArgs, StepOutcome},
    prelude::*,
};
use std::time::Duration;

const WORKER: &str = "membership.user_expiry";
const BATCH: i64 = 100;

erp_sdk::jobs::register_job_kind!(
    MEMBERSHIP_EXPIRY,
    JobKindDecl::new(
        "membership",
        "membership.expire",
        HandlerRef::Step {
            model: "membership.program",
            method: "_expire_due"
        }
    )
    .schedule(Schedule::every(Duration::from_secs(3600), WORKER))
);

/// Keep the expiry worker linked into each binary that runs membership jobs.
pub fn job_kinds() -> &'static [erp_sdk::jobs::JobKindRequirement] {
    std::hint::black_box(&MEMBERSHIP_EXPIRY);
    &REQUIRED
}

const REQUIRED: [erp_sdk::jobs::JobKindRequirement; 1] = [erp_sdk::jobs::JobKindRequirement::new(
    "membership.expire",
    "erp-addon-membership",
)];

pub(crate) async fn expire_voucher(
    tx: &mut Transaction,
    v: &Records,
    program: &Records,
) -> Result<()> {
    let Cell::Date(end) = v.cell(tx, "expires").await? else {
        return Ok(());
    };
    let bal = num(tx, v, "balance").await?;
    if end >= day(tx, program).await? || bal.is_zero() {
        return Ok(());
    }
    let operator = id(tx, program, "manager_id").await?;
    v.write(
        tx,
        RawVals::new()
            .set_cell("balance", Cell::Decimal(Decimal::ZERO))
            .set_cell("reserve_until", Cell::Null)
            .set_cell("reservation", Cell::Null)
            .set_cell("holder_id", Cell::Null)
            .set_cell("holder_company_id", Cell::Null)
            .set_cell("reserved_amount", Cell::Decimal(Decimal::ZERO)),
    )
    .await?;
    let fields = RawVals::new()
        .set_cell("voucher_id", Cell::Id(v.int()?))
        .set_cell("card_id", v.cell(tx, "card_id").await?)
        .set_cell("amount", Cell::Decimal(bal))
        .set_cell("settlement_value", Cell::Decimal(-bal));
    record_for_company(
        tx,
        program,
        "voucher_expiry",
        &format!("EXP/V/{}/{}", v.int()?, end.days()),
        fields,
        operator,
    )
    .await?;
    Ok(())
}

#[methods(Program, addon = "membership")]
impl Program {
    /// The worker receives no business identifiers from callers and runs bounded locked batches.
    #[method]
    async fn _expire_due(
        this: &RecordSet<Program>,
        tx: &mut Transaction,
        _args: StepArgs,
    ) -> Result<StepOutcome> {
        let worker =
            erp_sdk::script::XmlId::parse(WORKER).map_err(|e| Error::invariant(e.to_string()))?;
        let actor = erp_sdk::script::env_ref(tx, this.env(), &worker, true)
            .await?
            .ok_or_else(|| Error::invariant("Missing membership expiry scheduler."))?;
        if actor.model_name() != "res.users" || actor.int()? != this.env().uid() {
            return Err(Error::access(
                "The membership scheduler runs this operation.",
            ));
        }
        // Cross-company processing is confined to due program balances. SKIP LOCKED leaves
        // cards and vouchers currently held at a till available for the next hourly run.
        let env = elevated(this.env());
        let mut count = 0;
        let due_cards = "SELECT c.id::int8 FROM membership_card c JOIN membership_program p ON p.id=c.program_id
            WHERE p.annual_reset AND c.balance>0 AND c.cycle_year>0 AND
            c.cycle_year < EXTRACT(year FROM (CURRENT_TIMESTAMP AT TIME ZONE p.timezone))::int
            ORDER BY c.id LIMIT $1 FOR NO KEY UPDATE OF c SKIP LOCKED";
        let due_vouchers = "SELECT v.id::int8 FROM membership_voucher v JOIN membership_program p ON p.id=v.program_id
            WHERE v.balance>0 AND v.expires < (CURRENT_TIMESTAMP AT TIME ZONE p.timezone)::date
            ORDER BY v.id LIMIT $1 FOR NO KEY UPDATE OF v SKIP LOCKED";
        for (model_name, sql) in [
            ("membership.card", due_cards),
            ("membership.voucher", due_vouchers),
        ] {
            let remaining = BATCH - count;
            if remaining == 0 {
                break;
            }
            let model = env.records(model_name)?;
            for row in tx.query(sql, &[&remaining]).await? {
                let id: i64 = row
                    .try_get(0)
                    .map_err(|e| Error::db("Invalid membership expiry row.").with_source(e))?;
                let benefit = model.browse([id])?;
                let program = benefit.related(tx, "program_id").await?;
                if model_name == "membership.card" {
                    cycle(tx, &benefit, &program).await?;
                } else {
                    expire_voucher(tx, &benefit, &program).await?;
                }
                count += 1;
            }
        }
        let progress = erp_sdk::serde_json::json!({"processed":count});
        Ok(if count == BATCH {
            StepOutcome::more(progress, count as u64, None)
        } else {
            StepOutcome::done(progress, count as u64)
        })
    }
}
