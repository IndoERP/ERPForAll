// SPDX-License-Identifier: MIT OR Apache-2.0
use erp_sdk::prelude::*;

/// Round points once per receipt. The last partial refund takes any remaining points.
pub(crate) fn earning(amount: Decimal, step: Decimal) -> Result<Decimal> {
    if amount < Decimal::ZERO || step <= Decimal::ZERO {
        return Err(Error::validation(
            "Earning requires a nonnegative sale and a positive earning step.",
        ));
    }
    amount
        .checked_div(step)
        .map(|v| v.floor())
        .ok_or_else(|| Error::validation("Earned points overflow."))
}

pub(crate) fn return_points(
    sale: Decimal,
    earned: Decimal,
    already: Decimal,
    refund: Decimal,
) -> Result<Decimal> {
    let cumulative = already
        .checked_add(refund)
        .ok_or_else(|| Error::validation("Refund amount overflow."))?;
    if refund <= Decimal::ZERO || cumulative > sale || sale <= Decimal::ZERO {
        return Err(Error::validation(
            "The refund exceeds the remaining eligible sale.",
        ));
    }
    let proportion = |n: Decimal| -> Result<Decimal> {
        if n == sale {
            return Ok(earned);
        }
        earned
            .checked_mul(n)
            .and_then(|v| v.checked_div(sale))
            .map(|v| v.floor())
            .ok_or_else(|| Error::validation("Refunded points overflow."))
    };
    Ok(proportion(cumulative)? - proportion(already)?)
}

pub(crate) fn expired_offset(
    requested: Decimal,
    rate: Decimal,
    released: Decimal,
    claimed: Decimal,
) -> Result<Decimal> {
    if rate <= Decimal::ZERO
        || claimed > released
        || claimed < Decimal::ZERO
        || requested < Decimal::ZERO
    {
        return Err(Error::invariant("Inconsistent expired benefit history."));
    }
    let available = (released - claimed)
        .checked_div(rate)
        .ok_or_else(|| Error::validation("Expired point allocation overflow."))?;
    Ok(requested.min(available.floor()))
}

pub(crate) fn key(input: &str) -> Result<()> {
    if input.is_empty()
        || input.len() > 240
        || input.trim() != input
        || input.chars().any(char::is_control)
    {
        return Err(Error::validation(
            "Use a reference of 1 to 240 printable characters.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn earn_and_three_partial_returns_conserve_points() {
        let n = Decimal::from;
        assert_eq!(earning(n(1000), n(300)).unwrap(), n(3));
        assert_eq!(return_points(n(1000), n(3), n(0), n(333)).unwrap(), n(0));
        assert_eq!(return_points(n(1000), n(3), n(333), n(333)).unwrap(), n(1));
        assert_eq!(return_points(n(1000), n(3), n(666), n(334)).unwrap(), n(2));
        assert!(return_points(n(1000), n(3), n(900), n(101)).is_err());
    }
    #[test]
    fn refund_of_expired_points_only_recovers_the_unallocated_balance() {
        let n = Decimal::from;
        assert_eq!(expired_offset(n(5), n(100), n(400), n(100)).unwrap(), n(3));
        assert_eq!(expired_offset(n(5), n(100), n(400), n(400)).unwrap(), n(0));
        assert!(expired_offset(n(5), n(100), n(400), n(500)).is_err());
    }
    #[test]
    fn receipt_and_reservation_references_support_printed_order_numbers() {
        assert!(key("Toko Bandung / INV 003").is_ok());
        assert!(key(&"x".repeat(240)).is_ok());
        for invalid in ["", " trailing", "embedded\ttab", &"x".repeat(241)] {
            assert!(key(invalid).is_err());
        }
    }
    #[test]
    fn invalid_rates_and_references_fail() {
        assert!(earning(Decimal::ONE, Decimal::ZERO).is_err());
        assert!(earning(-Decimal::ONE, Decimal::ONE).is_err());
        assert!(key("").is_err());
        assert!(key("bad\nkey").is_err());
    }
}
