// SPDX-License-Identifier: MIT OR Apache-2.0
//! Several credits of one line round one by one, so together they can miss the original by a cent.
//! The credit that completes the line takes exactly what the earlier ones left.

use super::*;

/// What the posted credits left of an original line.
pub(super) struct Rest {
    pub(super) net: Decimal,
    /// By repartition line of the credit.
    pub(super) taxes: BTreeMap<i64, Decimal>,
}

type Shares = BTreeMap<(i64, usize), Decimal>;

fn db(error: impl std::fmt::Display) -> Error {
    Error::db(format!("Could not read the earlier credits: {error}"))
}

fn less(value: Decimal, other: Decimal) -> Result<Decimal> {
    value
        .checked_sub(other)
        .ok_or_else(|| Error::validation("An invoice total exceeds the range of amounts."))
}

/// The rest of the original for each credit line that completes it.
// shortcut: credits posted together do not see each other, so the last one can miss a cent and is
// refused; post it again on its own. Read the batch in order when that is reported.
pub(super) async fn load(
    tx: &mut Transaction,
    invoices: &[Invoice],
    lines: &[Line],
    taxes: &BTreeMap<i64, (TaxDef, Arc<str>)>,
    repartitions: &[Repartition],
    increments: &BTreeMap<i64, Increment>,
) -> Result<BTreeMap<i64, Rest>> {
    let credits: BTreeMap<i64, &Invoice> = invoices
        .iter()
        .filter(|i| is_refund(&i.move_type) || i.reversal_account.is_some())
        .filter(|i| !i.price_only_credit && i.issued_tax.is_none())
        .map(|i| (i.id, i))
        .collect();
    let own: BTreeMap<i64, &Line> = lines
        .iter()
        .filter(|l| l.kind.as_ref() == "product" && credits.contains_key(&l.move_id))
        .map(|l| (l.id, l))
        .collect();
    let mut rests = BTreeMap::new();
    if own.is_empty() {
        return Ok(rests);
    }
    // The original first, then its posted credits.
    let rows = tx
        .query(
            "SELECT l.id::int8, p.id = o.id, COALESCE(p.quantity, 0), COALESCE(p.price_unit, 0), \
                    COALESCE(p.discount, 0), COALESCE(p.price_subtotal, 0), \
                    COALESCE(p.price_total, 0), m.price_only_credit, m.currency_id::int8, \
                    ARRAY(SELECT r.account_tax_id::int8 FROM account_move_line_account_tax_rel r \
                          WHERE r.account_move_line_id = p.id ORDER BY 1) \
             FROM account_move_line l \
             JOIN account_move_line o ON o.id = l.analytic_reversal_line_id \
             JOIN account_move_line p ON p.id = o.id OR (p.analytic_reversal_line_id = o.id \
                  AND p.display_type = 'product' AND p.parent_state = 'posted') \
             JOIN account_move m ON m.id = p.move_id \
             WHERE l.id = ANY($1::int8[]) AND l.parent_state = 'draft' \
             ORDER BY l.id, p.id <> o.id, p.id",
            &[&own.keys().copied().collect::<Vec<_>>()],
        )
        .await?;
    // (credits before, units left, what is left); `None` once a document does not compare
    let mut left = BTreeMap::<i64, Option<(i64, Decimal, Decimal, Shares)>>::new();
    for row in &rows {
        let id: i64 = row.try_get(0).map_err(db)?;
        let (Some(line), original) = (own.get(&id), row.try_get::<_, bool>(1).map_err(db)?) else {
            continue;
        };
        let Some(credit) = credits.get(&line.move_id) else {
            continue;
        };
        let quantity: Decimal = row.try_get(2).map_err(db)?;
        let subtotal: Decimal = row.try_get(5).map_err(db)?;
        let price_total: Decimal = row.try_get(6).map_err(db)?;
        let mut same: Vec<i64> = line.taxes.clone();
        same.sort_unstable();
        let mut found = None;
        if same == row.try_get::<_, Vec<i64>>(9).map_err(db)?
            && row.try_get::<_, i64>(8).map_err(db)? == credit.currency
        {
            let values = Values {
                price_only: row.try_get(7).map_err(db)?,
                quantity,
                price_unit: row.try_get(3).map_err(db)?,
                discount: row.try_get(4).map_err(db)?,
            };
            let refund = is_refund(&credit.move_type) != original;
            let (net, shares) = computed(
                &values,
                line,
                refund,
                taxes,
                repartitions,
                increment(increments, credit)?,
            )?;
            // A stored amount that the calculation does not repeat has no known tax split.
            if net == subtotal && total(net, sum(&shares)?)? == price_total {
                found = Some(shares);
            }
        }
        let next = match (left.remove(&id), found) {
            (None, Some(shares)) if original => Some((0, quantity.abs(), subtotal, shares)),
            (Some(Some((count, units, net, mut rest))), Some(shares)) if !original => {
                for (key, part) in shares {
                    let slot = rest.entry(key).or_default();
                    *slot = less(*slot, part)?;
                }
                Some((
                    count + 1,
                    less(units, quantity.abs())?,
                    less(net, subtotal)?,
                    rest,
                ))
            }
            _ => None,
        };
        left.insert(id, next);
    }
    for (id, rest) in left {
        let (Some((count @ 1.., units, net, shares)), Some(line)) = (rest, own.get(&id)) else {
            continue;
        };
        let Some(credit) = credits.get(&line.move_id) else {
            continue;
        };
        // An order advance has one unit, credited by value: any later credit may complete it.
        if line.quantity.abs() < units || line.quantity.is_zero() {
            continue;
        }
        let refund = is_refund(&credit.move_type);
        let values = Values {
            price_only: false,
            quantity: line.quantity,
            price_unit: line.price_unit,
            discount: line.discount,
        };
        let increment = increment(increments, credit)?;
        let (own_net, own_shares) =
            computed(&values, line, refund, taxes, repartitions, increment)?;
        // Every document can be off by one increment; another price is the user's own amount.
        let near = increment
            .as_decimal()
            .checked_mul(Decimal::from(count + 1))
            .ok_or_else(|| Error::validation("An invoice total exceeds the range of amounts."))?;
        let close = |a: Decimal, b: Decimal| Ok::<_, Error>(less(a, b)?.abs() <= near);
        if !close(own_net, net)?
            || net.is_sign_negative() != own_net.is_sign_negative()
            || own_shares.keys().ne(shares.keys())
        {
            continue;
        }
        let mut taxes = BTreeMap::new();
        for ((key, own), rest) in own_shares.iter().zip(shares.values()) {
            if !close(*own, *rest)? {
                break;
            }
            let rep = side(repartitions, key.0, refund).nth(key.1);
            taxes.extend(rep.map(|rep| (rep.id, *rest)));
        }
        if taxes.len() == shares.len() {
            rests.insert(id, Rest { net, taxes });
        }
    }
    Ok(rests)
}

fn increment<'a>(
    increments: &'a BTreeMap<i64, Increment>,
    credit: &Invoice,
) -> Result<&'a Increment> {
    increments
        .get(&credit.currency)
        .ok_or_else(|| Error::invariant("an invoice currency has no loaded rounding"))
}

struct Values {
    price_only: bool,
    quantity: Decimal,
    price_unit: Decimal,
    discount: Decimal,
}

fn side(
    repartitions: &[Repartition],
    tax: i64,
    refund: bool,
) -> impl Iterator<Item = &Repartition> {
    repartitions
        .iter()
        .filter(move |r| r.tax == tax && r.refund == refund)
}

fn sum(shares: &Shares) -> Result<Decimal> {
    shares
        .values()
        .try_fold(Decimal::ZERO, |sum, part| total(sum, *part))
}

/// The net amount and the tax by position in the distribution, as the sync books them.
fn computed(
    values: &Values,
    line: &Line,
    refund: bool,
    taxes: &BTreeMap<i64, (TaxDef, Arc<str>)>,
    repartitions: &[Repartition],
    increment: &Increment,
) -> Result<(Decimal, Shares)> {
    let defs: Vec<TaxDef> = line
        .taxes
        .iter()
        .filter_map(|tax| taxes.get(tax).map(|(def, _)| def.clone()))
        .collect();
    let result = compute_line(
        values.price_only,
        BaseLine {
            price_unit: values.price_unit,
            quantity: values.quantity,
            discount: values.discount,
            taxes: &defs,
            increment,
        },
    )?;
    let mut shares = Shares::new();
    for tax in &result.taxes {
        let parts = distribute(
            tax.amount,
            side(repartitions, tax.tax_id, refund),
            increment,
        )?;
        for (position, (_, part)) in parts.into_iter().enumerate() {
            shares.insert((tax.tax_id, position), part);
        }
    }
    Ok((result.total_excluded, shares))
}
