// SPDX-License-Identifier: MIT OR Apache-2.0
//! The dated amounts of a schedule, computed once when it starts and kept as its
//! recognition periods.

use erp_sdk::money::Increment;
use erp_sdk::prelude::*;

use super::compute_deferred_period_amount_inc;
use crate::fiscal::calendar::{FiscalYearEnd, PERIODS_PER_YEAR, add_months};

/// One planned recognition: its posting date and amount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Planned {
    pub date: Date,
    pub amount: Decimal,
}

/// Equal installments every `interval` months from `start`; the last one takes the rounding
/// remainder. Every date is counted from `start`, so a schedule that starts on the 31st returns
/// to the 31st after a shorter month.
pub(crate) fn equal(
    total: Decimal,
    periods: i32,
    interval: i32,
    start: Date,
    inc: &Increment,
) -> Result<Vec<Planned>> {
    if interval <= 0 {
        return Err(Error::user("Interval months must be greater than zero."));
    }
    (1..=periods.max(1))
        .map(|index| {
            let months = interval
                .checked_mul(index - 1)
                .ok_or_else(|| Error::user("The schedule runs past the supported dates."))?;
            Ok(Planned {
                date: add_months(start, months)?,
                amount: compute_deferred_period_amount_inc(total, periods, index, inc)?,
            })
        })
        .collect()
}

/// How many fiscal periods the service period `from..=to` touches.
pub(crate) fn fiscal_periods(from: Date, to: Date, year_end: &FiscalYearEnd) -> Result<i64> {
    if to < from {
        return Err(Error::validation(format!(
            "The end date ({to}) is before the start date ({from})."
        )));
    }
    let (first, last) = (year_end.period_of(from)?, year_end.period_of(to)?);
    Ok(
        (i64::from(last.year()) - i64::from(first.year())) * i64::from(PERIODS_PER_YEAR)
            + i64::from(last.number)
            - i64::from(first.number)
            + 1,
    )
}

/// One installment for every fiscal period the service period `from..=to` touches, in
/// proportion to the days of the service period inside it and dated on the last of those days.
/// The installments add up to `total` exactly.
pub(crate) fn daily(
    total: Decimal,
    from: Date,
    to: Date,
    year_end: &FiscalYearEnd,
    inc: &Increment,
) -> Result<Vec<Planned>> {
    let count = usize::try_from(fiscal_periods(from, to, year_end)?)
        .map_err(|_| Error::invariant("A service period touches at least one fiscal period."))?;
    let slices = year_end.periods_between(from, to, count)?;
    let weights: Vec<(i64, Decimal)> = slices
        .iter()
        .zip(0_i64..)
        .map(|(period, index)| {
            let days = period.date_to.min(to).days() - period.date_from.max(from).days() + 1;
            (index, Decimal::from(days))
        })
        .collect();
    let shares = erp_addon_analytic::split_proportional_increment(total, &weights, inc.clone())?;
    Ok(slices
        .iter()
        .zip(shares)
        .map(|(period, (_, amount))| Planned {
            date: period.date_to.min(to),
            amount,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn ymd(y: i32, m: u32, d: u32) -> Date {
        Date::from_ymd(y, m, d).unwrap()
    }

    fn cents() -> Increment {
        Increment::new(Decimal::new(1, 2)).unwrap()
    }

    #[test]
    fn equal_plan_keeps_the_total_and_the_day_of_month() {
        let total = Decimal::from_str("100.00").unwrap();
        let plan = equal(total, 3, 1, ymd(2024, 1, 31), &cents()).unwrap();
        let dates: Vec<Date> = plan.iter().map(|p| p.date).collect();
        assert_eq!(
            dates,
            [ymd(2024, 1, 31), ymd(2024, 2, 29), ymd(2024, 3, 31)]
        );
        let amounts: Vec<Decimal> = plan.iter().map(|p| p.amount).collect();
        assert_eq!(amounts.iter().sum::<Decimal>(), total);
        assert_eq!(amounts[2], Decimal::from_str("33.34").unwrap());
    }

    fn daily_plan(total: &str, from: Date, to: Date, year_end: (i64, i64)) -> Vec<(Date, Decimal)> {
        let year_end = FiscalYearEnd::new(year_end.0, year_end.1).unwrap();
        daily(dec(total), from, to, &year_end, &cents())
            .unwrap()
            .into_iter()
            .map(|p| (p.date, p.amount))
            .collect()
    }

    fn dec(value: &str) -> Decimal {
        Decimal::from_str(value).unwrap()
    }

    #[test]
    fn daily_plan_follows_the_days_of_each_fiscal_period() {
        // 17 days of January, a leap February, March and 14 days of April: 91 days
        assert_eq!(
            daily_plan("910.00", ymd(2024, 1, 15), ymd(2024, 4, 14), (31, 12)),
            [
                (ymd(2024, 1, 31), dec("170.00")),
                (ymd(2024, 2, 29), dec("290.00")),
                (ymd(2024, 3, 31), dec("310.00")),
                (ymd(2024, 4, 14), dec("140.00")),
            ]
        );
        // cents that do not divide go to the largest remainders, and the total is kept
        let amounts: Vec<Decimal> =
            daily_plan("100.00", ymd(2024, 1, 1), ymd(2024, 3, 31), (31, 12))
                .into_iter()
                .map(|(_, amount)| amount)
                .collect();
        assert_eq!(amounts, [dec("34.07"), dec("31.87"), dec("34.06")]);
        // a fiscal year that ends on the 15th has periods from the 16th to the 15th
        assert_eq!(
            daily_plan("60.00", ymd(2024, 1, 1), ymd(2024, 2, 29), (15, 6)),
            [
                (ymd(2024, 1, 15), dec("15.00")),
                (ymd(2024, 2, 15), dec("31.00")),
                (ymd(2024, 2, 29), dec("14.00")),
            ]
        );
        assert_eq!(
            daily_plan("5.00", ymd(2024, 2, 29), ymd(2024, 2, 29), (31, 12)),
            [(ymd(2024, 2, 29), dec("5.00"))]
        );
    }

    #[test]
    fn fiscal_periods_are_counted_across_years_and_a_reversed_range_is_refused() {
        let december = FiscalYearEnd::new(31, 12).unwrap();
        let counted = fiscal_periods(ymd(2024, 11, 20), ymd(2026, 1, 5), &december);
        assert_eq!(counted.unwrap(), 15);
        let mid_june = FiscalYearEnd::new(15, 6).unwrap();
        let counted = fiscal_periods(ymd(2024, 6, 15), ymd(2024, 6, 16), &mid_june);
        assert_eq!(counted.unwrap(), 2);
        assert!(fiscal_periods(ymd(2024, 2, 2), ymd(2024, 2, 1), &december).is_err());
        assert!(
            daily(
                Decimal::ONE,
                ymd(2024, 2, 2),
                ymd(2024, 2, 1),
                &december,
                &cents()
            )
            .is_err()
        );
    }

    #[test]
    fn equal_plan_refuses_terms_it_cannot_schedule() {
        let start = ymd(2024, 1, 1);
        assert!(equal(Decimal::ZERO, 3, 1, start, &cents()).is_err());
        assert!(equal(Decimal::ONE, 0, 1, start, &cents()).is_err());
        assert!(equal(Decimal::ONE, 3, 0, start, &cents()).is_err());
    }
}
