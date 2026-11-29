// SPDX-License-Identifier: MIT OR Apache-2.0
//! Committed retail facts for register-scoped consumers. Each consumer owns its cursor.
use crate::{models::PosConfig, operations, wire};
use erp_sdk::{BigInt, Operation, SearchOptions, prelude::*, serde_json::json};

#[model(name = "pos.register.event", description = "Register Event", rec_name = "kind",
    company_access = parent(edge = "config_id"),
    constraints = [("_register_seq", "unique(config_id,sequence)", "Register event positions must be unique.")])]
pub struct PosRegisterEvent {
    #[field(
        many2one,
        comodel = "pos.config",
        required = true,
        ondelete = "restrict"
    )]
    pub config_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "pos.session",
        required = true,
        ondelete = "restrict"
    )]
    pub session_id: Option<RecId>,
    #[field(integer, required = true)]
    pub sequence: i32,
    #[field(char, required = true)]
    pub kind: Option<Arc<str>>,
    #[field(char, required = true)]
    pub resource_model: Option<Arc<str>>,
    #[field(bigint, required = true)]
    pub resource_id: BigInt,
}

pub(crate) enum Fact {
    Opened,
    Closed,
    CashMoved(i64),
    ReviewRequired(i64),
    Paid(i64),
    Refunded(i64),
}

impl Fact {
    fn resource(self, session_id: i64) -> (&'static str, &'static str, i64) {
        match self {
            Self::Opened => ("shift.opened", "pos.session", session_id),
            Self::Closed => ("shift.closed", "pos.session", session_id),
            Self::CashMoved(id) => ("cash.moved", "pos.cash.event", id),
            Self::ReviewRequired(id) => ("receipt.review_required", "pos.order", id),
            Self::Paid(id) => ("receipt.paid", "pos.order", id),
            Self::Refunded(id) => ("receipt.refunded", "pos.order", id),
        }
    }
}

async fn sequence(row: &Records, tx: &mut Transaction) -> Result<i32> {
    let Cell::Int(position) = row.cell(tx, "sequence").await? else {
        return Err(wire::invalid("Missing POS event sequence."));
    };
    Ok(position)
}

/// Internal to successful commands. Bump the register row before allocating a position so
/// overlapping repeatable-read transactions retry instead of publishing out of commit order.
pub(crate) async fn append(tx: &mut Transaction, shift: &Records, fact: Fact) -> Result<()> {
    let register = shift.related(tx, "config_id").await?;
    operations::advance(&register, tx).await?;
    let register_id = register.int()?;
    let session_id = shift.int()?;
    let journal = shift
        .env()
        .without_default_overrides()
        .sudo(true)
        .records("pos.register.event")?;
    let latest = journal
        .search_with(
            tx,
            &Domain::field("config_id")?.eq(register_id),
            &SearchOptions::new()
                .order("sequence desc")
                .limit(1)
                .fetch_fields(["sequence"]),
        )
        .await?;
    let previous = if latest.is_empty() {
        0
    } else {
        sequence(&latest, tx).await?
    };
    let position = previous
        .checked_add(1)
        .ok_or_else(|| wire::invalid("POS event sequence exhausted."))?;
    let (kind, model, record_id) = fact.resource(session_id);
    journal
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("config_id", Cell::Id(register_id))
                    .set_cell("session_id", Cell::Id(session_id))
                    .set_cell("sequence", Cell::Int(position))
                    .set_cell("kind", Cell::Str(kind.into()))
                    .set_cell("resource_model", Cell::Str(model.into()))
                    .set_cell("resource_id", Cell::BigInt(BigInt::from_i64(record_id))),
            ],
        )
        .await?;
    Ok(())
}

fn page_limit(after: i64, limit: i64) -> Result<usize> {
    if !(0..=i64::from(i32::MAX)).contains(&after) || !(1..=100).contains(&limit) {
        return Err(wire::invalid(
            "Use a nonnegative POS cursor up to 2147483647 and a limit of 1 to 100.",
        ));
    }
    Ok(limit as usize)
}

#[methods(PosConfig, addon = "point_of_sale")]
impl PosConfig {
    #[method]
    #[rpc(effect=read)]
    async fn events_v1(
        this: &RecordSet<PosConfig>,
        tx: &mut Transaction,
        after: i64,
        limit: i64,
    ) -> Result<Value> {
        let limit = page_limit(after, limit)?;
        let register = this.ensure_one()?.as_records();
        register.check_access(tx, Operation::Read).await?;
        let config_id = register.int()?;
        let company_id = wire::relation(register.cell(tx, "company_id").await?)?;
        let matching =
            Domain::field("config_id")?.eq(config_id) & Domain::field("sequence")?.gt(after);
        let rows = this
            .env()
            .records("pos.register.event")?
            .search_with(
                tx,
                &matching,
                &SearchOptions::new()
                    .order("sequence asc")
                    .limit((limit + 1) as u64)
                    .fetch_fields([
                        "sequence",
                        "session_id",
                        "kind",
                        "resource_model",
                        "resource_id",
                        "create_date",
                    ]),
            )
            .await?;
        let mut events = Vec::with_capacity(rows.len().min(limit));
        let mut next = after;
        for row in rows.iter().take(limit) {
            let pos = sequence(&row, tx).await?;
            let Cell::BigInt(id) = row.cell(tx, "resource_id").await? else {
                return Err(wire::invalid("Missing POS event resource."));
            };
            let Cell::DateTime(at) = row.cell(tx, "create_date").await? else {
                return Err(wire::invalid("Missing POS event timestamp."));
            };
            events.push(json!({
                "event_id": format!("pos/{config_id}/{pos}"), "sequence": pos,
                "type": wire::text(row.cell(tx, "kind").await?)?,
                "company_id": company_id, "config_id": config_id, "session_id": wire::relation(row.cell(tx, "session_id").await?)?,
                "occurred_at_ms": at.micros().div_euclid(1000),
                "resource": {"model": wire::text(row.cell(tx, "resource_model").await?)?, "id": id.get()}
            }));
            next = i64::from(pos);
        }
        Ok(operations::response(
            json!({"version": 1, "events": events, "next_cursor": next, "has_more": rows.len() > limit}),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_requests_are_bounded() {
        assert_eq!(page_limit(0, 1).unwrap(), 1);
        assert_eq!(page_limit(i64::from(i32::MAX), 100).unwrap(), 100);
        for (after, limit) in [(-1, 10), (i64::MAX, 10), (0, 0), (0, -1), (0, 101)] {
            assert!(page_limit(after, limit).is_err());
        }
    }

    #[test]
    fn wire_topics_point_to_the_affected_business_record() {
        for (fact, expected) in [
            (Fact::Opened, ("shift.opened", "pos.session", 11)),
            (Fact::Closed, ("shift.closed", "pos.session", 11)),
            (Fact::CashMoved(21), ("cash.moved", "pos.cash.event", 21)),
            (
                Fact::ReviewRequired(31),
                ("receipt.review_required", "pos.order", 31),
            ),
            (Fact::Paid(31), ("receipt.paid", "pos.order", 31)),
            (Fact::Refunded(32), ("receipt.refunded", "pos.order", 32)),
        ] {
            assert_eq!(fact.resource(11), expected);
        }
    }
}
