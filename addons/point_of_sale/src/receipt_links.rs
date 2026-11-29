// SPDX-License-Identifier: MIT OR Apache-2.0
//! Back-office drill-through follows the cashier's normal receipt access rules.
use erp_sdk::prelude::*;
use std::collections::BTreeMap;

erp_sdk::model_ref!(pub Redemption = "promotion.usage");
erp_sdk::model_ref!(pub MemberEntry = "membership.entry");

#[extend(Redemption, addon = "point_of_sale")]
struct OfferReceipt {
    #[field(
        many2one,
        comodel = "pos.order",
        string = "POS Receipt",
        compute = "_pos_source_order",
        compute_sudo = false,
        groups = "point_of_sale.group_cashier"
    )]
    pos_order_id: Option<RecId>,
}

#[methods(Redemption, addon = "point_of_sale")]
impl OfferReceipt {
    #[compute(depends = ["receipt_key", "company_id"], depends_context = ["uid", "allowed_company_ids"])]
    async fn _pos_source_order(
        this: &RecordSet<Redemption>,
        tx: &mut Transaction,
        out: &mut Assign<'_, Redemption>,
    ) -> Result<()> {
        for (idx, order) in source_orders(this.as_records(), tx, "receipt_key")
            .await?
            .into_iter()
            .enumerate()
        {
            out.set(idx, Self::POS_ORDER_ID, order)?;
        }
        Ok(())
    }
}

#[extend(MemberEntry, addon = "point_of_sale")]
struct MemberReceipt {
    #[field(
        many2one,
        comodel = "pos.order",
        string = "POS Receipt",
        compute = "_pos_source_order",
        compute_sudo = false,
        groups = "point_of_sale.group_cashier"
    )]
    pos_order_id: Option<RecId>,
}

#[methods(MemberEntry, addon = "point_of_sale")]
impl MemberReceipt {
    #[compute(depends = ["name", "company_id", "kind"], depends_context = ["uid", "allowed_company_ids"])]
    async fn _pos_source_order(
        this: &RecordSet<MemberEntry>,
        tx: &mut Transaction,
        out: &mut Assign<'_, MemberEntry>,
    ) -> Result<()> {
        let rs = this.as_records();
        let orders = source_orders(rs, tx, "name").await?;
        for (idx, (kind, order)) in rs
            .cells(tx, "kind")
            .await?
            .into_iter()
            .zip(orders)
            .enumerate()
        {
            let linked = matches!(kind,Cell::Str(v) if matches!(v.as_ref(),"earn"|"refund"|"voucher_spend"|"voucher_restore"|"refund_voucher"));
            out.set(idx, Self::POS_ORDER_ID, if linked { order } else { None })?;
        }
        Ok(())
    }
}

async fn source_orders(
    rows: &Records,
    tx: &mut Transaction,
    reference_field: &str,
) -> Result<Vec<Option<RecId>>> {
    let references = rows.cells(tx, reference_field).await?;
    let companies = rows.cells(tx, "company_id").await?;
    let names: Vec<_> = references
        .iter()
        .filter_map(|value| match value {
            Cell::Str(name) if name.starts_with("POS/") => Some(name.to_string()),
            _ => None,
        })
        .collect();
    let mut by_receipt = BTreeMap::new();
    if !names.is_empty() {
        let orders = rows
            .env()
            .records("pos.order")?
            .search(tx, &Domain::field("name")?.in_(names))
            .await?;
        for receipt in orders.iter() {
            let name = crate::wire::text(receipt.cell(tx, "name").await?)?;
            let company = crate::wire::relation(receipt.cell(tx, "company_id").await?)?;
            by_receipt.insert(
                (company, name),
                receipt
                    .id()?
                    .ok_or_else(|| Error::invariant("Expected a persisted POS receipt."))?,
            );
        }
    }
    Ok(companies
        .into_iter()
        .zip(references)
        .map(|entry| match entry {
            (Cell::Id(company), Cell::Str(name)) => {
                by_receipt.get(&(company, name.to_string())).copied()
            }
            _ => None,
        })
        .collect())
}
