// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::{
    models::PosConfig,
    wire::{add, amount, relation, text},
};
use erp_sdk::{
    SearchOptions,
    prelude::*,
    serde_json::{Value as Json, json},
};
use std::collections::BTreeMap;

#[methods(PosConfig, addon = "point_of_sale")]
impl PosConfig {
    #[compute(depends=["session_ids","session_ids.state","session_ids.starts_at","session_ids.cashier_id","session_ids.sales","session_ids.refunds","session_ids.cash_difference"],depends_context=["uid","allowed_company_ids"])]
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
            out.set(
                idx,
                PosConfig::LAST_CLOSED_SESSION_ID,
                closed.rec_ids().first().copied(),
            )?;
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

/// Amounts keep the sign on the source receipts. The dashboard and its drill-down
/// both select POS business dates (including receipts synchronized after that date).
#[derive(Default)]
struct DaySales {
    paid: (i64, Decimal),
    refunded: (i64, Decimal),
}

fn receipt_domain(register: i64, company: i64, day: Date) -> Vec<Json> {
    vec![
        json!(["session_id.config_id", "=", register]),
        json!(["company_id", "=", company]),
        json!(["business_date", "=", day.to_string()]),
    ]
}

fn company_day_filter(dates: &BTreeMap<i64, Date>) -> Result<Domain> {
    let mut options = Vec::with_capacity(dates.len());
    for (&company, day) in dates {
        options.push(
            Domain::field("company_id")?.eq(company)
                & Domain::field("business_date")?.eq(day.to_string()),
        );
    }
    Ok(Domain::or(options))
}

fn card(
    base: &[Json],
    currencies: &BTreeMap<i64, DaySales>,
    closing: Option<(i64, i64, Decimal)>,
) -> Json {
    let mut stats = Vec::new();
    for (&currency, figures) in currencies {
        for (state, label, (count, amount)) in [
            ("paid", "Sales today", figures.paid),
            ("refund", "Refunds today", figures.refunded),
        ] {
            let mut domain = base.to_vec();
            domain.push(json!(["currency_id", "=", currency]));
            domain.push(json!(["state", "=", state]));
            stats.push(json!({
                "label":label, "count":count, "amount":amount.to_string(), "currency_id":currency,
                "action":"point_of_sale.order_window", "domain":domain, "context":{}, "tone":"neutral"
            }));
        }
    }
    if let Some((session, currency, variance)) = closing {
        stats.push(json!({
            "label":"Last closing variance", "count":1, "amount":variance.to_string(), "currency_id":currency,
            "action":"point_of_sale.session_window", "domain":[["id","=",session]], "context":{},
            "tone":if variance.is_zero() { "neutral" } else { "warning" }
        }));
    }
    json!({"v":1,"buttons":[],"stats":stats,"chart":null})
}

#[methods(PosConfig, addon = "point_of_sale")]
impl PosConfig {
    #[compute(
        depends=["company_id","company_id.tz","currency_id","last_closed_session_id","last_variance","session_ids.order_ids","session_ids.order_ids.state","session_ids.order_ids.total","session_ids.order_ids.currency_id","session_ids.order_ids.business_date"],
        depends_context=["uid","allowed_company_ids"]
    )]
    async fn _overview_card(
        this: &RecordSet<PosConfig>,
        tx: &mut Transaction,
        out: &mut Assign<'_, PosConfig>,
    ) -> Result<()> {
        let companies = this.as_records().related(tx, "company_id").await?;
        let dates: BTreeMap<i64, Date> = companies.call(tx, "_business_dates", ()).await?;
        // Group the day's visible receipts once for the register page. Relational group
        // values share their prefetch set, so reading config_id batches the shift lookup.
        let domain = Domain::field("session_id.config_id")?.in_(this.as_records().ids())
            & company_day_filter(&dates)?
            & Domain::field("state")?.in_(vec!["paid", "refund"]);
        let groups = this
            .env()
            .records("pos.order")?
            ._read_group(
                tx,
                ReadGroup::new(domain)
                    .groupby(["session_id", "company_id", "currency_id", "state"])
                    .aggregates(["__count", "total:sum"]),
            )
            .await?;
        let mut figures = BTreeMap::<(i64, i64), BTreeMap<i64, DaySales>>::new();
        for row in groups.rows() {
            let [
                GroupValue::Records(session),
                company,
                currency,
                GroupValue::Str(state),
                GroupValue::Int(count),
                GroupValue::Decimal(total),
            ] = row.as_slice()
            else {
                return Err(Error::invariant("Invalid POS receipt aggregate."));
            };
            let company = company
                .record_id()
                .ok_or_else(|| Error::invariant("POS receipt has no company."))?;
            let currency = currency
                .record_id()
                .ok_or_else(|| Error::invariant("POS receipt has no currency."))?;
            let register = relation(session.cell(tx, "config_id").await?)?;
            let amounts = figures
                .entry((register, company.get()))
                .or_default()
                .entry(currency.get())
                .or_default();
            let bucket = match state.as_ref() {
                "paid" => &mut amounts.paid,
                "refund" => &mut amounts.refunded,
                _ => return Err(Error::invariant("Unexpected POS receipt state.")),
            };
            bucket.0 = bucket
                .0
                .checked_add(*count)
                .ok_or_else(|| Error::invariant("POS receipt count overflow."))?;
            bucket.1 = add(bucket.1, *total)?;
        }
        for (idx, reg) in this.as_records().iter().enumerate() {
            let company = relation(reg.cell(tx, "company_id").await?)?;
            let currency = relation(reg.cell(tx, "currency_id").await?)?;
            let register = reg.int()?;
            let day = dates
                .get(&company)
                .ok_or_else(|| Error::invariant("Missing register company calendar."))?;
            let base = receipt_domain(register, company, *day);
            let mut currencies = figures.remove(&(register, company)).unwrap_or_default();
            currencies.entry(currency).or_default();
            let closed = reg.related(tx, "last_closed_session_id").await?;
            let closing = if closed.is_empty() {
                None
            } else {
                Some((
                    closed.int()?,
                    relation(closed.cell(tx, "currency_id").await?)?,
                    amount(reg.cell(tx, "last_variance").await?)?,
                ))
            };
            let json = card(&base, &currencies, closing);
            out.set(idx, PosConfig::OVERVIEW_CARD, Some(json.to_string().into()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_utc_instant_uses_each_companys_business_day_in_counts_and_links() -> Result<()> {
        let utc = DateTime::parse_odoo("2026-11-29 17:05:00").unwrap();
        let jakarta = Date::context_today_at("Asia/Jakarta", utc)?;
        let london = Date::context_today_at("Europe/London", utc)?;
        let dates = BTreeMap::from([(10, jakarta), (11, london)]);
        let expected = Domain::from_json(&json!([
            "|",
            "&",
            ["company_id", "=", 10],
            ["business_date", "=", "2026-11-30"],
            "&",
            ["company_id", "=", 11],
            ["business_date", "=", "2026-11-29"]
        ]))?;
        assert_eq!(company_day_filter(&dates)?, expected);
        assert_eq!(
            receipt_domain(7, 10, jakarta)[2],
            json!(["business_date", "=", "2026-11-30"])
        );
        assert_eq!(
            receipt_domain(8, 11, london)[2],
            json!(["business_date", "=", "2026-11-29"])
        );
        Ok(())
    }

    #[test]
    fn date_company_currency_and_state_match_the_source_rows() {
        let day = Date::from_ymd(2026, 11, 29).unwrap();
        let amounts = BTreeMap::from([
            (
                12,
                DaySales {
                    paid: (2, Decimal::from(950_000)),
                    refunded: (1, Decimal::from(-150_000)),
                },
            ),
            (
                27,
                DaySales {
                    paid: (1, Decimal::from(125)),
                    ..Default::default()
                },
            ),
        ]);
        let base = receipt_domain(7, 10, day);
        let card = card(&base, &amounts, Some((42, 12, Decimal::from(-500))));
        let stats = card["stats"].as_array().unwrap();
        assert_eq!(stats.len(), 5);
        for (stat, (currency, state, count, amount)) in stats.iter().zip([
            (12, "paid", 2, "950000"),
            (12, "refund", 1, "-150000"),
            (27, "paid", 1, "125"),
            (27, "refund", 0, "0"),
        ]) {
            assert_eq!(
                stat["domain"],
                json!([
                    ["session_id.config_id", "=", 7],
                    ["company_id", "=", 10],
                    ["business_date", "=", "2026-11-29"],
                    ["currency_id", "=", currency],
                    ["state", "=", state]
                ])
            );
            assert_eq!(stat["count"], count);
            assert_eq!(stat["amount"], amount);
            assert_eq!(stat["currency_id"], currency);
            assert_eq!(stat["action"], "point_of_sale.order_window");
        }
        assert_eq!(stats[4]["domain"], json!([["id", "=", 42]]));
        assert_eq!(stats[4]["action"], "point_of_sale.session_window");
        assert_eq!(stats[4]["tone"], "warning");
        assert_eq!(stats[4]["amount"], "-500");
        let other = receipt_domain(8, 11, day);
        assert_ne!(base, other);
    }

    #[test]
    fn overview_action_domain_selects_only_the_first_active_company() {
        use erp_sdk::expr::{EvalContext, ExprValue, eval_ast, parse};
        let xml = include_str!("../views/operations.xml");
        let (_, board) = xml
            .split_once("<record id=\"config_board_window\"")
            .unwrap();
        let (_, field) = board.split_once("<field name=\"domain\">").unwrap();
        let (source, _) = field.split_once("</field>").unwrap();
        let ast = parse(source).unwrap();
        for ids in [[10, 11], [11, 10]] {
            let context = ExprValue::dict_str([(
                "allowed_company_ids",
                ExprValue::list(ids.map(ExprValue::Int).to_vec()),
            )]);
            assert_eq!(
                ExprValue::list(vec![
                    ExprValue::tuple(vec![
                        ExprValue::str("active"),
                        ExprValue::str("="),
                        ExprValue::Bool(true)
                    ]),
                    ExprValue::tuple(vec![
                        ExprValue::str("company_id"),
                        ExprValue::str("="),
                        ExprValue::Int(ids[0])
                    ]),
                ]),
                eval_ast(&ast, &EvalContext::standard().with_var("context", context)).unwrap(),
            );
        }
    }

    #[test]
    fn empty_register_shows_zero_in_register_currency_and_no_invented_closing() {
        let day = Date::from_ymd(2026, 11, 29).unwrap();
        let card = card(
            &receipt_domain(9, 2, day),
            &BTreeMap::from([(15, DaySales::default())]),
            None,
        );
        let stats = card["stats"].as_array().unwrap();
        assert_eq!(stats.len(), 2);
        assert!(
            stats
                .iter()
                .all(|s| s["count"] == 0 && s["amount"] == "0" && s["currency_id"] == 15)
        );
    }
}
