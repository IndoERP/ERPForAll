// SPDX-License-Identifier: MIT OR Apache-2.0
//! Credit limits follow the original commercial items, including credits made before
//! the limit was introduced. Matching, payment and ledger allocation do not return units.
use std::collections::{BTreeMap, BTreeSet};

use erp_sdk::prelude::*;

fn decode(error: impl std::fmt::Display) -> Error {
    Error::db(format!("Could not read credit note limits: {error}"))
}

// Change the row version even under repeatable read. A second writer working from
// an older snapshot must retry instead of approving the same balance a second time.
async fn hold(tx: &mut Transaction, sources: &[i64]) -> Result<()> {
    let held = tx.execute(
        "WITH locked AS (SELECT id FROM account_move WHERE id=ANY($1::bigint[]) AND state='posted'
                         ORDER BY id FOR NO KEY UPDATE)
         UPDATE account_move m SET write_date=m.write_date FROM locked
         WHERE m.id=locked.id AND m.id=ANY($1::bigint[])",
        &[&sources],
    ).await?;
    if held != sources.len() as u64 {
        return Err(Error::user(
            "A credit note requires a posted original document.",
        ));
    }
    Ok(())
}

/// A cancelled credit can be restored only while its original stays posted.
pub(super) async fn check_restore(tx: &mut Transaction, ids: &[i64]) -> Result<()> {
    let rows = tx
        .query(
            "SELECT DISTINCT o.move_id FROM account_move m
         JOIN account_move_line l ON l.move_id=m.id AND l.display_type='product'
         JOIN account_move_line o ON o.id=l.analytic_reversal_line_id
         WHERE m.id=ANY($1::bigint[]) AND m.state='cancel' AND m.move_type<>'entry'",
            &[&ids],
        )
        .await?;
    if rows.is_empty() {
        return Ok(());
    }
    let sources = rows
        .iter()
        .map(|row| row.try_get(0).map_err(decode))
        .collect::<Result<Vec<i64>>>()?;
    if sources.iter().any(|id| ids.binary_search(id).is_ok()) {
        return Err(Error::user(
            "A credit and its original cannot be reset together.",
        ));
    }
    hold(tx, &sources).await?;
    tx.invalidate_model("account.move", Some(&["reset_blocked"]))
        .await
}

/// The items of `moves` that register, use or give back an order advance. They have one
/// unit and are credited by value.
pub(super) async fn advances(tx: &mut Transaction, moves: &Records) -> Result<BTreeSet<i64>> {
    let items: Vec<i64> = moves.call(tx, "_order_advance_items", ()).await?;
    Ok(items.into_iter().collect())
}

/// Nothing is left to credit when only deductions are: they give no money back on their own.
pub(super) fn settled(lines: &BTreeMap<i64, (Decimal, Decimal)>, advances: &BTreeSet<i64>) -> bool {
    lines
        .iter()
        .all(|(id, (quantity, _))| quantity.is_sign_negative() && advances.contains(id))
}

/// `price` times `part` / `whole`.
fn portion(price: Decimal, part: Decimal, whole: Decimal) -> Result<Decimal> {
    price
        .checked_mul(part)
        .and_then(|value| value.checked_div(whole))
        .ok_or_else(|| Error::validation("The remaining credit exceeds the decimal range."))
}

/// Default a return to the uncredited units, reducing the price if a prior
/// adjustment already consumed some of their value. Never increase the price.
/// `digits` are the decimals of a price.
pub(super) async fn remaining(
    tx: &mut Transaction,
    source: i64,
    method: &str,
    advances: &BTreeSet<i64>,
    digits: u32,
) -> Result<BTreeMap<i64, (Decimal, Decimal)>> {
    hold(tx, &[source]).await?;
    let rows = tx
        .query(
            "SELECT o.id, COALESCE(o.quantity,0), COALESCE(o.price_unit,0), COALESCE(o.price_subtotal,0),
                COALESCE(sum(abs(r.quantity)),0), COALESCE(sum(abs(r.price_subtotal)),0),
                count(r.id), c.rounding
         FROM account_move_line o
         JOIN account_move m ON m.id=o.move_id
         JOIN res_currency c ON c.id=m.currency_id
         LEFT JOIN account_move_line r ON r.analytic_reversal_line_id=o.id
             AND r.display_type='product' AND r.parent_state='posted'
         WHERE o.move_id=$1 AND o.display_type='product' GROUP BY o.id, o.quantity, o.price_unit, o.price_subtotal, c.rounding",
            &[&source],
        )
        .await?;
    let mut lines = BTreeMap::new();
    let mut goods = false;
    for row in rows {
        let id = row.try_get(0).map_err(decode)?;
        let advance = advances.contains(&id);
        goods |= !advance;
        let quantity: Decimal = row.try_get(1).map_err(decode)?;
        let price: Decimal = row.try_get(2).map_err(decode)?;
        let subtotal: Decimal = row.try_get(3).map_err(decode)?;
        let units: Decimal = row.try_get(4).map_err(decode)?;
        let used: Decimal = row.try_get(5).map_err(decode)?;
        let prior: i64 = row.try_get(6).map_err(decode)?;
        let rounding: Decimal = row.try_get(7).map_err(decode)?;
        if method == "cancel" && prior > 0 {
            return Err(Error::user(
                "This document already has a posted credit. Use a partial refund for the remaining balance.",
            ));
        }
        let value = subtotal.abs() - used;
        if method == "price" {
            if value > Decimal::ZERO && !advance {
                lines.insert(id, (Decimal::ZERO, Decimal::ZERO));
            }
            continue;
        }
        if prior == 0 {
            lines.insert(id, (quantity, price));
            continue;
        }
        let left = if advance {
            quantity.abs()
        } else {
            quantity.abs() - units
        };
        if left <= Decimal::ZERO || (value <= Decimal::ZERO && !subtotal.is_zero()) {
            continue;
        }
        let mut next_price = price;
        // The sync takes the exact rest when only the rounding of each document is missing.
        let worth = portion(subtotal.abs(), left, quantity.abs())?;
        if !subtotal.is_zero() && worth - value > rounding * Decimal::from(prior + 1) {
            next_price = portion(price, value, worth)?.trunc_with_scale(digits);
        }
        lines.insert(
            id,
            (
                if quantity.is_sign_negative() {
                    -left
                } else {
                    left
                },
                next_price,
            ),
        );
    }
    if !goods && method == "price" {
        return Err(Error::user(
            "This document registers an order advance. Use a partial refund to give back a part of it.",
        ));
    }
    if settled(&lines, advances) {
        return Err(Error::user(
            "No eligible lines remain to credit on this document.",
        ));
    }
    Ok(lines)
}

/// When a credit takes only some of the uncredited goods, it gives back the same part of each
/// deduction that is still open. The goods with the taxes of a deduction decide its part, or all
/// goods when none have them.
// shortcut: goods of all orders on the document count together, and the user can change the price
// on the draft; read the order of each item when invoices of several orders with advances appear.
pub(super) async fn share_deductions(
    tx: &mut Transaction,
    source: i64,
    advances: &BTreeSet<i64>,
    lines: &mut BTreeMap<i64, (Decimal, Decimal)>,
    digits: u32,
) -> Result<()> {
    if !lines.keys().any(|id| advances.contains(id)) {
        return Ok(());
    }
    let mut taxes = BTreeMap::<i64, Vec<i64>>::new();
    let mut goods = Vec::new();
    for row in tx
        .query(
            "SELECT o.id, ARRAY(SELECT t.account_tax_id FROM account_move_line_account_tax_rel t
                               WHERE t.account_move_line_id=o.id ORDER BY 1),
                abs(COALESCE(o.quantity,0))-COALESCE(sum(abs(r.quantity)),0),
                COALESCE(o.price_total,0)-COALESCE(sum(r.price_total),0)
             FROM account_move_line o
             LEFT JOIN account_move_line r ON r.analytic_reversal_line_id=o.id
                 AND r.display_type='product' AND r.parent_state='posted'
             WHERE o.move_id=$1 AND o.display_type='product' GROUP BY o.id, o.quantity, o.price_total",
            &[&source],
        )
        .await?
    {
        let id = row.try_get(0).map_err(decode)?;
        let own: Vec<i64> = row.try_get(1).map_err(decode)?;
        let units: Decimal = row.try_get(2).map_err(decode)?;
        let open: Decimal = row.try_get(3).map_err(decode)?;
        if !advances.contains(&id) && units > Decimal::ZERO {
            let credited = lines.get(&id).map_or(Decimal::ZERO, |(quantity, _)| quantity.abs());
            goods.push((own, open, portion(open, credited.min(units), units)?));
        } else {
            taxes.insert(id, own);
        }
    }
    for (id, (_, price)) in lines.iter_mut() {
        let Some(own) = taxes.get(id).filter(|_| advances.contains(id)) else {
            continue;
        };
        let part = |same: bool| {
            goods
                .iter()
                .filter(|(taxes, ..)| !same || taxes == own)
                .fold((Decimal::ZERO, Decimal::ZERO), |(open, credited), good| {
                    (open + good.1, credited + good.2)
                })
        };
        let (open, credited) = match part(true) {
            (open, _) if open <= Decimal::ZERO => part(false),
            same => same,
        };
        if open > Decimal::ZERO && credited < open {
            *price = portion(*price, credited, open)?.round_dp(digits);
        }
    }
    lines.retain(|id, (_, price)| !advances.contains(id) || !price.is_zero());
    Ok(())
}

/// Check the entire ready-to-post batch after approval and before assigning numbers.
/// Independent credit notes have no original and stay outside this check.
pub(super) async fn check_posting(
    tx: &mut Transaction,
    moves: &Records,
    ids: &[i64],
) -> Result<()> {
    let rows = tx
        .query(
            "SELECT DISTINCT m.id, o.move_id,
             (o.display_type='product' AND m.company_id=s.company_id AND m.currency_id=s.currency_id
              AND m.partner_id IS NOT DISTINCT FROM s.partner_id
              AND l.product_id IS NOT DISTINCT FROM o.product_id
              AND l.product_uom_id IS NOT DISTINCT FROM o.product_uom_id
              AND (m.full_reversal_of_id IS NULL OR m.full_reversal_of_id=s.id)
              AND ((m.move_type='out_refund' AND s.move_type IN ('out_invoice','out_receipt'))
                OR (m.move_type='in_refund' AND s.move_type IN ('in_invoice','in_receipt'))
                OR (m.move_type='out_invoice' AND s.move_type='out_refund')
                OR (m.move_type='in_invoice' AND s.move_type='in_refund'))
              AND (NOT m.price_only_credit OR m.amount_total<>0)) IS TRUE
         FROM account_move m
         LEFT JOIN account_move_line l ON l.move_id=m.id AND l.display_type='product'
         LEFT JOIN account_move_line o ON o.id=l.analytic_reversal_line_id
         LEFT JOIN account_move s ON s.id=o.move_id
         WHERE m.id=ANY($1::bigint[]) AND m.move_type<>'entry'
           AND (m.reversal_control_account_id IS NOT NULL OR m.price_only_credit
                OR m.full_reversal_of_id IS NOT NULL OR o.id IS NOT NULL)",
            &[&ids],
        )
        .await?;
    let mut originals = BTreeMap::<i64, i64>::new();
    for row in rows {
        if !row.try_get::<_, bool>(2).map_err(decode)? {
            return Err(Error::validation(
                "Check the original credit lines, product, unit, partner, currency and correction amount.",
            ));
        }
        let id = row.try_get(0).map_err(decode)?;
        let source = row.try_get(1).map_err(decode)?;
        if originals.insert(id, source).is_some() {
            return Err(Error::validation(
                "A linked credit must refer to one original document.",
            ));
        }
    }
    if originals.is_empty() {
        return Ok(());
    }
    let mut sources: Vec<_> = originals.into_values().collect();
    sources.sort_unstable();
    sources.dedup();
    hold(tx, &sources).await?;
    let advances: Vec<i64> = advances(tx, &moves.browse(sources.iter().copied())?)
        .await?
        .into_iter()
        .collect();
    // Price totals are in the document currency. Check both gross and net so a
    // tax change cannot hide an excess. Count each document once for discounts
    // and rounding that span several product lines. The document limit is the value of the
    // goods: a credit may give back less of a deduction than of the goods, or none of it.
    let exceeded = tx.query(
        "WITH credits AS MATERIALIZED (
             SELECT o.id AS original, o.move_id AS source, c.id AS credit,
                    l.quantity, l.price_subtotal, l.price_total
             FROM account_move_line o
             JOIN account_move_line l ON l.analytic_reversal_line_id=o.id AND l.display_type='product'
             JOIN account_move c ON c.id=l.move_id
             WHERE o.move_id=ANY($1::bigint[]) AND o.display_type='product'
               AND (c.state='posted' OR c.id=ANY($2::bigint[]))
         )
         SELECT 1 FROM credits r JOIN account_move_line o ON o.id=r.original
         GROUP BY o.id, o.quantity, o.price_subtotal, o.price_total
         HAVING (SUM(abs(r.quantity))>abs(COALESCE(o.quantity,0)) AND o.id<>ALL($3::bigint[])) OR SUM(abs(r.price_subtotal))>abs(COALESCE(o.price_subtotal,0))
             OR SUM(abs(r.price_total))>abs(COALESCE(o.price_total,0))
             OR bool_or(r.quantity*o.quantity<0 OR r.price_subtotal*o.price_subtotal<0 OR r.price_total*o.price_total<0)
         UNION ALL
         SELECT 1 FROM (SELECT source, credit, SUM(CASE WHEN original=ANY($3::bigint[])
                                                   THEN -LEAST(price_total,0) ELSE 0 END) AS deducted
                        FROM credits GROUP BY source, credit) r
         JOIN account_move s ON s.id=r.source JOIN account_move c ON c.id=r.credit
         CROSS JOIN LATERAL (SELECT COALESCE(SUM(-LEAST(l.price_total,0)),0) AS deducted
                             FROM account_move_line l
                             WHERE l.move_id=s.id AND l.id=ANY($3::bigint[])) a
         GROUP BY s.id, s.amount_total, a.deducted
         HAVING SUM(abs(c.amount_total)+r.deducted)>abs(s.amount_total)+a.deducted
            OR bool_or(c.full_reversal_of_id IS NOT NULL AND c.amount_total<>s.amount_total)
         LIMIT 1",
        &[&sources,&ids,&advances],
    ).await?;
    if !exceeded.is_empty() {
        return Err(Error::user(
            "The credit exceeds the original quantity or amount remaining after other credits. Review the linked lines and try again.",
        ));
    }
    Ok(())
}
