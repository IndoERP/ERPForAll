// SPDX-License-Identifier: MIT OR Apache-2.0
//! Changes of a product that already has stock or transfers.
use super::*;

async fn write_template(
    f: &Fixture,
    tx: &mut Transaction,
    product: i64,
    field: &'static str,
    value: Cell,
) -> Result<()> {
    let template: i64 = tx
        .query(
            "SELECT product_tmpl_id::int8 FROM product_product WHERE id = $1",
            &[&product],
        )
        .await?[0]
        .get(0);
    f.write_as(
        tx,
        "product.template",
        &[template],
        RawVals::new().set_cell(field, value),
        false,
    )
    .await
}

#[tokio::test]
async fn inventory_tracking_changes_only_without_open_lines_and_stock() {
    let f = fixture().await;
    let mut tx = f.h.begin().await.unwrap();
    let storable = |on| ("is_storable", Cell::Bool(on));

    // a delivery that opened while the product was not tracked reserved nothing
    let (delivery, _) = f.ready_delivery(&mut tx, f.consumable, "5").await;
    assert_eq!(f.quant_rows(&mut tx, f.consumable).await, 0);
    let (field, value) = storable(true);
    let error = write_template(&f, &mut tx, f.consumable, field, value.clone())
        .await
        .unwrap_err();
    user_error(&error, "C is on open transfers that did not reserve stock");
    f.call(&mut tx, delivery, "do_unreserve").await.unwrap();
    write_template(&f, &mut tx, f.consumable, field, value)
        .await
        .unwrap();
    f.stock(&mut tx, f.consumable, "20").await;
    f.call(&mut tx, delivery, "action_assign").await.unwrap();
    assert_eq!(
        f.quant(&mut tx, f.consumable).await,
        Some((dec("20"), dec("5")))
    );
    f.validate(&mut tx, delivery).await.unwrap();
    assert_eq!(
        f.quant(&mut tx, f.consumable).await,
        Some((dec("15"), Decimal::ZERO))
    );

    // the other way: neither the option nor the product type may leave the reservation behind
    f.stock(&mut tx, f.p, "10").await;
    f.ready_delivery(&mut tx, f.p, "4").await;
    for (field, value) in [storable(false), ("type", text("service"))] {
        let error = write_template(&f, &mut tx, f.p, field, value)
            .await
            .unwrap_err();
        user_error(&error, "P has stock on hand or reserved");
        assert_eq!(f.quant(&mut tx, f.p).await, Some((dec("10"), dec("4"))));
    }
    // a product without stock may change both ways
    let unused = product(&mut tx, f.company, "Unused", true).await;
    for on in [false, true] {
        let (field, value) = storable(on);
        write_template(&f, &mut tx, unused, field, value)
            .await
            .unwrap();
    }
    tx.rollback().await.unwrap();
}
