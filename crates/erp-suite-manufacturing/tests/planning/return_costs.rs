// SPDX-License-Identifier: MIT OR Apache-2.0
//! A physical return, its credit and a later receipt correction must agree in the general ledger.
use super::*;

impl SalesFixture {
    /// Buy and sell one complete lot. The customer returns some or all of it.
    async fn billed_return(
        &self,
        tx: &mut Transaction,
        sold: i64,
        billed: i64,
        back: i64,
        elsewhere: bool,
    ) -> (Records, Records) {
        let (_, receipt) = self.setup.buy(tx, sold, 100, RawVals::new()).await;
        receipt
            .related(tx, "move_line_ids")
            .await
            .unwrap()
            .write(tx, RawVals::new().set_cell("lot_name", text("RETURNED")))
            .await
            .unwrap();
        action_done(&receipt, tx, "button_validate").await;
        let order = self.order(tx, sold, 150).await;
        action_done(&order, tx, "action_confirm").await;
        let delivery = order.related(tx, "direct_delivery_id").await.unwrap();
        action_done(&delivery, tx, "action_assign").await;
        action_done(&delivery, tx, "button_validate").await;
        let invoice = document(tx, &order, "action_create_draft_invoice").await;
        if billed < sold {
            invoice
                .related(tx, "invoice_line_ids")
                .await
                .unwrap()
                .write(
                    tx,
                    RawVals::new().set_cell("quantity", Cell::Decimal(billed.into())),
                )
                .await
                .unwrap();
        }
        action_done(&invoice, tx, "action_post").await;
        let unbilled = (sold - billed) * 100;
        self.balances(tx, 0, billed * 100, unbilled, 0).await;

        let destination = if elsewhere {
            let branch = create(
                tx,
                "stock.warehouse",
                RawVals::new()
                    .set_cell("company_id", Cell::Id(self.setup.company))
                    .set_cell("name", text("Returns store"))
                    .set_cell("code", text("RET")),
            )
            .await;
            Some(branch.cell(tx, "lot_stock_id").await.unwrap())
        } else {
            None
        };
        let delivered = delivery.related(tx, "move_line_ids").await.unwrap();
        let returned = return_goods(tx, &delivery, &delivered, back, destination).await;
        self.balances(tx, back * 100, billed * 100, unbilled - back * 100, 0)
            .await;
        (order, returned)
    }

    async fn balances(
        &self,
        tx: &mut Transaction,
        stock: i64,
        cost: i64,
        interim: i64,
        freight: i64,
    ) {
        for (name, account, expected) in [
            ("Inventory", self.asset, stock),
            ("COGS", self.cogs, cost),
            ("Stock Interim", self.interim, interim),
            ("Landed cost clearing", self.freight, freight),
        ] {
            assert_eq!(
                posted_balance(tx, account).await,
                Decimal::from(expected),
                "{name}"
            );
        }
    }

    async fn assert_reconciled(&self, tx: &mut Transaction) {
        let book = self.setup.ledger(tx);
        tx.invalidate_records(&book, Some(&["delivered_balance"]))
            .await
            .unwrap();
        let Cell::Str(report) = book.cell(tx, "delivered_balance").await.unwrap() else {
            unreachable!("Delivered balance expected")
        };
        assert!(report.starts_with("Total · "), "{report}");
        assert_eq!(
            report
                .rsplit_once("Balance ")
                .unwrap()
                .1
                .parse::<Decimal>()
                .unwrap(),
            Decimal::ZERO
        );
    }

    /// Submit the signed correction on the original receipt and have a second manager approve it.
    async fn correct(&self, tx: &mut Transaction, inventory: i64, cogs: i64, interim: i64) {
        let f = self.setup;
        let receipt = tx
            .query(
                "SELECT id,cost_site_id FROM stock_cost_distribution
                 WHERE book_id=$1 AND product_id=$2 AND event='receipt'",
                &[&f.book, &f.item],
            )
            .await
            .unwrap()
            .remove(0);
        let request = create(
            tx,
            "stock.cost.adjustment",
            RawVals::new()
                .set_cell("name", text("Freight correction"))
                .set_cell("company_id", Cell::Id(f.company))
                .set_cell("product_id", Cell::Id(f.item))
                .set_cell("site_id", Cell::Id(receipt.get(1)))
                .set_cell("date", Cell::Date(f.today))
                .set_cell("kind", text("landed_cost"))
                .set_cell("receipt_id", Cell::Id(receipt.get(0)))
                .set_cell("amount", Cell::Decimal((inventory + cogs + interim).into()))
                .set_cell("reason", text("Revised freight charge")),
        )
        .await;
        action_done(&request, tx, "action_submit").await;
        let review = request.with_user(self.reviewer);
        let Cell::Str(preview) = review.cell(tx, "current_estimate").await.unwrap() else {
            unreachable!("Allocation preview expected on the submitted correction")
        };
        for (name, value) in [
            ("Inventory ", inventory),
            ("COGS ", cogs),
            ("Delivered interim ", interim),
        ] {
            let amount = preview
                .split(" · ")
                .find_map(|part| part.strip_prefix(name));
            assert_eq!(
                amount.unwrap().parse::<Decimal>().unwrap(),
                Decimal::from(value),
                "{preview}"
            );
        }
        action_done(&review, tx, "action_approve").await;
        action_done(&review, tx, "action_approve").await;
        assert_eq!(review.cell(tx, "state").await.unwrap(), text("posted"));
    }

    async fn credit(&self, tx: &mut Transaction, returned: &Records, units: i64) {
        for left in (1..=units).rev() {
            let note = document(tx, returned, "action_credit_return").await;
            let item = note.related(tx, "invoice_line_ids").await.unwrap();
            assert_eq!(
                item.cell(tx, "quantity").await.unwrap(),
                Cell::Decimal(left.into())
            );
            if left > 1 {
                item.write(
                    tx,
                    RawVals::new().set_cell("quantity", Cell::Decimal(Decimal::ONE)),
                )
                .await
                .unwrap();
            }
            let before = posted_balance(tx, self.interim).await;
            action_done(&note, tx, "action_post").await;
            assert_eq!(
                posted_balance(tx, self.interim).await - before,
                Decimal::from(100)
            );
        }
        let retry = returned
            .call::<_, Value>(tx, "action_credit_return", ())
            .await
            .unwrap_err();
        assert!(
            retry.message().contains("awaiting a credit note"),
            "{retry}"
        );
    }
}

#[test]
fn partial_return_credits_reverse_the_original_cost_in_either_posting_order() {
    run(|| async {
        let f = SalesFixture::new("fifo", "site").await;
        // One unit stays sold. Also split a two-unit return between two credit notes.
        for (back, change, credit_first) in [
            (1, 10, false),
            (1, -10, false),
            (1, 10, true),
            (1, -10, true),
            (2, 10, false),
        ] {
            let mut tx = f.begin().await;
            let (_, returned) = f
                .billed_return(&mut tx, back + 1, back + 1, back, false)
                .await;
            if credit_first {
                f.credit(&mut tx, &returned, back).await;
                f.balances(&mut tx, back * 100, 100, 0, 0).await;
            }
            f.correct(&mut tx, change * back, change, 0).await;
            if !credit_first {
                assert_eq!(
                    posted_balance(&mut tx, f.interim).await,
                    Decimal::from(-100 * back)
                );
                f.credit(&mut tx, &returned, back).await;
            }
            let unit = 100 + change;
            f.balances(&mut tx, back * unit, unit, 0, -(back + 1) * change)
                .await;
            f.assert_reconciled(&mut tx).await;
            tx.rollback().await.unwrap();
        }
    });
}

#[test]
fn corrections_after_full_credit_leave_interim_cleared_in_both_warehouses() {
    run(|| async {
        let f = SalesFixture::new("fifo", "site").await;
        for (elsewhere, change) in [(true, 10), (true, -10), (false, 10), (false, -10)] {
            let mut tx = f.begin().await;
            let (_, returned) = f.billed_return(&mut tx, 1, 1, 1, elsewhere).await;
            f.credit(&mut tx, &returned, 1).await;
            f.balances(&mut tx, 100, 0, 0, 0).await;
            // A return into a different cost pool keeps the original value at that site.
            let (inventory, cogs) = if elsewhere { (0, change) } else { (change, 0) };
            f.correct(&mut tx, inventory, cogs, 0).await;
            f.balances(&mut tx, 100 + inventory, cogs, 0, -change).await;
            f.assert_reconciled(&mut tx).await;
            tx.rollback().await.unwrap();
        }
    });
}

#[test]
fn a_pending_return_credit_does_not_take_the_unbilled_units_cost_change() {
    run(|| async {
        let f = SalesFixture::new("fifo", "site").await;
        for elsewhere in [false, true] {
            let mut tx = f.begin().await;
            let (order, returned) = f.billed_return(&mut tx, 2, 1, 1, elsewhere).await;
            // The billed unit came back. The customer kept only the unbilled one.
            let (inventory, cost) = if elsewhere { (100, 10) } else { (110, 0) };
            f.correct(&mut tx, inventory - 100, cost, 10).await;
            f.balances(&mut tx, inventory, 100 + cost, 10, -20).await;
            f.credit(&mut tx, &returned, 1).await;
            f.balances(&mut tx, inventory, cost, 110, -20).await;
            let rest = document(&mut tx, &order, "action_create_draft_invoice").await;
            action_done(&rest, &mut tx, "action_post").await;
            f.balances(&mut tx, inventory, 110 + cost, 0, -20).await;
            f.assert_reconciled(&mut tx).await;
            tx.rollback().await.unwrap();
        }
    });
}
