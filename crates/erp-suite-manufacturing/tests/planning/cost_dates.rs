// SPDX-License-Identifier: MIT OR Apache-2.0
//! Openings, standard prices and closes that are posted before or after the movements of a product.
use super::*;
use erp_addon_stock::{QuantChange, QuantKey, apply_quant_changes};

impl Buyer {
    /// Count goods into the warehouse without a movement, as they were there before the book.
    async fn on_hand(&self, tx: &mut Transaction, quantity: i64) {
        let key = QuantKey::new(self.f.company, self.f.item, self.warehouse(tx).await.0);
        apply_quant_changes(tx, &[QuantChange::new(key, whole(quantity), Decimal::ZERO)])
            .await
            .unwrap();
    }

    /// The stock location and the delivery operation of the warehouse.
    async fn warehouse(&self, tx: &mut Transaction) -> (i64, i64) {
        let row = tx
            .query(
                "SELECT lot_stock_id,out_type_id FROM stock_warehouse WHERE company_id=$1 ORDER BY id LIMIT 1",
                &[&self.f.company],
            )
            .await
            .unwrap()
            .remove(0);
        (row.get(0), row.get(1))
    }

    async fn sell_one(&self, tx: &mut Transaction) {
        let (bin, operation) = self.warehouse(tx).await;
        let customer = xid(tx, "stock", "stock_location_customers").await;
        self.f
            .transfer(tx, Cell::Id(operation), bin, customer)
            .await;
        self.hand_over(tx, self.operator).await;
    }

    async fn draft(
        &self,
        tx: &mut Transaction,
        kind: &str,
        day: Date,
        quantity: i64,
        amount: i64,
    ) -> Records {
        create(
            tx,
            "stock.cost.adjustment",
            RawVals::new()
                .set_cell("name", text(kind))
                .set_cell("company_id", Cell::Id(self.f.company))
                .set_cell("product_id", Cell::Id(self.f.item))
                .set_cell("date", Cell::Date(day))
                .set_cell("kind", text(kind))
                .set_cell("quantity", Cell::Decimal(whole(quantity)))
                .set_cell("amount", Cell::Decimal(whole(amount)))
                .set_cell("reason", text("Approved price list and count sheet")),
        )
        .await
    }

    async fn submit(&self, tx: &mut Transaction, request: &Records) {
        request
            .call::<_, ()>(tx, "action_submit", ())
            .await
            .unwrap();
    }

    /// The reviewer tries to approve this request and reads why it is not possible.
    async fn denied(&self, tx: &mut Transaction, request: &Records) -> String {
        self.hand_over(tx, self.reviewer).await;
        let request = tx
            .env()
            .records("stock.cost.adjustment")
            .unwrap()
            .browse(request.ids())
            .unwrap();
        let reason = tx
            .savepoint(async |tx| request.call::<_, ()>(tx, "action_approve", ()).await)
            .await
            .unwrap_err()
            .to_string();
        self.hand_over(tx, self.operator).await;
        reason
    }

    /// Quantity, value and last posting date of the product.
    async fn pool(&self, tx: &mut Transaction) -> (Decimal, Decimal, Date) {
        let row = tx
            .query(
                "SELECT quantity,value,last_date FROM stock_cost_pool WHERE book_id=$1 AND product_id=$2",
                &[&self.f.book, &self.f.item],
            )
            .await
            .unwrap()
            .remove(0);
        (row.get(0), row.get(1), row.get(2))
    }
}

/// A company with standard costs that lives behind UTC, so that a test can reach the next day.
async fn standard() -> (erp_testkit::TestDb, Buyer, Transaction) {
    let (db, mut b, mut tx) = Buyer::setup().await;
    let opening = account(&mut tx, b.f.company, "INV3000", "equity").await;
    tx.execute(
        "UPDATE stock_posting_book SET method='standard',opening_id=$2 WHERE id=$1",
        &[&b.f.book, &opening],
    )
    .await
    .unwrap();
    tx.invalidate_all().await.unwrap();
    b.f.today = b.travel(&mut tx, "Pacific/Pago_Pago").await;
    (db, b, tx)
}

async fn item(tx: &mut Transaction) -> i64 {
    create(
        tx,
        "product.product",
        RawVals::new()
            .set_cell("name", text("Standard component"))
            .set_cell("type", text("consu"))
            .set_cell("is_storable", Cell::Bool(true)),
    )
    .await
    .int()
    .unwrap()
}

#[test]
fn the_opening_stock_is_entered_after_the_standard_price() {
    run(|| async {
        let (_db, mut b, mut tx) = standard().await;
        let start = Date::from_days(b.f.today.days() - 2);
        let mut sold = 0;
        // The count agrees with the standard price, and then it does not.
        for amount in [500_000, 450_000] {
            b.f.item = item(&mut tx).await;
            b.on_hand(&mut tx, 10).await;
            let price = b
                .draft(&mut tx, "standard_revaluation", b.f.today, 0, 50_000)
                .await;
            b.submit(&mut tx, &price).await;
            b.approve(&mut tx, &price).await;
            assert_eq!(
                b.pool(&mut tx).await,
                (Decimal::ZERO, Decimal::ZERO, b.f.today)
            );

            let before = posted(&mut tx, b.variance).await;
            let opening = b.draft(&mut tx, "opening", start, 10, amount).await;
            b.submit(&mut tx, &opening).await;
            b.approve(&mut tx, &opening).await;
            assert_eq!(
                b.pool(&mut tx).await,
                (whole(10), whole(500_000), b.f.today)
            );
            assert_eq!(
                posted(&mut tx, b.variance).await - before,
                whole(amount - 500_000)
            );
            let again = b.draft(&mut tx, "opening", start, 10, amount).await;
            b.submit(&mut tx, &again).await;
            let reason = b.denied(&mut tx, &again).await;
            assert!(reason.contains("only once"), "{reason}");

            b.sell_one(&mut tx).await;
            sold += 1;
            assert_eq!(b.pool(&mut tx).await, (whole(9), whole(450_000), b.f.today));
            assert_eq!(posted(&mut tx, b.cost).await, whole(sold * 50_000));
        }

        // Goods that came with a receipt are not opening stock.
        b.f.item = item(&mut tx).await;
        let price = b
            .draft(&mut tx, "standard_revaluation", start, 0, 50_000)
            .await;
        b.submit(&mut tx, &price).await;
        b.approve(&mut tx, &price).await;
        let (_, receipt) = b.order(&mut tx, 3).await;
        receipt
            .call::<_, ()>(&mut tx, "button_validate", ())
            .await
            .unwrap();
        let opening = b.draft(&mut tx, "opening", start, 3, 150_000).await;
        b.submit(&mut tx, &opening).await;
        let reason = b.denied(&mut tx, &opening).await;
        assert!(reason.contains("must precede movements"), "{reason}");
        assert_eq!(b.pool(&mut tx).await, (whole(3), whole(150_000), b.f.today));
    });
}

#[test]
fn an_adjustment_waits_for_its_date_and_the_goods_keep_moving() {
    run(|| async {
        let (_db, b, mut tx) = standard().await;
        b.on_hand(&mut tx, 10).await;
        let opening = b.draft(&mut tx, "opening", b.f.today, 10, 500_000).await;
        b.submit(&mut tx, &opening).await;
        b.approve(&mut tx, &opening).await;

        let ahead = Date::from_days(b.f.today.days() + 1);
        let price = b
            .draft(&mut tx, "standard_revaluation", ahead, 0, 60_000)
            .await;
        let early = tx
            .savepoint(async |tx| price.call::<_, ()>(tx, "action_submit", ()).await)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            early.contains("still ahead") && early.contains(&ahead.to_string()),
            "{early}"
        );
        // A request that was submitted before the rule waits as well.
        tx.execute(
            "UPDATE stock_cost_adjustment SET state='submitted',submitted_by=$2 WHERE id=$1",
            &[&price.int().unwrap(), &b.operator],
        )
        .await
        .unwrap();
        tx.invalidate_all().await.unwrap();
        let early = b.denied(&mut tx, &price).await;
        assert!(early.contains("still ahead"), "{early}");
        b.sell_one(&mut tx).await;
        assert_eq!(b.pool(&mut tx).await, (whole(9), whole(450_000), b.f.today));

        let arrived = b.travel(&mut tx, "Pacific/Kiritimati").await;
        assert!(arrived >= ahead);
        b.approve(&mut tx, &price).await;
        assert_eq!(b.pool(&mut tx).await, (whole(9), whole(540_000), ahead));
        b.sell_one(&mut tx).await;
        assert_eq!(b.pool(&mut tx).await, (whole(8), whole(480_000), arrived));
    });
}
