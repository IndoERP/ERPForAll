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

use std::collections::BTreeMap;

use erp_addon_base::ResPartner;
use erp_sdk::migrations::SemverVersion;
use erp_sdk::prelude::*;

use crate::invoice::INVOICE_TYPES;

#[extend(ResPartner, addon = "account")]
struct PartnerRank {
    /// Posted customer invoices and credit notes of the partner and of its contacts.
    #[field(integer, default = 0, copy = false, string = "Customer Rank")]
    pub customer_rank: i32,
    /// Posted vendor bills and refunds of the partner and of its contacts.
    #[field(integer, default = 0, copy = false, string = "Vendor Rank")]
    pub supplier_rank: i32,
}

fn db(error: impl std::fmt::Display) -> Error {
    Error::db(format!("The partner ranks could not be read: {error}"))
}

/// Raise the ranks for the invoices among `move_ids`: each invoice, credit note, bill or refund
/// counts once for its partner and once more for the partner's commercial entity when that is
/// another partner. Other entries are ignored. No statement for an empty list; otherwise one
/// SELECT, then one UPDATE when a document qualifies, whatever the number of documents.
///
/// # Errors
///
/// Database errors.
pub async fn increase_ranks(tx: &mut Transaction, move_ids: &[i64]) -> Result<()> {
    if move_ids.is_empty() {
        return Ok(());
    }
    tx.flush().await?;
    let types: Vec<&str> = INVOICE_TYPES.to_vec();
    let rows = tx
        .query(
            "SELECT m.partner_id::int8, COALESCE(p.commercial_partner_id, p.id)::int8, \
             m.move_type::text FROM account_move m JOIN res_partner p ON p.id = m.partner_id \
             WHERE m.id = ANY($1::int8[]) AND m.move_type = ANY($2::text[])",
            &[&move_ids, &types],
        )
        .await?;
    // partner -> (customer documents, vendor documents)
    let mut counts: BTreeMap<i64, (i32, i32)> = BTreeMap::new();
    for row in &rows {
        let partner: i64 = row.try_get(0).map_err(db)?;
        let commercial: i64 = row.try_get(1).map_err(db)?;
        let move_type: String = row.try_get(2).map_err(db)?;
        let customer = match move_type.as_str() {
            "out_invoice" | "out_refund" => true,
            "in_invoice" | "in_refund" => false,
            other => {
                return Err(Error::invariant(format!(
                    "The partner ranks read an entry of type {other}, which is not an invoice."
                )));
            }
        };
        let targets: &[i64] = if commercial == partner {
            &[partner]
        } else {
            &[partner, commercial]
        };
        for id in targets {
            let entry = counts.entry(*id).or_default();
            if customer {
                entry.0 += 1;
            } else {
                entry.1 += 1;
            }
        }
    }
    if counts.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = counts.keys().copied().collect();
    let customer: Vec<i32> = counts.values().map(|c| c.0).collect();
    let vendor: Vec<i32> = counts.values().map(|c| c.1).collect();
    // a counter, not a user edit: write_uid and write_date stay as they are
    tx.execute(
        "UPDATE res_partner r SET customer_rank = COALESCE(r.customer_rank, 0) + u.c, \
         supplier_rank = COALESCE(r.supplier_rank, 0) + u.v \
         FROM unnest($1::int8[], $2::int4[], $3::int4[]) AS u(id, c, v) WHERE r.id = u.id",
        &[&ids, &customer, &vendor],
    )
    .await?;
    tx.invalidate_model("res.partner", Some(&["customer_rank", "supplier_rank"]))
        .await
}

/// Ranks for the documents posted before 1.18: the number of posted customer and vendor documents
/// of each partner, counted as [`increase_ranks`] counts them. The counts are absolute, so running
/// it again changes nothing.
#[erp_sdk::migration(addon = "account", version = "1.18", stage = post)]
pub async fn backfill_partner_ranks(tx: &mut Transaction, _from: &SemverVersion) -> Result<()> {
    // a counter, not a user edit: write_uid and write_date stay as they are
    tx.execute(
        "WITH docs AS ( \
             SELECT t.id, m.move_type FROM account_move m \
             JOIN res_partner p ON p.id = m.partner_id \
             CROSS JOIN LATERAL (VALUES (p.id), \
                 (CASE WHEN p.commercial_partner_id <> p.id THEN p.commercial_partner_id END)) \
                 AS t(id) \
             WHERE m.state = 'posted' AND t.id IS NOT NULL \
               AND m.move_type IN ('out_invoice', 'out_refund', 'in_invoice', 'in_refund') \
         ), counts AS ( \
             SELECT id, \
                    count(*) FILTER (WHERE move_type IN ('out_invoice', 'out_refund'))::int4 AS c, \
                    count(*) FILTER (WHERE move_type IN ('in_invoice', 'in_refund'))::int4 AS v \
             FROM docs GROUP BY id \
         ) \
         UPDATE res_partner r SET customer_rank = COALESCE(n.c, 0), supplier_rank = COALESCE(n.v, 0) \
         FROM res_partner p LEFT JOIN counts n ON n.id = p.id \
         WHERE r.id = p.id \
           AND (r.customer_rank IS DISTINCT FROM COALESCE(n.c, 0) \
                OR r.supplier_rank IS DISTINCT FROM COALESCE(n.v, 0))",
        &[],
    )
    .await?;
    tx.invalidate_model("res.partner", Some(&["customer_rank", "supplier_rank"]))
        .await
}
