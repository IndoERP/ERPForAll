// SPDX-License-Identifier: MIT OR Apache-2.0
//! The dated amounts of a schedule, computed once when it starts and kept as its
//! recognition periods.

use erp_sdk::money::Increment;
use erp_sdk::prelude::*;

use super::compute_deferred_period_amount_inc;
use crate::fiscal::calendar::add_months;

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

    #[test]
    fn equal_plan_refuses_terms_it_cannot_schedule() {
        let start = ymd(2024, 1, 1);
        assert!(equal(Decimal::ZERO, 3, 1, start, &cents()).is_err());
        assert!(equal(Decimal::ONE, 0, 1, start, &cents()).is_err());
        assert!(equal(Decimal::ONE, 3, 0, start, &cents()).is_err());
    }
}
