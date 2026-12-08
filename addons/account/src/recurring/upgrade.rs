// SPDX-License-Identifier: MIT OR Apache-2.0
//! Upgrade to 1.42: every schedule keeps its periods as records. Periods written before this
//! release are the reserved journals of adopted schedules and get their status; a running
//! schedule that was started before it gets the plan of the periods it has not posted yet.
//! The periods such a schedule already posted are not rebuilt: their journals were not linked.

use erp_addon_base::money::RoundingTable;
use erp_sdk::migrations::SemverVersion;
use erp_sdk::prelude::*;

use super::plan::{self, Planned};
use super::{db, history};
use crate::fiscal::calendar::add_months;

#[erp_sdk::migration(addon = "account", version = "1.42", stage = post)]
pub async fn backfill_recognition_plan(tx: &mut Transaction, _from: &SemverVersion) -> Result<()> {
    tx.flush().await?;
    tx.execute(
        "UPDATE account_recurring_period p \
         SET state = CASE WHEN p.sequence <= e.posted_periods THEN 'posted' ELSE 'planned' END, \
             entry_kind = e.entry_kind \
         FROM account_recurring_entry e \
         WHERE e.id = p.entry_id \
           AND (p.entry_kind IS DISTINCT FROM e.entry_kind OR p.state IS DISTINCT FROM \
                CASE WHEN p.sequence <= e.posted_periods THEN 'posted' ELSE 'planned' END)",
        &[],
    )
    .await?;
    let rows = tx
        .query(
            "SELECT e.id::int8, COALESCE(e.name, '')::text, COALESCE(e.total_amount, 0), \
                    COALESCE(e.total_periods, 0), COALESCE(e.period_months, 0), \
                    COALESCE(e.posted_periods, 0), e.start_date, \
                    COALESCE(e.next_date, e.start_date), e.currency_id::int8, e.entry_kind::text \
             FROM account_recurring_entry e \
             WHERE e.state = 'running' AND e.issued_schedule IS NULL \
               AND COALESCE(e.posted_periods, 0) < e.total_periods \
               AND NOT EXISTS (SELECT 1 FROM account_recurring_period p WHERE p.entry_id = e.id) \
             ORDER BY e.id",
            &[],
        )
        .await?;
    let env = tx.env();
    let uid = env.uid();
    for row in rows {
        let id: i64 = row.try_get(0).map_err(db)?;
        let name: String = row.try_get(1).map_err(db)?;
        let total: Decimal = row.try_get(2).map_err(db)?;
        let periods: i32 = row.try_get(3).map_err(db)?;
        let interval: i32 = row.try_get(4).map_err(db)?;
        let posted: i32 = row.try_get(5).map_err(db)?;
        let start: Date = row.try_get(6).map_err(db)?;
        let next: Date = row.try_get(7).map_err(db)?;
        let currency_id: i64 = row.try_get(8).map_err(db)?;
        let kind: String = row.try_get(9).map_err(db)?;
        let currency = RecId::from_real(currency_id)
            .ok_or_else(|| Error::invariant("Invalid schedule currency id."))?;
        let rounding = RoundingTable::load(&env, tx, &[currency]).await?;
        // The amounts are those of the whole schedule; the dates run on from its next date.
        let remaining = plan::equal(
            total,
            periods,
            interval,
            start,
            rounding.get(currency)?.increment(),
        )
        .and_then(|all| {
            all.into_iter()
                .skip(usize::try_from(posted).unwrap_or(usize::MAX))
                .zip(0i32..)
                .map(|(period, step)| {
                    Ok(Planned {
                        date: add_months(next, interval.saturating_mul(step))?,
                        amount: period.amount,
                    })
                })
                .collect::<Result<Vec<_>>>()
        })
        .map_err(|error| {
            Error::validation(format!(
                "Running schedule {name:?} (id {id}) cannot be planned: {error}"
            ))
        })?;
        history::plan_periods(tx, id, posted + 1, currency_id, &kind, uid, &remaining).await?;
    }
    tx.invalidate_model("account.recurring.period", None).await
}
