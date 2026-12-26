// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an order puts into stock and work in progress, and how its cost is settled.
use super::*;

const MATERIAL_PRICE: i64 = 50_000;

struct Plant {
    f: Config,
    wip: i64,
    warehouse: i64,
    preparer: i64,
    manager: i64,
}

struct Order {
    record: Records,
    product: i64,
    component: i64,
    output: i64,
}

/// A factory with moving average costs whose book started five days ago.
async fn plant() -> (erp_testkit::TestDb, Plant, Transaction) {
    let (db, p, mut tx) = plant_from(-5).await;
    p.assign_wip(&mut tx, p.f.today).await;
    (db, p, tx)
}

async fn plant_from(days: i32) -> (erp_testkit::TestDb, Plant, Transaction) {
    let (db, initial) = installed(&["mrp_valuation", "purchase_stock"], false).await;
    let mut tx = erp_testkit::begin_audited_fixture(&initial, SUPERUSER_ID)
        .await
        .unwrap();
    let company = xid(&mut tx, "base", "main_company").await;
    // The company lives behind UTC, so that a test can move it into the next day.
    timezone(&mut tx, company, "Pacific/Pago_Pago").await;
    let f = Config::starting(&mut tx, days).await;
    let accounting = xid(&mut tx, "account", "group_account_manager").await;
    let preparer = staff(&mut tx, company, accounting, "cost-preparer").await;
    let manager = staff(&mut tx, company, accounting, "cost-manager").await;
    let mut tx = operate(&db, &initial, tx, company).await;
    let wip = account(&mut tx, company, "INV1400", "asset_current").await;
    let warehouse = tx
        .query(
            "SELECT id FROM stock_warehouse WHERE company_id=$1 ORDER BY id LIMIT 1",
            &[&company],
        )
        .await
        .unwrap()[0]
        .get(0);
    let plant = Plant {
        f,
        wip,
        warehouse,
        preparer,
        manager,
    };
    (db, plant, tx)
}

async fn timezone(tx: &mut Transaction, company: i64, zone: &str) -> Date {
    tx.env()
        .records("res.company")
        .unwrap()
        .browse([company])
        .unwrap()
        .write(tx, RawVals::new().set_cell("tz", text(zone)))
        .await
        .unwrap();
    tx.flush().await.unwrap();
    erp_addon_base::company_calendar::business_date(tx, company)
        .await
        .unwrap()
}

impl Plant {
    async fn assign_wip(&self, tx: &mut Transaction, day: Date) {
        self.f
            .ledger(tx)
            .write(
                tx,
                RawVals::new()
                    .set_cell("wip_id", Cell::Id(self.wip))
                    .set_cell("change_from", Cell::Date(day))
                    .set_cell("change_reason", text("Start production accounting")),
            )
            .await
            .unwrap();
    }

    async fn material(&self, tx: &mut Transaction, quantity: i64) {
        let (_, receipt) = self
            .f
            .buy(tx, quantity, MATERIAL_PRICE, RawVals::new())
            .await;
        receipt
            .call::<_, ()>(tx, "button_validate", ())
            .await
            .unwrap();
    }

    /// Release an order for a new product that takes two units of material each.
    async fn order(&self, tx: &mut Transaction, issue: &str, quantity: i64) -> Order {
        let product = create(
            tx,
            "product.product",
            RawVals::new()
                .set_cell("name", text("Assembled pump"))
                .set_cell("type", text("consu"))
                .set_cell("is_storable", Cell::Bool(true)),
        )
        .await
        .int()
        .unwrap();
        let bom = create(
            tx,
            "mrp.bom",
            RawVals::new()
                .set_cell("name", text("Assembled pump"))
                .set_cell("company_id", Cell::Id(self.f.company))
                .set_cell("product_id", Cell::Id(product))
                .set_cell("revision", text("1"))
                .set_cell(
                    "effective_from",
                    Cell::Date(Date::from_ymd(2024, 1, 1).unwrap()),
                ),
        )
        .await;
        for (item, role, units, method) in [
            (self.f.item, "component", 2, issue),
            (product, "primary", 1, "manual"),
        ] {
            create(
                tx,
                "mrp.bom.line",
                RawVals::new()
                    .set_cell("bom_id", Cell::Id(bom.int().unwrap()))
                    .set_cell("product_id", Cell::Id(item))
                    .set_cell("role", text(role))
                    .set_cell("quantity", Cell::Decimal(units.into()))
                    .set_cell("issue_method", text(method)),
            )
            .await;
        }
        bom.call::<_, ()>(tx, "action_publish", ()).await.unwrap();
        let record = create(
            tx,
            "mrp.production",
            RawVals::new()
                .set_cell("bom_id", Cell::Id(bom.int().unwrap()))
                .set_cell("warehouse_id", Cell::Id(self.warehouse))
                .set_cell("quantity", Cell::Decimal(quantity.into())),
        )
        .await;
        record
            .call::<_, ()>(tx, "action_release", ())
            .await
            .unwrap();
        let rows = tx
            .query(
                "SELECT id FROM mrp_material WHERE production_id=$1 ORDER BY role='primary'",
                &[&record.int().unwrap()],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        Order {
            record,
            product,
            component: rows[0].get(0),
            output: rows[1].get(0),
        }
    }

    /// Prepare, submit and approve the settlement with two people. Returns the posted amounts.
    async fn settle(&self, tx: &mut Transaction, order: &Order) -> Vec<Decimal> {
        // The accountant's clock is a day behind the company's after a change of `timezone`.
        order
            .record
            .with_user(self.preparer)
            .with_context([("tz", Value::str("Pacific/Pago_Pago"))])
            .call::<_, Value>(tx, "action_mrp_settle", ())
            .await
            .unwrap();
        let documents = order.documents(tx, "production_settlement", "draft").await;
        self.approve(tx, &documents).await;
        let mut amounts = Vec::new();
        for document in documents.iter() {
            let Cell::Decimal(amount) = document.cell(tx, "amount").await.unwrap() else {
                unreachable!("A settlement has an amount")
            };
            amounts.push(amount);
        }
        amounts
    }

    async fn approve(&self, tx: &mut Transaction, documents: &Records) {
        for (user, step) in [
            (self.preparer, "action_submit"),
            (self.manager, "action_approve"),
        ] {
            for document in documents.iter() {
                document
                    .with_user(user)
                    .call::<_, ()>(tx, step, ())
                    .await
                    .unwrap();
            }
        }
        for document in documents.iter() {
            assert_eq!(document.cell(tx, "state").await.unwrap(), text("posted"));
        }
    }

    async fn wip_balance(&self, tx: &mut Transaction) -> Decimal {
        tx.flush().await.unwrap();
        tx.query(
            "SELECT COALESCE(SUM(l.balance),0) FROM account_move_line l
             JOIN account_move m ON m.id=l.move_id WHERE l.account_id=$1 AND m.state='posted'",
            &[&self.wip],
        )
        .await
        .unwrap()[0]
            .get(0)
    }
}

impl Order {
    async fn post(
        &self,
        tx: &mut Transaction,
        kind: &str,
        material: i64,
        quantity: i64,
        original: Option<i64>,
    ) -> i64 {
        self.attempt(tx, kind, material, quantity, original)
            .await
            .unwrap()
    }

    async fn attempt(
        &self,
        tx: &mut Transaction,
        kind: &str,
        material: i64,
        quantity: i64,
        original: Option<i64>,
    ) -> erp_sdk::prelude::Result<i64> {
        let event = create(
            tx,
            "mrp.event",
            RawVals::new()
                .set_cell("production_id", Cell::Id(self.record.int().unwrap()))
                .set_cell("material_id", Cell::Id(material))
                .set_cell("kind", text(kind))
                .set_cell("quantity", Cell::Decimal(quantity.into()))
                .set_cell("original_id", original.map_or(Cell::Null, Cell::Id))
                .set_cell("reason", text("Recorded on the shop floor")),
        )
        .await;
        event.call::<_, ()>(tx, "action_post", ()).await?;
        event.int()
    }

    async fn consume(&self, tx: &mut Transaction, quantity: i64) -> i64 {
        self.post(tx, "consume", self.component, quantity, None)
            .await
    }

    async fn produce(&self, tx: &mut Transaction, quantity: i64) -> i64 {
        self.post(tx, "produce", self.output, quantity, None).await
    }

    /// What every receipt of the finished product was worth when it came in, oldest first.
    async fn receipts(&self, tx: &mut Transaction) -> Vec<Decimal> {
        tx.query(
            "SELECT source_value FROM stock_cost_distribution
             WHERE product_id=$1 AND event='production_receipt' ORDER BY id",
            &[&self.product],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect()
    }

    async fn stock_value(&self, tx: &mut Transaction) -> Decimal {
        tx.query(
            "SELECT value FROM stock_cost_pool WHERE product_id=$1",
            &[&self.product],
        )
        .await
        .unwrap()[0]
            .get(0)
    }

    async fn documents(&self, tx: &mut Transaction, kind: &str, state: &str) -> Records {
        tx.flush().await.unwrap();
        let ids: Vec<i64> = tx
            .query(
                "SELECT a.id FROM stock_cost_adjustment a
                 JOIN stock_cost_distribution d ON d.id=a.receipt_id
                 JOIN mrp_event e ON e.move_id=d.move_id
                 WHERE e.production_id=$1 AND a.kind=$2 AND a.state=$3 ORDER BY a.id",
                &[&self.record.int().unwrap(), &kind, &state],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        tx.env()
            .records("stock.cost.adjustment")
            .unwrap()
            .browse(ids)
            .unwrap()
    }

    async fn close(&self, tx: &mut Transaction) {
        self.record
            .call::<_, ()>(tx, "action_close", ())
            .await
            .unwrap();
        assert_eq!(self.record.cell(tx, "state").await.unwrap(), text("closed"));
    }
}

#[test]
fn a_second_manager_settles_a_short_order_and_the_order_closes() {
    run(|| async {
        let (_db, p, mut tx) = plant().await;
        p.material(&mut tx, 20).await;
        timezone(&mut tx, p.f.company, "Pacific/Kiritimati").await;
        let order = p.order(&mut tx, "manual", 10).await;
        order.consume(&mut tx, 20).await;
        order.produce(&mut tx, 8).await;
        assert_eq!(order.receipts(&mut tx).await, [800_000.into()]);
        assert_eq!(p.wip_balance(&mut tx).await, 200_000.into());
        order
            .record
            .call::<_, ()>(
                &mut tx,
                "action_close_short",
                ("Two pumps failed the pressure test".to_owned(),),
            )
            .await
            .unwrap();
        assert_eq!(p.settle(&mut tx, &order).await, [200_000.into()]);
        assert_eq!(order.stock_value(&mut tx).await, 1_000_000.into());
        assert_eq!(p.wip_balance(&mut tx).await, Decimal::ZERO);
        order.close(&mut tx).await;
    });
}

#[test]
fn every_batch_enters_stock_at_the_cost_of_its_units() {
    run(|| async {
        let (_db, p, mut tx) = plant().await;
        p.material(&mut tx, 40).await;
        // Each output takes its own material.
        let order = p.order(&mut tx, "backflush", 10).await;
        for batches in 1..=2 {
            order.produce(&mut tx, 5).await;
            assert_eq!(
                order.receipts(&mut tx).await,
                vec![Decimal::from(500_000); batches]
            );
            assert_eq!(p.wip_balance(&mut tx).await, Decimal::ZERO);
        }
        assert!(p.settle(&mut tx, &order).await.is_empty());
        order.close(&mut tx).await;

        // Material that is recorded late limits the first batch, and the settlement evens it out.
        let order = p.order(&mut tx, "manual", 10).await;
        order.consume(&mut tx, 4).await;
        order.produce(&mut tx, 5).await;
        assert_eq!(p.wip_balance(&mut tx).await, Decimal::ZERO);
        order.consume(&mut tx, 16).await;
        order.produce(&mut tx, 5).await;
        assert_eq!(
            order.receipts(&mut tx).await,
            [200_000.into(), 800_000.into()]
        );
        assert_eq!(
            p.settle(&mut tx, &order).await,
            [300_000.into(), (-300_000).into()]
        );
        assert_eq!(order.stock_value(&mut tx).await, 1_000_000.into());
        assert_eq!(p.wip_balance(&mut tx).await, Decimal::ZERO);
        order.close(&mut tx).await;
    });
}

#[test]
fn output_received_again_after_rework_or_unbuild_keeps_its_cost() {
    run(|| async {
        let (_db, p, mut tx) = plant().await;
        p.material(&mut tx, 40).await;
        let order = p.order(&mut tx, "manual", 10).await;
        order.consume(&mut tx, 20).await;
        let first = order.produce(&mut tx, 10).await;
        order
            .post(&mut tx, "rework", order.output, 2, Some(first))
            .await;
        assert_eq!(p.wip_balance(&mut tx).await, 200_000.into());
        order.produce(&mut tx, 2).await;
        assert_eq!(
            order.receipts(&mut tx).await,
            [1_000_000.into(), 200_000.into()]
        );
        assert_eq!(p.wip_balance(&mut tx).await, Decimal::ZERO);
        assert!(p.settle(&mut tx, &order).await.is_empty());
        order.close(&mut tx).await;

        let order = p.order(&mut tx, "manual", 10).await;
        let issue = order.consume(&mut tx, 20).await;
        let first = order.produce(&mut tx, 10).await;
        order
            .post(&mut tx, "unbuild", order.output, 10, Some(first))
            .await;
        order
            .post(&mut tx, "unbuild", order.component, 20, Some(issue))
            .await;
        assert_eq!(p.wip_balance(&mut tx).await, Decimal::ZERO);
        order.consume(&mut tx, 20).await;
        order.produce(&mut tx, 10).await;
        assert_eq!(
            order.receipts(&mut tx).await,
            [1_000_000.into(), 1_000_000.into()]
        );
        assert_eq!(p.wip_balance(&mut tx).await, Decimal::ZERO);
        assert!(p.settle(&mut tx, &order).await.is_empty());
        order.close(&mut tx).await;
    });
}
