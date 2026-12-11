// SPDX-License-Identifier: MIT OR Apache-2.0
//! Restore one evidenced change of the legal customer before any fulfilment or billing.
use super::*;

pub(super) async fn matches_original(
    tx: &mut Transaction,
    order: i64,
    company: i64,
    name: &str,
    digest: &str,
    old: i64,
    original_date: DateTime,
) -> Result<bool> {
    Ok(!tx.query(
        "SELECT 1 FROM trade_history_receipt r JOIN sale_order o ON o.id=r.order_record_id
         WHERE r.order_model='sale.order' AND r.order_record_id=$1 AND r.company_id=$2 AND r.name=$3
           AND r.source_digest=$4 AND r.previous_customer_id=$5 AND r.customer_amendment_digest IS NOT NULL
           AND r.previous_sale_date=$6 AND r.amended_sale_date=o.date_order
           AND r.amended_customer_id=o.partner_id AND o.partner_invoice_id=o.partner_id AND o.partner_shipping_id=o.partner_id",
        &[&order, &company, &name, &digest, &old, &original_date],
    ).await?.is_empty())
}

pub(super) async fn restore(
    tx: &mut Transaction,
    receipts: &Records,
    data: &ValueMap,
) -> Result<i64> {
    let (order, receipt) = super::verified_sale::lock(tx, receipts, data).await?;
    let id = order.ensure_one()?.int()?;
    let receipt_id = receipt.ensure_one()?.int()?;
    let old = integer(data, "previous_customer_id")?;
    let new = integer(data, "amended_customer_id")?;
    let at = timestamp(data, "customer_amended_at")?;
    let previous_date = timestamp(data, "previous_sale_date")?;
    let amended_date = timestamp(data, "amended_sale_date")?;
    let digest = text(data, "customer_amendment_digest")?;
    if old == new
        || digest == text(data, "source_digest")?
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || previous_date > amended_date
        || amended_date > at
        || receipt.cell(tx, "source_state").await? != Cell::Str("done".into())
    {
        return Err(Error::validation(
            "Supply the original change date, two distinct legal customers and its SHA-256.",
        ));
    }
    let parties = ["partner_id", "partner_invoice_id", "partner_shipping_id"];
    let recorded = receipt.cell(tx, "customer_amendment_digest").await?;
    let current = if recorded == Cell::Null { old } else { new };
    // Another verified import can have synchronized just the confirmation date.
    // Keep the earlier timestamp for replay of the original receipt in both cases.
    let live_date = order.cell(tx, "date_order").await?;
    if live_date != Cell::DateTime(amended_date)
        && (recorded != Cell::Null || live_date != Cell::DateTime(previous_date))
    {
        return Err(Error::validation(
            "The original confirmation date differs from the recorded change.",
        ));
    }
    for key in parties {
        if order.cell(tx, key).await? != Cell::Id(current) {
            return Err(Error::validation(
                "The sales, billing and shipping parties must all match the evidenced customer.",
            ));
        }
    }
    if recorded != Cell::Null {
        return if recorded == Cell::Str(digest.into())
            && receipt.cell(tx, "previous_customer_id").await? == Cell::Id(old)
            && receipt.cell(tx, "amended_customer_id").await? == Cell::Id(new)
            && receipt.cell(tx, "customer_amended_at").await? == Cell::DateTime(at)
            && receipt.cell(tx, "previous_sale_date").await? == Cell::DateTime(previous_date)
            && receipt.cell(tx, "amended_sale_date").await? == Cell::DateTime(amended_date)
        {
            Ok(receipt_id)
        } else {
            Err(Error::validation(
                "This order already has a different customer amendment.",
            ))
        };
    }
    let env = order.env();
    let company = integer(data, "company_id")?;
    for partner in [old, new] {
        let record = env.records("res.partner")?.browse([partner])?;
        record.check_access(tx, Operation::Read).await?;
        record.lock_for_update(tx, false).await?;
        let scope = record.cell(tx, "company_id").await?;
        if record.cell(tx, "active").await? != Cell::Bool(true)
            || !(scope == Cell::Null || scope == Cell::Id(company))
            || record.cell(tx, "parent_id").await? != Cell::Null
            || record.cell(tx, "commercial_partner_id").await? != Cell::Id(partner)
        {
            return Err(Error::validation(
                "Both customers must be active original commercial parties within the company scope.",
            ));
        }
    }
    let lines = order.related(tx, "order_line").await?;
    lines.lock_for_update(tx, false).await?;
    let products = lines.related(tx, "product_id").await?;
    if lines.is_empty()
        || products.is_empty()
        || products
            .cells(tx, "type")
            .await?
            .iter()
            .any(|x| x != &Cell::Str("service".into()))
        || receipt.cell(tx, "acceptance_digest").await? != Cell::Null
        || receipt.cell(tx, "delivery_digest").await? != Cell::Null
        || receipt.cell(tx, "invoice_id").await? != Cell::Null
        || order.cell(tx, "signed_by").await? != Cell::Null
        || order.cell(tx, "signed_on").await? != Cell::Null
        || (order.spec().field("opportunity_id").is_some()
            && order.cell(tx, "opportunity_id").await? != Cell::Null)
        || lines
            .cells(tx, "qty_delivered")
            .await?
            .iter()
            .any(|x| x != &Cell::Decimal(Decimal::ZERO))
        || lines
            .cells(tx, "qty_invoiced")
            .await?
            .iter()
            .any(|x| x != &Cell::Decimal(Decimal::ZERO))
    {
        return Err(Error::validation(
            "Only an unsigned, unused historical service order can change customer.",
        ));
    }
    let used=tx.query("WITH messages AS (SELECT id,message_type,is_internal FROM mail_message WHERE model='sale.order' AND res_id=$1)
        SELECT 1 FROM sale_invoice_item i JOIN sale_order_line l ON l.id=i.sale_line_id WHERE l.order_id=$1
        UNION ALL SELECT 1 FROM ir_attachment a WHERE (a.res_model='sale.order' AND a.res_id=$1)
            OR (a.res_model='mail.message' AND a.res_id IN (SELECT id FROM messages))
        UNION ALL SELECT 1 FROM mail_followers WHERE res_model='sale.order' AND res_id=$1
        UNION ALL SELECT 1 FROM mail_activity WHERE res_model='sale.order' AND res_id=$1
        UNION ALL SELECT 1 FROM messages WHERE NOT COALESCE(is_internal,false) OR message_type NOT IN ('tracking','notification')
        UNION ALL SELECT 1 FROM mail_message_res_partner_rel WHERE mail_message_id IN (SELECT id FROM messages)
        UNION ALL SELECT 1 FROM mail_message_notified_rel WHERE message_id IN (SELECT id FROM messages)
        UNION ALL SELECT 1 FROM message_attachment_rel WHERE message_id IN (SELECT id FROM messages)
        UNION ALL SELECT 1 FROM sale_quotation_send WHERE order_id=$1 LIMIT 1", &[&id]).await?;
    if !used.is_empty() {
        return Err(Error::validation(
            "An invoiced, shared or communicated order must retain its original customer.",
        ));
    }
    let line_ids = lines.ids();
    for (model, sql) in [
        (
            "sale.stock.delivery.link",
            "SELECT 1 FROM sale_stock_delivery_link WHERE order_id=$1 UNION ALL SELECT 1 FROM sale_stock_delivery_move_link WHERE sale_line_id=ANY($2) LIMIT 1",
        ),
        (
            "sale.timesheet.contract",
            "SELECT 1 FROM sale_timesheet_contract WHERE rate_line_id=ANY($2) UNION ALL SELECT 1 FROM sale_timesheet_release WHERE sale_line_id=ANY($2) OR rate_line_id=ANY($2) LIMIT 1",
        ),
        (
            "sale.timesheet.history.delivery",
            "SELECT 1 FROM sale_timesheet_history_delivery WHERE sale_line_id=ANY($2) LIMIT 1",
        ),
    ] {
        if env.registry().model(model).is_some() {
            // Use one fixed parameter shape for all three independently installed modules.
            let guarded = format!("SELECT 1 WHERE $1::bigint>0 AND EXISTS ({sql})");
            if !tx.query(&guarded, &[&id, &line_ids]).await?.is_empty() {
                return Err(Error::validation(
                    "A service commitment, delivery or time record already belongs to this order.",
                ));
            }
        }
    }
    let mut values = RawVals::new().set_cell("date_order", Cell::DateTime(amended_date));
    for name in parties {
        values.insert(name.into(), Cell::Id(new));
    }
    order.write_base(tx, values).await?;
    receipt
        .sudo(true)
        .write_base(
            tx,
            RawVals::new()
                .set_cell("customer_amendment_digest", Cell::Str(digest.into()))
                .set_cell("previous_customer_id", Cell::Id(old))
                .set_cell("amended_customer_id", Cell::Id(new))
                .set_cell("customer_amended_at", Cell::DateTime(at))
                .set_cell("previous_sale_date", Cell::DateTime(previous_date))
                .set_cell("amended_sale_date", Cell::DateTime(amended_date)),
        )
        .await?;
    Ok(receipt_id)
}
