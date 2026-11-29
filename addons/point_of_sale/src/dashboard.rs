// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::{
    models::PosConfig,
    wire::{amount, relation, text},
};
use erp_sdk::{SearchOptions, prelude::*};

#[methods(PosConfig, addon = "point_of_sale")]
impl PosConfig {
    #[compute(depends=["session_ids","session_ids.state","session_ids.sales","session_ids.refunds","session_ids.cash_difference"],depends_context=["uid","allowed_company_ids"])]
    async fn _dashboard(
        this: &RecordSet<PosConfig>,
        tx: &mut Transaction,
        out: &mut Assign<'_, PosConfig>,
    ) -> Result<()> {
        let sessions = this.env().records("pos.session")?;
        for (idx, reg) in this.as_records().iter().enumerate() {
            let by_register = Domain::field("config_id")?.eq(reg.int()?);
            let latest = SearchOptions::new()
                .limit(1)
                .order("starts_at desc, id desc")
                .fetch_fields(["cashier_id", "state", "sales", "refunds", "cash_difference"]);
            let closed = sessions
                .search_with(
                    tx,
                    &(by_register.clone() & Domain::field("state")?.eq("closed")),
                    &latest,
                )
                .await?;
            let open = sessions
                .search_with(
                    tx,
                    &(by_register.clone() & Domain::field("state")?.eq("open")),
                    &latest,
                )
                .await?;
            let variance = if closed.is_empty() {
                Decimal::ZERO
            } else {
                amount(closed.cell(tx, "cash_difference").await?)?
            };
            let shift = if open.is_empty() {
                let next = sessions
                    .search_with(
                        tx,
                        &(by_register & Domain::field("state")?.eq("scheduled")),
                        &latest.order("starts_at, id"),
                    )
                    .await?;
                if next.is_empty() { closed } else { next }
            } else {
                open
            };
            let (cashier, status, sales, refunds) = if shift.is_empty() {
                (None, "No shift".to_owned(), Decimal::ZERO, Decimal::ZERO)
            } else {
                let id = relation(shift.cell(tx, "cashier_id").await?)?;
                let status = match text(shift.cell(tx, "state").await?)?.as_str() {
                    "open" => "Open",
                    "scheduled" => "Scheduled",
                    "closed" => "Closed",
                    _ => return Err(Error::invariant("Invalid register session state.")),
                };
                (
                    RecId::from_real(id),
                    status.to_owned(),
                    amount(shift.cell(tx, "sales").await?)?,
                    amount(shift.cell(tx, "refunds").await?)?,
                )
            };
            out.set(idx, PosConfig::SHIFT_STATUS, Some(status.into()))?;
            out.set(idx, PosConfig::SHIFT_CASHIER_ID, cashier)?;
            out.set(idx, PosConfig::SHIFT_SALES, sales)?;
            out.set(idx, PosConfig::SHIFT_REFUNDS, refunds)?;
            out.set(idx, PosConfig::LAST_VARIANCE, variance)?;
        }
        Ok(())
    }
}
