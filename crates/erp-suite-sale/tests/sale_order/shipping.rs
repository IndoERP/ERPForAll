// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shipping methods of `stock_delivery`: the charge on a quotation.
use super::*;
use crate::prices::{dec, foreign_rates};

/// Sales and Inventory with the shipping methods, installed the way an administrator adds them.
async fn with_shipping() -> (TestDb, Orm) {
    let (db, installed) = cloned_sales_with_pool(8, true).await;
    drop(installed);
    let system = system_for_pool(db.pool().clone(), true);
    let installed = Box::pin(system.button_immediate_install(
        &system.system_env(Context::new()),
        &[ModuleName::new("stock_delivery").unwrap()],
    ))
    .await
    .unwrap();
    assert!(
        installed.post_commit.is_clean(),
        "{:?}",
        installed.post_commit
    );
    (db, installed.orm)
}

/// A shipping method that bills `charge` at a fixed price; `free_over` is its limit for free
/// shipping.
async fn method(
    tx: &mut Transaction,
    name: &str,
    charge: i64,
    price: &str,
    free_over: Option<&str>,
) -> i64 {
    tx.env()
        .records("delivery.carrier")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str(name.into()))
                    .set_cell("product_id", Cell::Id(charge))
                    .set_cell("fixed_price", Cell::Decimal(dec(price)))
                    .set_cell("free_over", Cell::Bool(free_over.is_some()))
                    .set_cell("amount", Cell::Decimal(dec(free_over.unwrap_or("0")))),
            ],
        )
        .await
        .unwrap()
        .ids()[0]
}

/// Add Shipping with `carrier`: the lines of the order besides the goods, as name and price.
async fn charged(tx: &mut Transaction, order: &Records, carrier: i64) -> Vec<(String, Decimal)> {
    write(
        tx,
        order,
        RawVals::new().set_cell("carrier_id", Cell::Id(carrier)),
    )
    .await
    .unwrap();
    act(tx, order, "action_add_shipping").await.unwrap();
    tx.flush().await.unwrap();
    let rows = tx
        .query(
            "SELECT l.name,l.price_unit,l.product_uom_qty,o.delivery_price FROM sale_order_line l
             JOIN sale_order o ON o.id=l.order_id JOIN product_product p ON p.id=l.product_id
             JOIN product_template t ON t.id=p.product_tmpl_id
             WHERE o.id=$1 AND t.type='service' ORDER BY l.id",
            &[&order.ids()[0]],
        )
        .await
        .unwrap();
    rows.iter()
        .map(|row| {
            let price: Decimal = row.get(1);
            assert_eq!(row.get::<_, Decimal>(2), Decimal::ONE);
            assert_eq!(
                row.get::<_, Decimal>(3),
                price,
                "the order shows its charge"
            );
            (row.get(0), price.normalize())
        })
        .collect()
}

/// The form `view` of `model` as `tx`'s user opens it.
async fn form(tx: &mut Transaction, model: &str, module: &str, view: &str) -> String {
    let company = xmlid(tx, "base", "main_company").await;
    let view = xmlid(tx, module, view).await;
    let env = tx.env().with_company(company).unwrap();
    let described = erp_addon_web::metadata_test_support::test_get_views(
        &env,
        tx,
        model,
        vec![Value::list([Value::Int(view), Value::str("form")])],
        32 * 1024 * 1024,
    )
    .await
    .unwrap_or_else(|error| panic!("the {model} form opens: {error}"));
    erp_sdk::serde_json::to_string(&described).unwrap()
}

#[test]
fn an_order_has_one_shipping_charge_in_its_own_currency() {
    run(async {
        let (db, installed) = with_shipping().await;
        let mut tx = erp_testkit::begin_audited_fixture(&installed, SUPERUSER_ID)
            .await
            .unwrap();
        admin(&mut tx).await;
        let world = world(&mut tx).await;
        let salesperson = user(&mut tx, "shipping-sales", "group_sale_salesman").await;
        let day = Date::from_ymd(2026, 1, 1).unwrap();
        // one unit of the foreign currency is 16,000 of the company's
        let (_, foreign) = foreign_rates(&mut tx, &world, day, "0.0000625").await;
        let pricelist = tx
            .env()
            .records("product.pricelist")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("name", Cell::Str("Abroad".into()))
                        .set_cell("currency_id", Cell::Id(foreign)),
                ],
            )
            .await
            .unwrap()
            .ids()[0];
        let goods = product(&mut tx, "Shipped goods", "consu").await;
        let fee = product(&mut tx, "Courier charges", "service").await;
        let haul = product(&mut tx, "Truck charges", "service").await;
        let courier = method(&mut tx, "Courier", fee, "50000", None).await;
        let truck = method(&mut tx, "Own truck", haul, "150000", Some("1050000")).await;
        let night = method(&mut tx, "Night truck", haul, "170000", None).await;
        let export = method(&mut tx, "Export courier", fee, "160000", Some("5000000")).await;

        let (home, line, _) =
            order_with_product(&mut tx, &world, salesperson, goods, RawVals::new()).await;
        let (abroad, far_line, _) = order_with_product(
            &mut tx,
            &world,
            salesperson,
            goods,
            RawVals::new().set_cell("pricelist_id", Cell::Id(pricelist)),
        )
        .await;
        for (line, quantity, price) in [(line, "10", "100000"), (far_line, "1", "100")] {
            tx.env()
                .records("sale.order.line")
                .unwrap()
                .browse([line])
                .unwrap()
                .write(
                    &mut tx,
                    RawVals::new()
                        .set_cell("product_uom_qty", Cell::Decimal(dec(quantity)))
                        .set_cell("price_unit", Cell::Decimal(dec(price))),
                )
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        drop(tx);

        let orm = policy_orm(&db, &installed).await;
        let mut tx = orm.begin(UserId::new(salesperson).unwrap()).await.unwrap();
        assert!(
            form(&mut tx, "sale.order", "sale", "view_order_form")
                .await
                .contains("action_add_shipping")
        );
        let orders = tx.env().records("sale.order").unwrap();
        let order = orders.browse([home]).unwrap();
        // Another method replaces the charge, and the charge before it is not counted as goods:
        // with it the order would reach the truck's limit for free shipping.
        for (carrier, name, price) in [
            (courier, "Courier", "50000"),
            (truck, "Own truck", "150000"),
            (truck, "Own truck", "150000"),
            (night, "Night truck", "170000"),
            (export, "Export courier", "160000"),
        ] {
            assert_eq!(
                charged(&mut tx, &order, carrier).await,
                [(name.to_owned(), dec(price))]
            );
            assert_eq!(
                order.cell(&mut tx, "amount_untaxed").await.unwrap(),
                Cell::Decimal(dec("1000000") + dec(price)),
                "{name}"
            );
        }

        // 160,000 is 10.00 abroad; goods of 1,000 are worth 16,000,000 and ship for free.
        let order = orders.browse([abroad]).unwrap();
        assert_eq!(
            charged(&mut tx, &order, export).await,
            [("Export courier".to_owned(), dec("10"))]
        );
        let line = tx
            .env()
            .records("sale.order.line")
            .unwrap()
            .browse([far_line])
            .unwrap();
        write(
            &mut tx,
            &line,
            RawVals::new().set_cell("price_unit", Cell::Decimal(dec("1000"))),
        )
        .await
        .unwrap();
        assert_eq!(
            charged(&mut tx, &order, export).await,
            [("Export courier".to_owned(), Decimal::ZERO)]
        );
        tx.rollback().await.unwrap();
        drop(tx);
        drop(orm);
        db.cleanup().await.unwrap();
    });
}
