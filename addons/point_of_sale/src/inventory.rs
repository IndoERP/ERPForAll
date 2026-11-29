// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::wire::*;
use erp_sdk::prelude::*;
use erp_sdk::serde_json::Value as J;
use std::collections::BTreeMap;

/// The receipt accounts for exact quantities. Reject a product whose UoM would silently round
/// the corresponding move line or whose current storage policy differs from the recorded sale.
async fn validate_item(tx: &mut Transaction, env: &Env, row: &J) -> Result<bool> {
    let stocked = row["storable"]
        .as_bool()
        .ok_or_else(|| invalid("Missing receipt inventory policy."))?;
    let product = env
        .records("product.product")?
        .browse([id(&row["product_id"])?])?;
    if product.cell(tx, "is_storable").await? != Cell::Bool(stocked) {
        return Err(invalid(
            "The product inventory policy changed since this receipt was priced.",
        ));
    }
    if !stocked {
        return Ok(false);
    }
    if product
        .related(tx, "product_tmpl_id")
        .await?
        .cell(tx, "tracking")
        .await?
        != Cell::Str("none".into())
    {
        return Err(invalid(
            "This item requires lot or serial selection before it can be fulfilled through POS.",
        ));
    }
    let qty = positive(&row["qty"])?;
    let unit = env.records("uom.uom")?.browse([id(&row["uom_id"])?])?;
    let rounded: Decimal = unit.call(tx, "round", (qty,)).await?;
    if rounded != qty {
        return Err(invalid(
            "The receipt quantity does not match the inventory unit rounding.",
        ));
    }
    Ok(true)
}

async fn route_location(
    tx: &mut Transaction,
    location: &Records,
    company: i64,
    usage: &str,
) -> Result<i64> {
    if location.is_empty()
        || text(location.cell(tx, "usage").await?)? != usage
        || matches!(location.cell(tx, "company_id").await?, Cell::Id(other) if other != company)
        || location.cell(tx, "active").await? != Cell::Bool(true)
    {
        return Err(invalid(format!(
            "Choose an active {usage} location for this register company."
        )));
    }
    location.int()
}

/// Fulfil only the receipt's validated assortment, through Stock's usual transfer lifecycle.
/// Returns also reference the completed sale moves so Stock checks previously returned quantities.
pub(crate) async fn fulfil(
    tx: &mut Transaction,
    config: &Records,
    receipt: &Records,
    lines: &[J],
    refund: bool,
) -> Result<Option<i64>> {
    let env = receipt.env().without_default_overrides().sudo(true);
    let receipt = receipt.with_env(env.clone());
    let config = config.with_env(env.clone());
    let mut stocked = Vec::new();
    for line in lines {
        if validate_item(tx, &env, line).await? {
            stocked.push(line);
        }
    }
    if stocked.is_empty() {
        return Ok(None);
    }
    let company = relation(receipt.cell(tx, "company_id").await?)?;
    let op = config
        .related(
            tx,
            if refund {
                "return_type_id"
            } else {
                "picking_type_id"
            },
        )
        .await?;
    if op.cell(tx, "active").await? != Cell::Bool(true)
        || op.cell(tx, "company_id").await? != Cell::Id(company)
    {
        return Err(invalid(
            "Choose an active stock operation for the register company.",
        ));
    }
    let (from, origin) = if refund {
        let original = receipt.related(tx, "original_id").await?;
        let transfer = original.related(tx, "picking_id").await?;
        if transfer.is_empty()
            || transfer.cell(tx, "state").await? != Cell::Str("done".into())
            || transfer.cell(tx, "company_id").await? != Cell::Id(company)
        {
            return Err(invalid(
                "A stock refund needs its completed original delivery.",
            ));
        }
        (
            transfer.related(tx, "location_dest_id").await?,
            Some(transfer.int()?),
        )
    } else {
        (op.related(tx, "default_location_src_id").await?, None)
    };
    let to = op.related(tx, "default_location_dest_id").await?;
    let src = route_location(
        tx,
        &from,
        company,
        if refund { "customer" } else { "internal" },
    )
    .await?;
    let dst = route_location(
        tx,
        &to,
        company,
        if refund { "internal" } else { "customer" },
    )
    .await?;
    let common = RawVals::new()
        .set_cell("company_id", Cell::Id(company))
        .set_cell("origin", receipt.cell(tx, "name").await?)
        .set_cell("partner_id", receipt.cell(tx, "partner_id").await?)
        .set_cell("picking_type_id", Cell::Id(op.int()?))
        .set_cell("location_id", Cell::Id(src))
        .set_cell("location_dest_id", Cell::Id(dst));
    let mut header = common.clone();
    if let Some(id) = origin {
        header.insert("return_id".into(), Cell::Id(id));
        header.insert("show_return".into(), Cell::Bool(true));
    }
    let at = Cell::DateTime(tx.now().unwrap_or_else(DateTime::now));
    let picking = env
        .records("stock.picking")?
        .create(tx, vec![header.set_cell("scheduled_date", at.clone())])
        .await?;
    let mut receipt_rows = BTreeMap::new();
    for line in receipt.related(tx, "line_ids").await?.iter() {
        receipt_rows.insert(text(line.cell(tx, "key").await?)?, line);
    }

    let mut move_vals = Vec::with_capacity(stocked.len());
    let mut sale_lines = Vec::with_capacity(stocked.len());
    for line in stocked {
        let line_key = line["key"]
            .as_str()
            .ok_or_else(|| invalid("Missing receipt item key."))?;
        let sale_line = receipt_rows
            .remove(line_key)
            .ok_or_else(|| invalid("Missing physical receipt item."))?;
        let mut vals = common
            .clone()
            .set_cell("picking_id", Cell::Id(picking.int()?))
            .set_cell("date", at.clone())
            .set_cell("product_id", Cell::Id(id(&line["product_id"])?))
            .set_cell("uom_id", Cell::Id(id(&line["uom_id"])?))
            .set_cell("product_uom_qty", Cell::Decimal(positive(&line["qty"])?));
        if refund {
            let original_line = sale_line.related(tx, "original_line_id").await?;
            let original_move = original_line.cell(tx, "stock_move_id").await?;
            vals.insert(
                "origin_returned_move_id".into(),
                Cell::Id(relation(original_move)?),
            );
        }
        sale_lines.push(sale_line);
        move_vals.push(vals);
    }

    let moves = env.records("stock.move")?.create(tx, move_vals).await?;
    if moves.len() != sale_lines.len() {
        return Err(Error::invariant(
            "Inventory did not preserve POS movement membership.",
        ));
    }
    picking.call::<(), ()>(tx, "button_validate", ()).await?;
    if picking.cell(tx, "state").await? != Cell::Str("done".into()) {
        return Err(invalid("Stock did not complete the register transfer."));
    }
    for (line, movement) in sale_lines.iter().zip(moves.iter()) {
        if movement.cell(tx, "state").await? != Cell::Str("done".into())
            || amount(movement.cell(tx, "quantity").await?)?
                != amount(line.cell(tx, "qty").await?)?.abs()
        {
            return Err(invalid(
                "The completed movement quantity must match its exact receipt item.",
            ));
        }
        line.write(
            tx,
            RawVals::new().set_cell("stock_move_id", Cell::Id(movement.int()?)),
        )
        .await?;
    }
    Ok(Some(picking.int()?))
}
