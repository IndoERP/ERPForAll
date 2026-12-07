// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shared accounting payment rules.
pub use erp_addon_account::order_payment::*;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]
    use super::*;
    use erp_sdk::prelude::{Date, Decimal};

    fn d(value: i64) -> Decimal {
        Decimal::new(value, 0)
    }

    fn today() -> Date {
        Date::from_ymd(2026, 6, 15).unwrap()
    }

    fn day(year: i32, month: u32, date: u32) -> Option<Date> {
        Date::from_ymd(year, month, date)
    }

    fn bill(total: i64, residual: i64, state: &str, due: Option<Date>) -> Document {
        Document {
            kind: Kind::Invoice,
            payment_state: state.into(),
            amount_total: d(total),
            residual: d(residual),
            due,
        }
    }

    fn refund(total: i64, residual: i64, state: &str) -> Document {
        Document {
            kind: Kind::Refund,
            payment_state: state.into(),
            amount_total: d(total),
            residual: d(residual),
            due: None,
        }
    }

    #[test]
    fn no_posted_document_is_no_bill() {
        let summary = summarize(&[], today());
        assert_eq!(summary.status, Status::NoInvoice);
        assert_eq!(summary.invoiced, Decimal::ZERO);
        assert_eq!(summary.paid, Decimal::ZERO);
        assert_eq!(summary.due, Decimal::ZERO);
        assert!(!summary.has_overdue);
    }

    #[test]
    fn unpaid_bill_is_not_paid_and_overdue_when_past_due() {
        let summary = summarize(&[bill(100, 100, "not_paid", day(2026, 5, 1))], today());
        assert_eq!(summary.status, Status::NotPaid);
        assert_eq!(summary.invoiced, d(100));
        assert_eq!(summary.due, d(100));
        assert_eq!(summary.paid, Decimal::ZERO);
        assert!(summary.has_overdue);
        assert_eq!(summary.oldest_due, day(2026, 5, 1));
        assert_eq!(summary.days_overdue, 45);
    }

    #[test]
    fn partly_paid_bill_is_partial() {
        let summary = summarize(&[bill(100, 60, "partial", day(2026, 7, 1))], today());
        assert_eq!(summary.status, Status::Partial);
        assert_eq!(summary.paid, d(40));
        assert_eq!(summary.due, d(60));
        assert!(!summary.has_overdue);
        assert_eq!(summary.days_overdue, 0);
    }

    #[test]
    fn fully_paid_bill_is_paid() {
        let summary = summarize(&[bill(100, 0, "paid", None)], today());
        assert_eq!(summary.status, Status::Paid);
        assert_eq!(summary.paid, d(100));
        assert_eq!(summary.due, Decimal::ZERO);
    }

    #[test]
    fn bill_waiting_for_its_payment_to_post_is_in_payment() {
        let summary = summarize(&[bill(100, 0, "in_payment", None)], today());
        assert_eq!(summary.status, Status::InPayment);
        assert_eq!(summary.paid, d(100));
    }

    #[test]
    fn credit_beyond_the_bill_is_over_paid() {
        let summary = summarize(
            &[bill(100, 0, "paid", None), refund(30, 30, "not_paid")],
            today(),
        );
        assert_eq!(summary.invoiced, d(70));
        assert_eq!(summary.due, d(-30));
        assert_eq!(summary.paid, d(100));
        assert_eq!(summary.status, Status::OverPaid);
    }

    #[test]
    fn bill_cancelled_by_credit_note_is_reversed() {
        let summary = summarize(
            &[bill(100, 0, "reversed", None), refund(100, 0, "reversed")],
            today(),
        );
        assert_eq!(summary.status, Status::Reversed);
        assert_eq!(summary.invoiced, Decimal::ZERO);
        assert_eq!(summary.paid, Decimal::ZERO);
    }

    #[test]
    fn blocked_bill_wins_over_not_paid() {
        let summary = summarize(&[bill(100, 100, "blocked", None)], today());
        assert_eq!(summary.status, Status::Blocked);
        assert_eq!(summary.due, d(100));
    }

    #[test]
    fn over_paid_wins_over_blocked() {
        let summary = summarize(
            &[
                bill(100, 0, "paid", None),
                bill(10, 10, "blocked", None),
                refund(30, 30, "not_paid"),
            ],
            today(),
        );
        assert_eq!(summary.due, d(-20));
        assert_eq!(summary.status, Status::OverPaid);
    }

    #[test]
    fn reversed_wins_over_a_blocked_credit_note() {
        let summary = summarize(
            &[bill(100, 0, "reversed", None), refund(100, 0, "blocked")],
            today(),
        );
        assert_eq!(summary.status, Status::Reversed);
    }

    #[test]
    fn several_bills_are_summed_and_the_oldest_overdue_date_is_kept() {
        let summary = summarize(
            &[
                bill(100, 100, "not_paid", day(2026, 5, 10)),
                bill(50, 50, "not_paid", day(2026, 4, 1)),
                bill(200, 0, "paid", day(2026, 4, 1)),
            ],
            today(),
        );
        assert_eq!(summary.invoiced, d(350));
        assert_eq!(summary.due, d(150));
        // 200 of the 350 is settled, so something was paid and something is due: partial.
        assert_eq!(summary.paid, d(200));
        assert_eq!(summary.status, Status::Partial);
        assert_eq!(summary.oldest_due, day(2026, 4, 1));
        assert_eq!(summary.days_overdue, 75);
    }

    #[test]
    fn open_bills_with_nothing_paid_are_not_paid() {
        let summary = summarize(
            &[
                bill(100, 100, "not_paid", day(2026, 4, 1)),
                bill(50, 50, "not_paid", None),
            ],
            today(),
        );
        assert_eq!(summary.paid, Decimal::ZERO);
        assert_eq!(summary.status, Status::NotPaid);
    }

    #[test]
    fn settled_bill_is_not_overdue_whatever_its_residual() {
        let summary = summarize(&[bill(100, 100, "paid", day(2026, 1, 1))], today());
        assert_eq!(summary.status, Status::Paid);
        assert_eq!(summary.due, Decimal::ZERO);
        assert!(!summary.has_overdue);
    }

    #[test]
    fn a_bill_due_today_is_not_overdue() {
        let summary = summarize(&[bill(100, 100, "not_paid", day(2026, 6, 15))], today());
        assert!(!summary.has_overdue);
        assert_eq!(summary.days_overdue, 0);
    }

    #[test]
    fn status_keys_are_the_stored_selection_keys() {
        assert_eq!(Status::NoInvoice.key(), "no_invoice");
        assert_eq!(Status::Partial.key(), "partial");
        assert_eq!(Status::OverPaid.key(), "over_paid");
    }
}
