// SPDX-License-Identifier: MIT OR Apache-2.0
//! Side-effect free pricing. Monetary values on the wire are exact decimal strings.
use std::collections::BTreeSet;

use erp_sdk::money::{Increment, RoundingMode, canonical_string, parse_decimal};
use erp_sdk::serde_json::{Value as Json, json};
use erp_sdk::{Date, Decimal, Error, Result};

pub(crate) fn text<'a>(v: &'a Json, field: &str) -> Result<&'a str> {
    v[field]
        .as_str()
        .ok_or_else(|| Error::validation(format!("Expected text for {field}.")))
}
pub(crate) fn id(v: &Json, field: &str) -> Result<i64> {
    v[field]
        .as_i64()
        .filter(|i| *i > 0)
        .ok_or_else(|| Error::validation(format!("Expected an ID for {field}.")))
}
fn number(v: &Json, field: &str) -> Result<Decimal> {
    parse_decimal(text(v, field)?).map_err(|e| Error::validation(format!("{field}: {e}")))
}
fn flag(v: &Json, field: &str) -> Result<bool> {
    v[field]
        .as_bool()
        .ok_or_else(|| Error::validation(format!("Expected true/false for {field}.")))
}
pub(crate) fn bounded(s: &str, max: usize) -> Result<&str> {
    if s.trim().is_empty() || s.len() > max || s.chars().any(char::is_control) {
        return Err(Error::validation(
            "Invalid empty, control or overlong identifier.",
        ));
    }
    Ok(s)
}
pub(crate) fn date(s: &str) -> Result<Date> {
    Date::parse_odoo(s).ok_or_else(|| Error::validation("Expected an ISO calendar date."))
}
fn array<'a>(row: &'a Json, key: &str, max: usize) -> Result<&'a [Json]> {
    row[key]
        .as_array()
        .filter(|a| a.len() <= max)
        .map(Vec::as_slice)
        .ok_or_else(|| Error::validation(format!("Invalid or oversized {key} array.")))
}
pub(crate) struct Cart {
    pub company_id: i64,
    pub store_code: String,
    pub currency_id: i64,
    pub date: Date,
    pub rounding: Decimal,
    pub member: bool,
    pub offline: bool,
    pub code: String,
    pub lines: Vec<Item>,
    pub payments: Vec<Tender>,
}
pub(crate) struct Item {
    pub key: String,
    pub product_id: i64,
    pub qty: Decimal,
    pub unit_price: Decimal,
}
pub(crate) struct Tender {
    pub method: String,
    pub amount: Decimal,
}
impl Cart {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.len() > 512 * 1024 {
            return Err(Error::validation("Basket exceeds 512 KiB."));
        }
        let v: Json = erp_sdk::serde_json::from_str(raw)
            .map_err(|e| Error::validation(format!("Invalid basket: {e}")))?;
        let mut keys = BTreeSet::new();
        let mut lines = Vec::new();
        for item in array(&v, "lines", 500)? {
            let key = bounded(text(item, "key")?, 128)?;
            if !keys.insert(key) {
                return Err(Error::validation("Basket line keys must be unique."));
            }
            let qty = number(item, "qty")?;
            let unit_price = number(item, "unit_price")?;
            if qty <= Decimal::ZERO
                || qty > Decimal::from(1_000_000_000)
                || unit_price < Decimal::ZERO
                || unit_price > Decimal::from(1_000_000_000_000_i64)
            {
                return Err(Error::validation("Invalid basket quantity or unit price."));
            }
            lines.push(Item {
                key: key.into(),
                product_id: id(item, "product_id")?,
                qty,
                unit_price,
            });
        }
        if lines.is_empty() {
            return Err(Error::validation("A basket needs at least one line."));
        }
        let mut payments = Vec::new();
        for row in array(&v, "payments", 50)? {
            let amount = number(row, "amount")?;
            if amount < Decimal::ZERO {
                return Err(Error::validation("A tender amount cannot be negative."));
            }
            payments.push(Tender {
                method: bounded(text(row, "method")?, 96)?.into(),
                amount,
            });
        }
        let rounding = number(&v, "rounding")?;
        if rounding <= Decimal::ZERO {
            return Err(Error::validation("Currency rounding must be positive."));
        }
        let code = match v.get("code") {
            None | Some(Json::Null) => "",
            Some(code) => code
                .as_str()
                .filter(|s| s.len() <= 128)
                .ok_or_else(|| Error::validation("Invalid promotion code."))?,
        };
        Ok(Self {
            company_id: id(&v, "company_id")?,
            store_code: bounded(text(&v, "store_code")?, 96)?.into(),
            currency_id: id(&v, "currency_id")?,
            date: date(text(&v, "date")?)?,
            rounding,
            member: flag(&v, "member")?,
            offline: flag(&v, "offline")?,
            code: code.into(),
            lines,
            payments,
        })
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Percent,
    Fixed,
    Buy,
    Spend,
    Member,
    Payment,
}
impl Kind {
    pub fn read(s: &str) -> Result<Self> {
        match s {
            "percent" => Ok(Self::Percent),
            "fixed" => Ok(Self::Fixed),
            "buy" => Ok(Self::Buy),
            "spend" => Ok(Self::Spend),
            "member" => Ok(Self::Member),
            "payment" => Ok(Self::Payment),
            _ => Err(Error::validation(format!("Unknown promotion kind {s}."))),
        }
    }
}
#[derive(Clone, Default)]
pub(crate) struct Rule {
    pub id: i64,
    pub campaign_id: i64,
    pub name: String,
    pub version: String,
    pub definition: Json,
    pub kind: Kind,
    pub sequence: i32,
    pub stack: bool,
    pub products: Vec<i64>,
    pub any_product: bool,
    pub min_qty: Decimal,
    pub minimum: Decimal,
    pub fixed: Decimal,
    pub percent: Decimal,
    pub max_discount: Decimal,
    pub code: String,
    pub member_only: bool,
    pub methods: Vec<String>,
    pub uses_limit: i32,
    pub uses: i32,
    pub quantity_limit: Decimal,
    pub quantity_used: Decimal,
    pub gift_id: Option<i64>,
    pub gift_qty: Decimal,
}
/// Stable content identity; redemption counters change without changing the definition.
pub(crate) fn version(definition: &Json) -> String {
    let mut canonical = definition.clone();
    canonical.sort_all_objects();
    let (bytes, _) = erp_sdk::blob::digests(canonical.to_string().as_bytes());
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Rule {
    pub fn from_snapshot(snapshot: &Json) -> Result<Self> {
        let v = &snapshot["definition"];
        let hash = text(snapshot, "version")?;
        if version(v) != hash {
            return Err(Error::validation(
                "The stored promotion definition does not match its version.",
            ));
        }
        let mut ids = array(v, "products", 100_000)?
            .iter()
            .map(|i| {
                i.as_i64()
                    .filter(|x| *x > 0)
                    .ok_or_else(|| Error::validation("Invalid product ID in promotion."))
            })
            .collect::<Result<Vec<_>>>()?;
        ids.sort_unstable();
        ids.dedup();
        let counter = |obj: &Json, key: &str| {
            obj[key]
                .as_i64()
                .and_then(|i| i32::try_from(i).ok())
                .ok_or_else(|| Error::validation(format!("Invalid promotion {key}.")))
        };
        Ok(Self {
            id: id(v, "id")?,
            campaign_id: id(v, "campaign_id")?,
            name: text(v, "name")?.into(),
            version: hash.into(),
            definition: v.clone(),
            kind: Kind::read(text(v, "kind")?)?,
            sequence: counter(v, "sequence")?,
            stack: flag(v, "stack")?,
            products: ids,
            any_product: flag(v, "any_product")?,
            min_qty: number(v, "min_qty")?,
            minimum: number(v, "minimum")?,
            fixed: number(v, "fixed")?,
            percent: number(v, "percent")?,
            max_discount: number(v, "max_discount")?,
            code: text(v, "code")?.into(),
            member_only: flag(v, "member_only")?,
            methods: array(v, "methods", 128)?
                .iter()
                .map(|m| {
                    m.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| Error::validation("Invalid tender code."))
                })
                .collect::<Result<Vec<_>>>()?,
            uses_limit: counter(v, "uses_limit")?,
            uses: counter(snapshot, "uses")?,
            quantity_limit: number(v, "quantity_limit")?,
            quantity_used: number(snapshot, "quantity_used")?,
            gift_id: v["gift_id"].as_i64(),
            gift_qty: number(v, "gift_qty")?,
        })
    }
}
pub(crate) struct Priced {
    key: String,
    product_id: i64,
    qty: Decimal,
    gross: Decimal,
    discount: Decimal,
    net: Decimal,
}
pub(crate) struct Gift {
    rule_id: i64,
    pub product_id: i64,
    pub qty: Decimal,
}
pub(crate) struct Application {
    pub rule_id: i64,
    pub qty: Decimal,
    pub discount: Decimal,
    pub detail: Json,
    pub definition: Json,
}
pub(crate) struct Rejection {
    rule_id: i64,
    reason: &'static str,
    uses_remaining: Option<i32>,
    qty_remaining: Option<String>,
}
pub(crate) struct Quote {
    pub lines: Vec<Priced>,
    pub gifts: Vec<Gift>,
    pub applications: Vec<Application>,
    pub rejected: Vec<Rejection>,
    pub total: Decimal,
    pub discount: Decimal,
}
impl Quote {
    pub fn json(&self) -> Json {
        let lines = self
            .lines
            .iter()
            .map(|line| {
                json!({
                    "key": line.key, "product_id": line.product_id, "qty": s(line.qty),
                    "gross": s(line.gross), "discount": s(line.discount), "net": s(line.net),
                })
            })
            .collect::<Vec<_>>();
        let gifts = self
            .gifts
            .iter()
            .map(|gift| {
                json!({
                    "rule_id": gift.rule_id, "product_id": gift.product_id, "qty": s(gift.qty),
                })
            })
            .collect::<Vec<_>>();
        let rejected = self
            .rejected
            .iter()
            .map(|item| {
                json!({
                    "rule_id": item.rule_id, "reason": item.reason,
                    "uses_remaining": item.uses_remaining, "qty_remaining": item.qty_remaining,
                })
            })
            .collect::<Vec<_>>();
        json!({
            "lines": lines,
            "gifts": gifts,
            "applications": self.applications.iter().map(|a| &a.detail).collect::<Vec<_>>(),
            "rejected": rejected,
            "total": s(self.total),
            "discount": s(self.discount)
        })
    }
}
pub(crate) fn s(v: Decimal) -> String {
    canonical_string(v)
}
fn checked(value: Option<Decimal>) -> Result<Decimal> {
    value.ok_or_else(|| Error::validation("Promotion calculation exceeds the decimal range."))
}
fn mul(a: Decimal, b: Decimal) -> Result<Decimal> {
    checked(a.checked_mul(b))
}
fn add(a: Decimal, b: Decimal) -> Result<Decimal> {
    checked(a.checked_add(b))
}
fn div(a: Decimal, b: Decimal) -> Result<Decimal> {
    checked(a.checked_div(b))
}
fn round(grid: &Increment, v: Decimal) -> Result<Decimal> {
    grid.quantize(v, RoundingMode::HalfAwayFromZero)
        .map_err(|e| Error::validation(e.to_string()))
}

pub(crate) fn evaluate(cart: &Cart, mut rules: Vec<Rule>) -> Result<Quote> {
    let grid = Increment::new(cart.rounding).map_err(|e| Error::validation(e.to_string()))?;
    let mut q = Quote {
        lines: Vec::new(),
        gifts: Vec::new(),
        applications: Vec::new(),
        rejected: Vec::new(),
        total: Decimal::ZERO,
        discount: Decimal::ZERO,
    };
    for l in &cart.lines {
        let gross = round(&grid, mul(l.qty, l.unit_price)?)?;
        q.lines.push(Priced {
            key: l.key.clone(),
            product_id: l.product_id,
            qty: l.qty,
            gross,
            discount: Decimal::ZERO,
            net: gross,
        });
        q.total = add(q.total, gross)?;
    }
    // Compounding precedes exclusive offers. Exclusive tiers with a higher qualifying quantity win.
    rules.sort_by(|a, b| {
        b.stack
            .cmp(&a.stack)
            .then_with(|| {
                if a.stack {
                    std::cmp::Ordering::Equal
                } else {
                    b.min_qty.cmp(&a.min_qty)
                }
            })
            .then(a.sequence.cmp(&b.sequence))
            .then(a.id.cmp(&b.id))
    });
    let mut claimed = BTreeSet::new();
    for r in rules {
        let reject = |reason| Rejection {
            rule_id: r.id,
            reason,
            uses_remaining: (r.uses_limit > 0).then(|| (r.uses_limit - r.uses).max(0)),
            qty_remaining: (r.quantity_limit > Decimal::ZERO)
                .then(|| s((r.quantity_limit - r.quantity_used).max(Decimal::ZERO))),
        };
        let scarce = r.uses_limit > 0 || r.quantity_limit > Decimal::ZERO;
        if cart.offline && scarce {
            q.rejected.push(reject("online_quota_required"));
            continue;
        }
        if (r.kind == Kind::Member || r.member_only) && !cart.member {
            q.rejected.push(reject("member_required"));
            continue;
        }
        if !r.code.is_empty() && r.code != cart.code {
            q.rejected.push(reject("code_required"));
            continue;
        }
        if (r.uses_limit > 0 && r.uses >= r.uses_limit)
            || (r.quantity_limit > Decimal::ZERO && r.quantity_used >= r.quantity_limit)
        {
            q.rejected.push(reject("quota_exhausted"));
            continue;
        }
        let whole_order = r.kind == Kind::Payment && r.any_product;
        let target: Vec<_> = q
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                (r.any_product || r.products.binary_search(&l.product_id).is_ok())
                    && (whole_order || r.stack || !claimed.contains(&l.product_id))
            })
            .map(|(i, _)| i)
            .collect();
        let qty = target
            .iter()
            .try_fold(Decimal::ZERO, |sum, &i| add(sum, q.lines[i].qty))?;
        let net = target
            .iter()
            .try_fold(Decimal::ZERO, |sum, &i| add(sum, q.lines[i].net))?;
        if target.is_empty() || qty < r.min_qty || net < r.minimum {
            q.rejected.push(reject("target_or_threshold_not_met"));
            continue;
        }
        let mut quota = if r.quantity_limit > Decimal::ZERO {
            r.quantity_limit - r.quantity_used
        } else {
            Decimal::MAX
        };
        let mut allocations = Vec::new();
        let mut used = Decimal::ZERO;
        let mut discount = Decimal::ZERO;
        if matches!(r.kind, Kind::Buy | Kind::Spend) {
            if !r.methods.is_empty()
                && !cart
                    .payments
                    .iter()
                    .any(|p| p.amount > Decimal::ZERO && r.methods.contains(&p.method))
            {
                q.rejected.push(reject("eligible_payment_required"));
                continue;
            }
            let repetitions = if r.kind == Kind::Buy {
                div(qty, r.min_qty)?.floor()
            } else {
                Decimal::ONE
            };
            used = mul(repetitions, r.gift_qty)?.min(quota);
            if used > Decimal::ZERO {
                let product_id = r
                    .gift_id
                    .ok_or_else(|| Error::validation("Select a promotion gift."))?;
                q.gifts.push(Gift {
                    rule_id: r.id,
                    product_id,
                    qty: used,
                });
                if !whole_order {
                    claimed.extend(target.iter().map(|&i| q.lines[i].product_id));
                }
                allocations.push(json!({"gift_product_id":product_id,"qty":s(used)}));
            }
        } else {
            let mut eligible = net;
            let mut capacity = net;
            if !r.methods.is_empty() {
                eligible = Decimal::ZERO;
                let mut other = Decimal::ZERO;
                for payment in &cart.payments {
                    if r.methods.contains(&payment.method) {
                        eligible = add(eligible, payment.amount)?;
                    } else {
                        other = add(other, payment.amount)?;
                    }
                }
                capacity = (q.total - other).max(Decimal::ZERO).min(net);
            }
            if eligible.is_zero() || capacity.is_zero() {
                q.rejected.push(reject("no_eligible_payment_or_subtotal"));
                continue;
            }
            // Work out each line's entitlement first. A shared tender/campaign cap must be
            // spread across tax bases, including the currency-rounding remainder.
            let mut parts = Vec::new();
            let mut ideal = Decimal::ZERO;
            for &index in &target {
                let line = &q.lines[index];
                let units = line.qty.min(quota);
                if units <= Decimal::ZERO {
                    break;
                }
                let base = mul(line.net, div(units, line.qty)?)?;
                let entitlement = if r.percent > Decimal::ZERO {
                    mul(base, div(r.percent, Decimal::ONE_HUNDRED)?)?
                } else if r.kind == Kind::Payment {
                    base
                } else {
                    mul(r.fixed, units)?.min(base)
                };
                if entitlement > Decimal::ZERO {
                    parts.push((index, units, entitlement));
                    ideal = add(ideal, entitlement)?;
                    quota -= units;
                }
            }
            let ceiling = if r.max_discount > Decimal::ZERO {
                grid.quantize(r.max_discount, RoundingMode::Floor)
                    .map_err(|e| Error::validation(e.to_string()))?
            } else {
                Decimal::MAX
            };
            let award_on = |base: Decimal| -> Result<Decimal> {
                let limit = if r.percent > Decimal::ZERO {
                    mul(base, div(r.percent, Decimal::ONE_HUNDRED)?)?
                } else if r.kind == Kind::Payment {
                    r.fixed.min(base)
                } else {
                    base
                };
                Ok(round(&grid, ideal.min(limit))?.min(ceiling))
            };
            // A checkout supplies the amount actually collected. Once that amount funds the
            // discounted balance, it must reproduce the preview made with the gross tender.
            // A genuinely partial tender still earns the discount only on what it funds.
            let full_award = award_on(capacity)?;
            let award = if eligible >= capacity - full_award {
                full_award
            } else {
                award_on(eligible)?
            };
            let mut cumulative = Decimal::ZERO;
            for (index, units, entitlement) in parts {
                let line = &mut q.lines[index];
                cumulative = add(cumulative, entitlement)?;
                let cumulative_share = if cumulative == ideal {
                    award
                } else {
                    round(&grid, mul(award, div(cumulative, ideal)?)?)?
                };
                let amount = (cumulative_share - discount).min(line.net);
                if amount <= Decimal::ZERO {
                    continue;
                }
                line.net -= amount;
                line.discount += amount;
                discount = add(discount, amount)?;
                used = add(used, units)?;
                if !whole_order {
                    claimed.insert(line.product_id);
                }
                allocations.push(json!({"key":line.key, "product_id":line.product_id, "qty":s(units), "discount":s(amount)}));
            }
        }
        if used.is_zero() {
            q.rejected.push(reject("no_reward"));
            continue;
        }
        q.discount = add(q.discount, discount)?;
        q.total -= discount;
        let detail = json!({
            "rule_id": r.id, "campaign_id": r.campaign_id, "name": r.name,
            "version": r.version, "qty": s(used), "discount": s(discount),
            "allocations": allocations,
            "uses_remaining": (r.uses_limit > 0).then(|| r.uses_limit - r.uses - 1),
            "qty_remaining": (r.quantity_limit > Decimal::ZERO).then(|| s(r.quantity_limit - r.quantity_used - used)),
        });
        q.applications.push(Application {
            rule_id: r.id,
            qty: used,
            discount,
            detail,
            definition: r.definition,
        });
    }
    Ok(q)
}
#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
