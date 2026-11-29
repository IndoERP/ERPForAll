// SPDX-License-Identifier: MIT OR Apache-2.0
//! Customer and vendor ranks of partners: how many invoices and credit notes were posted for a
//! partner as a customer, and how many bills and refunds as a vendor.
//!
//! The ranks are stored counters raised when a document is posted, never lowered (a cancelled or
//! reset document keeps its count). A computed search through the invoices would apply the invoice
//! record rules to the reader: a sales user, who cannot read invoices, would find no customer.
//! The counters are written by SQL, because the poster may have no write access on partners.
//! Two postings for the same partner write the same row: under repeatable read the later one fails
//! with a serialization error and `Orm::run` retries its whole posting.

use erp_addon_base::ResPartner;
use erp_sdk::migrations::SemverVersion;
use erp_sdk::prelude::*;

#[extend(ResPartner, addon = "account")]
struct PartnerRank {
    /// Posted customer invoices and credit notes of the partner and of its contacts.
    #[field(
        integer,
        company_dependent = true,
        copy = false,
        string = "Customer Rank"
    )]
    pub customer_rank: i32,
    /// Posted vendor bills and refunds of the partner and of its contacts.
    #[field(
        integer,
        company_dependent = true,
        copy = false,
        string = "Vendor Rank"
    )]
    pub supplier_rank: i32,
}

/// Notify the ORM after SQL has updated the physical maps. Company-dependent reads and their
/// nonstored dependents project the active company's entry. The framework rejects a global stored
/// compute depending on a company property, as its result would expose another company's value.
async fn notify(tx: &mut Transaction, ids: Vec<i64>) -> Result<()> {
    if !ids.is_empty() {
        tx.env()
            .records("res.partner")?
            .browse(ids)?
            .modified_external(tx, &["customer_rank", "supplier_rank"])
            .await?;
    }
    Ok(())
}

/// Count the documents being posted in their issuing company. The SQL returns each affected
/// partner once even if the batch includes multiple companies or both customers and vendors.
///
/// # Errors
///
/// Returns database or dependency-notification errors.
pub async fn increase_ranks(tx: &mut Transaction, move_ids: &[i64]) -> Result<()> {
    if move_ids.is_empty() {
        return Ok(());
    }
    tx.flush().await?;
    let rows = tx
        .query(include_str!("partner_rank/increment.sql"), &[&move_ids])
        .await?;
    let ids = rows.iter().map(|row| row.get::<_, i64>(0)).collect();
    notify(tx, ids).await
}

/// Initialize each company's counts from its posted documents before the addon upgrade.
#[erp_sdk::migration(addon = "account", version = "1.20", stage = post)]
pub async fn backfill_partner_ranks(tx: &mut Transaction, _from: &SemverVersion) -> Result<()> {
    tx.flush().await?;
    let rows = tx
        .query(include_str!("partner_rank/backfill.sql"), &[])
        .await?;
    let ids = rows.iter().map(|row| row.get::<_, i64>(0)).collect();
    notify(tx, ids).await
}
