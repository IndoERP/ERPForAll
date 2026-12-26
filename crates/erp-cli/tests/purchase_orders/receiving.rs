// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a warehouse with bins does to the receipt of a confirmed purchase order.

use super::{act, catalog, dec, installed, line_vals, order, run, state, text, user, xmlid};
use erp_orm::{Command, SUPERUSER_ID};
use erp_sdk::prelude::*;

#[test]
fn an_order_larger_than_every_bin_is_confirmed_with_a_ready_receipt() {
    run(async {
        let (db, orm) = installed(&["purchase_stock"]).await;
        let mut tx = erp_testkit::begin_audited_fixture(&orm, SUPERUSER_ID)
            .await
            .unwrap();
        let company = xmlid(&mut tx, "base", "main_company").await;
        let catalog = catalog(&mut tx, company).await;
        let admin_group = xmlid(&mut tx, "base", "group_system").await;
        user(&mut tx, "bins-admin", &[admin_group], &[company]).await;
        let buyer_group = xmlid(&mut tx, "purchase", "group_purchase_user").await;
        let buyer = user(&mut tx, "bins-buyer", &[buyer_group], &[company]).await;
        // the warehouse works with several locations
        let everyone = xmlid(&mut tx, "base", "group_user").await;
        let several = xmlid(&mut tx, "stock", "group_stock_multi_locations").await;
        tx.env()
            .records("res.groups")
            .unwrap()
            .browse([everyone])
            .unwrap()
            .write(
                &mut tx,
                RawVals::new().set_commands(
                    "implied_ids",
                    [Command::link(RecId::from_real(several).unwrap())],
                ),
            )
            .await
            .unwrap();
        let stock: i64 = tx
            .query(
                "SELECT lot_stock_id FROM stock_warehouse WHERE company_id = $1 ORDER BY id LIMIT 1",
                &[&company],
            )
            .await
            .unwrap()[0]
            .get(0);
        let create = async |tx: &mut Transaction, model: &str, vals: RawVals| -> i64 {
            tx.env()
                .records(model)
                .unwrap()
                .create(tx, vec![vals])
                .await
                .unwrap()
                .ids()[0]
        };
        let category = create(
            &mut tx,
            "stock.storage.category",
            RawVals::new()
                .set_cell("name", text("Small bins"))
                .set_cell("company_id", Cell::Id(company))
                .set_cell("allow_new_product", text("mixed")),
        )
        .await;
        create(
            &mut tx,
            "stock.storage.category.capacity",
            RawVals::new()
                .set_cell("storage_category_id", Cell::Id(category))
                .set_cell("product_id", Cell::Id(catalog.bolt))
                .set_cell("quantity", Cell::Decimal(dec("40"))),
        )
        .await;
        create(
            &mut tx,
            "stock.location",
            RawVals::new()
                .set_cell("name", text("Bin 1"))
                .set_cell("usage", text("internal"))
                .set_cell("company_id", Cell::Id(company))
                .set_cell("location_id", Cell::Id(stock))
                .set_cell("storage_category_id", Cell::Id(category)),
        )
        .await;
        create(
            &mut tx,
            "stock.putaway.rule",
            RawVals::new()
                .set_cell("company_id", Cell::Id(company))
                .set_cell("product_id", Cell::Id(catalog.bolt))
                .set_cell("location_in_id", Cell::Id(stock))
                .set_cell("location_out_id", Cell::Id(stock))
                .set_cell("storage_category_id", Cell::Id(category))
                .set_cell("sublocation", text("closest_location")),
        )
        .await;
        tx.commit().await.unwrap();
        drop(tx);

        let mut tx = orm.begin(buyer).await.unwrap();
        let purchase = order(
            &mut tx,
            &[company],
            RawVals::new()
                .set_cell("partner_id", Cell::Id(catalog.vendor))
                .set_commands(
                    "order_line",
                    [Command::Create(
                        line_vals(catalog.bolt).set_cell("product_qty", Cell::Decimal(dec("100"))),
                    )],
                ),
        )
        .await;
        act(&mut tx, &purchase, "button_confirm").await.unwrap();
        assert_eq!(state(&mut tx, &purchase).await, "purchase");
        let row = &tx
            .query(
                "SELECT p.state, l.quantity, l.location_dest_id \
                 FROM purchase_stock_receipt_link link JOIN stock_picking p ON p.id = link.picking_id \
                 JOIN stock_move_line l ON l.picking_id = p.id WHERE link.order_id = $1",
                &[&purchase.ids()[0]],
            )
            .await
            .unwrap()[0];
        assert_eq!(row.get::<_, String>(0), "assigned");
        assert_eq!(row.get::<_, Decimal>(1), dec("100"));
        assert_eq!(row.get::<_, i64>(2), stock);
        tx.rollback().await.unwrap();
        drop(tx);
        db.cleanup().await.unwrap();
    });
}
