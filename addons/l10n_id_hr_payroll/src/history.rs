// SPDX-License-Identifier: MIT OR Apache-2.0
//! Approved current-year values from native slips and verified migrated payroll history.
use super::{Row, id, money, month_end, text_of};
use erp_sdk::{Load, prelude::*};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone)]
pub(crate) struct Totals {
    pub gross: i64,
    pub deducted: i64,
    pub withheld: i64,
    pub months: BTreeSet<u32>,
}
impl Totals {
    pub(crate) fn add(
        &mut self,
        gross: i64,
        deducted: i64,
        withheld: i64,
        month: u32,
    ) -> Result<()> {
        self.gross = self.gross.checked_add(gross).ok_or_else(overflow)?;
        self.deducted = self.deducted.checked_add(deducted).ok_or_else(overflow)?;
        self.withheld = self.withheld.checked_add(withheld).ok_or_else(overflow)?;
        self.months.insert(month);
        Ok(())
    }
}
fn overflow() -> Error {
    Error::validation("Payroll year-to-date amount is too large.")
}
#[derive(Default, Clone)]
pub(crate) struct Prior {
    pub annual: Totals,
    pub monthly: Totals,
    pub unverified_year: bool,
    pub unverified_month: bool,
}

pub(crate) enum BasisAt<'a> {
    Compute(i64),
    Approved {
        run: i64,
        revisions: &'a BTreeMap<i64, i64>,
    },
}

async fn accepted_reviews(
    tx: &mut Transaction,
    env: &Env,
    slips: &[Row],
    at: &BasisAt<'_>,
) -> Result<BTreeMap<i64, Row>> {
    let model = "hr.payroll.history.tax.review";
    if tx.registry().model(model).is_none() {
        return Ok(BTreeMap::new());
    }
    let mut slots = BTreeMap::new();
    for slip in slips {
        if !matches!(slip.get("tax_totals_verified"), Some(Value::Bool(true))) {
            slots.insert(id(slip.get("id"))?, id(slip.get("employee_id"))?);
        }
    }
    if slots.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut result = BTreeMap::<i64, (i64, Row)>::new();
    for row in env
        .records(model)?
        .search(
            tx,
            &Domain::condition(
                "slip_id",
                Operator::In,
                slots.keys().copied().collect::<Vec<_>>(),
            )?,
        )
        .await?
        .read_with(
            tx,
            &[
                "slip_id",
                "payroll_revision",
                "taxable_gross",
                "pension_deduction",
                "religious_deduction",
                "tax_withheld",
            ],
            Load::Raw,
        )
        .await?
    {
        let slip = id(row.get("slip_id"))?;
        let rev = id(row.get("payroll_revision"))?;
        if let BasisAt::Approved { revisions, .. } = at {
            let limit = slots
                .get(&slip)
                .and_then(|employee| revisions.get(employee))
                .ok_or_else(|| Error::invariant("Missing approved employee revision."))?;
            if rev > *limit {
                continue;
            }
        }
        if result.get(&slip).is_none_or(|(latest, _)| rev > *latest) {
            result.insert(slip, (rev, row));
        }
    }
    Ok(result
        .into_iter()
        .map(|(slip, (_, row))| (slip, row))
        .collect())
}

pub(crate) async fn load(
    tx: &mut Transaction,
    env: &Env,
    company: i64,
    at: BasisAt<'_>,
    period: Date,
    employees: &[i64],
    annual: bool,
) -> Result<BTreeMap<i64, Prior>> {
    let (year, month, _) = period.ymd();
    let start = Date::from_ymd(year, if annual { 1 } else { month }, 1)
        .ok_or_else(|| Error::validation("Invalid payroll period."))?;
    let common = Domain::and([
        Domain::condition("company_id", Operator::Eq, company)?,
        Domain::condition("employee_id", Operator::In, employees.to_vec())?,
        Domain::condition("date_to", Operator::Ge, start.to_string())?,
        // Everything approved for the month counts, also a slip that ends after this batch.
        Domain::condition("date_to", Operator::Le, month_end(period)?.to_string())?,
    ]);
    let mut priors = BTreeMap::<i64, Prior>::new();
    let hist = "hr.payroll.history.slip";
    if tx.registry().model(hist).is_some() {
        let rows = env
            .records(hist)?
            .search(
                tx,
                &Domain::and([
                    common.clone(),
                    Domain::condition("state", Operator::In, vec!["done", "paid"])?,
                ]),
            )
            .await?
            .read_with(
                tx,
                &[
                    "id",
                    "employee_id",
                    "date_to",
                    "tax_totals_verified",
                    "taxable_gross",
                    "tax_withheld",
                    "pension_deduction",
                    "religious_deduction",
                ],
                Load::Raw,
            )
            .await?;
        let mut accepted = accepted_reviews(tx, env, &rows, &at).await?;
        for row in rows {
            let entry = priors.entry(id(row.get("employee_id"))?).or_default();
            let hist_date = record_date(row.get("date_to"))?;
            let same = month == hist_date.ymd().1;
            let row = if matches!(row.get("tax_totals_verified"), Some(Value::Bool(true))) {
                row
            } else if let Some(review) = accepted.remove(&id(row.get("id"))?) {
                review
            } else {
                entry.unverified_year = true;
                entry.unverified_month |= same;
                continue;
            };
            let gross = money(row.get("taxable_gross"))?;
            let deductions = money(row.get("pension_deduction"))?
                .checked_add(money(row.get("religious_deduction"))?)
                .ok_or_else(overflow)?;
            let withheld = money(row.get("tax_withheld"))?;
            entry
                .annual
                .add(gross, deductions, withheld, hist_date.ymd().1)?;
            if same {
                entry.monthly.add(gross, deductions, withheld, month)?;
            }
        }
    }
    let mut native_domain = vec![
        common,
        Domain::condition("state", Operator::Eq, "approved")?,
    ];
    if let BasisAt::Compute(run) = at {
        native_domain.push(Domain::condition("run_id", Operator::Ne, run)?);
    }
    let slips = env
        .records("hr.payslip")?
        .search(tx, &Domain::and(native_domain))
        .await?;
    let mut ownership = BTreeMap::new();
    for r in slips
        .read_with(
            tx,
            &[
                "id",
                "employee_id",
                "date_to",
                "run_id",
                "prior_payroll_revision",
            ],
            Load::Raw,
        )
        .await?
    {
        if let BasisAt::Approved { run, revisions } = &at {
            let employee = id(r.get("employee_id"))?;
            let cutoff = revisions
                .get(&employee)
                .ok_or_else(|| Error::invariant("Missing approved employee revision."))?;
            if id(r.get("run_id"))? != *run && id(r.get("prior_payroll_revision"))? >= *cutoff {
                continue;
            }
        }
        ownership.insert(
            id(r.get("id"))?,
            (
                id(r.get("employee_id"))?,
                record_date(r.get("date_to"))?.ymd().1,
            ),
        );
    }
    let lines = env
        .records("hr.payslip.line")?
        .search(
            tx,
            &Domain::and([
                Domain::condition(
                    "slip_id",
                    Operator::In,
                    ownership.keys().copied().collect::<Vec<_>>(),
                )?,
                Domain::condition(
                    "code",
                    Operator::In,
                    vec!["ID_TAX_GROSS", "ID_TAX_DEDUCTION", "ID_PPH21"],
                )?,
            ]),
        )
        .await?
        .read_with(tx, &["slip_id", "code", "amount"], Load::Raw)
        .await?;
    let mut summarized = BTreeMap::<i64, BTreeMap<String, i64>>::new();
    for r in lines {
        let by_code = summarized.entry(id(r.get("slip_id"))?).or_default();
        by_code.insert(text_of(r.get("code"))?.to_string(), money(r.get("amount"))?);
    }
    for (slip, (employee, m)) in ownership {
        let p = priors.entry(employee).or_default();
        let Some((gross, deduction, tax)) = summarized.get(&slip).and_then(|s| {
            Some((
                *s.get("ID_TAX_GROSS")?,
                *s.get("ID_TAX_DEDUCTION")?,
                *s.get("ID_PPH21")?,
            ))
        }) else {
            p.unverified_year = true;
            p.unverified_month |= m == month;
            continue;
        };
        let tax = tax.checked_neg().ok_or_else(overflow)?;
        p.annual.add(gross, deduction, tax, m)?;
        if month == m {
            p.monthly.add(gross, deduction, tax, m)?;
        }
    }
    Ok(priors)
}
pub(crate) fn record_date(v: Option<&Value>) -> Result<Date> {
    match v {
        Some(Value::Date(d)) => Ok(*d),
        Some(Value::Str(s)) => {
            Date::parse_odoo(s).ok_or_else(|| Error::validation("Invalid payroll date."))
        }
        _ => Err(Error::validation("Missing payroll date.")),
    }
}
