// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a replenishment rule proposes.
use super::*;
use erp_orm::Records;

/// Stock location, input location and vendor location of the company's first warehouse.
async fn places(tx: &mut Transaction, company: i64) -> (i64, i64, i64, i64) {
    let vendor = xmlid(tx, "stock", "stock_location_suppliers").await;
    let row = &tx
        .query(
            "SELECT id, lot_stock_id, wh_input_stock_loc_id FROM stock_warehouse
             WHERE company_id=$1 ORDER BY id LIMIT 1",
            &[&company],
        )
        .await
        .unwrap()[0];
    (row.get(0), row.get(1), row.get(2), vendor)
}

/// A goods product kept in `unit` with a rule for the warehouse's stock location.
async fn rule(tx: &mut Transaction, company: i64, unit: i64, min: &str, max: &str) -> Records {
    let (warehouse, stock, ..) = places(tx, company).await;
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let item = create(
        tx,
        company,
        "product.product",
        RawVals::new()
            .set_cell("name", text(&format!("Replenished {n}")))
            .set_cell("is_storable", Cell::Bool(true))
            .set_cell("uom_id", Cell::Id(unit)),
    )
    .await;
    let point = create(
        tx,
        company,
        "stock.warehouse.orderpoint",
        RawVals::new()
            .set_cell("company_id", Cell::Id(company))
            .set_cell("warehouse_id", Cell::Id(warehouse))
            .set_cell("location_id", Cell::Id(stock))
            .set_cell("product_id", Cell::Id(item))
            .set_cell("product_min_qty", Cell::Decimal(dec(min)))
            .set_cell("product_max_qty", Cell::Decimal(dec(max))),
    )
    .await;
    tx.env()
        .with_company(company)
        .unwrap()
        .records("stock.warehouse.orderpoint")
        .unwrap()
        .browse([point])
        .unwrap()
}

async fn quantity(tx: &mut Transaction, point: &Records, field: &str) -> Decimal {
    let Cell::Decimal(value) = point.cell(tx, field).await.unwrap() else {
        panic!("{field} is not a quantity")
    };
    value.normalize()
}

#[test]
fn a_rule_rounds_up_to_whole_units_of_its_multiple() {
    run(async {
        let (_db, orm) = installed().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let main = xmlid(&mut tx, "base", "main_company").await;
        let piece = xmlid(&mut tx, "uom", "product_uom_unit").await;
        let kilo = xmlid(&mut tx, "uom", "product_uom_kgm").await;
        let pack = async |tx: &mut Transaction, name: &str, count: i64, of: i64| -> i64 {
            create(
                tx,
                main,
                "uom.uom",
                RawVals::new()
                    .set_cell("name", text(name))
                    .set_cell("relative_factor", Cell::Decimal(count.into()))
                    .set_cell("relative_uom_id", Cell::Id(of)),
            )
            .await
        };
        let boxed = pack(&mut tx, "Box of 12", 12, piece).await;
        let pallet = pack(&mut tx, "Pallet of 10 boxes", 10, boxed).await;

        // The multiple is a number of the product's own units, whatever its parent unit is.
        for (unit, multiple, max, expected) in [
            (kilo, kilo, "40", "40"),
            (boxed, boxed, "5", "5"),
            (piece, pallet, "100", "120"),
            (piece, boxed, "30", "36"),
            (boxed, piece, "5.03", "5.08"),
        ] {
            let point = rule(&mut tx, main, unit, "1", max).await;
            point
                .write(
                    &mut tx,
                    RawVals::new().set_cell("replenishment_uom_id", Cell::Id(multiple)),
                )
                .await
                .unwrap();
            assert_eq!(
                quantity(&mut tx, &point, "qty_to_order").await,
                dec(expected),
                "{max} of unit {unit} in multiples of {multiple}"
            );
        }
        let pieces = rule(&mut tx, main, piece, "20", "100").await;
        let mixed = tx
            .savepoint(async |tx| {
                pieces
                    .write(
                        tx,
                        RawVals::new().set_cell("replenishment_uom_id", Cell::Id(kilo)),
                    )
                    .await?;
                tx.flush().await
            })
            .await
            .unwrap_err();
        assert_eq!(mixed.kind(), erp_sdk::ErrorKind::Validation, "{mixed}");
        assert!(mixed.message().contains("multiple"), "{mixed}");

        tx.rollback().await.unwrap();
    });
}
