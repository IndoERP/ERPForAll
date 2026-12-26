// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the form of a draft payment changes while it is filled: the currency follows the journal,
//! and the payment method the journal and the direction.

use erp_sdk::prelude::*;

use super::AccountPayment;
use super::service::{journal_currency, method_line};
use crate::moves::id_cell;

#[methods(AccountPayment, addon = "account")]
impl AccountPayment {
    /// A new journal brings its currency, else its company's.
    #[onchange("journal_id")]
    async fn _onchange_journal_currency(
        this: &RecordSet<AccountPayment>,
        tx: &mut Transaction,
    ) -> Result<OnchangeResult> {
        let payment = this.as_records();
        let journal = payment.cell(tx, "journal_id").await?;
        if let Some(journal) = id_cell(Some(&journal), "journal_id")?
            && let Some(currency) = journal_currency(tx, this.env(), journal).await?
        {
            payment
                .write_base(
                    tx,
                    RawVals::new().set_cell("currency_id", Cell::Id(currency)),
                )
                .await?;
        }
        Ok(OnchangeResult::none())
    }

    /// The method of another journal or direction gives way to the first one that fits.
    #[onchange("journal_id", "payment_type")]
    async fn _onchange_method_line(
        this: &RecordSet<AccountPayment>,
        tx: &mut Transaction,
    ) -> Result<OnchangeResult> {
        let payment = this.as_records();
        let journal = payment.cell(tx, "journal_id").await?;
        let held = payment.cell(tx, "payment_method_line_id").await?;
        let held = id_cell(Some(&held), "payment_method_line_id")?;
        let line = match (
            id_cell(Some(&journal), "journal_id")?,
            payment.cell(tx, "payment_type").await?,
        ) {
            (Some(journal), Cell::Str(direction)) => {
                method_line(tx, this.env(), journal, &direction, held).await?
            }
            _ => None,
        };
        if line != held {
            payment
                .write_base(
                    tx,
                    RawVals::new()
                        .set_cell("payment_method_line_id", line.map_or(Cell::Null, Cell::Id)),
                )
                .await?;
        }
        Ok(OnchangeResult::none())
    }
}
