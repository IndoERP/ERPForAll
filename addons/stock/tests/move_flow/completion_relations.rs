// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

async fn on_hand(tx: &mut Transaction, product: i64, location: i64, owner: Option<i64>) -> Decimal {
    tx.query(
        "SELECT COALESCE(sum(quantity),0) FROM stock_quant
         WHERE product_id=$1 AND location_id=$2 AND owner_id IS NOT DISTINCT FROM $3",
        &[&product, &location, &owner],
    )
    .await
    .unwrap()[0]
        .get(0)
}

#[tokio::test]
async fn consigned_receipt_uses_its_owner_only_for_unassigned_details() {
    let f = fixture().await;
    let mut tx = f.h.begin().await.unwrap();
    let vendor = create(
        &mut tx,
        "res.partner",
        RawVals::new().set_cell("name", text("Consignor")),
    )
    .await;
    let other = create(
        &mut tx,
        "res.partner",
        RawVals::new().set_cell("name", text("Additional owner")),
    )
    .await;
    let receipt = f.picking(&mut tx, f.receipt_type, f.vendor, f.l).await;
    let env = f.env(&tx);
    let transfer = env
        .records("stock.picking")
        .unwrap()
        .browse([receipt])
        .unwrap();
    transfer
        .write(
            &mut tx,
            RawVals::new().set_cell("owner_id", Cell::Id(vendor)),
        )
        .await
        .unwrap();
    let movement = f
        .move_in(&mut tx, Some(receipt), f.p, f.vendor, f.l, "5")
        .await;
    let rows = f
        .add_lines(
            &mut tx,
            vec![
                line(movement, "2"),
                line(movement, "3").set_cell("owner_id", Cell::Id(other)),
            ],
        )
        .await
        .unwrap();
    let lines = env.records("stock.move.line").unwrap();
    let first = lines.browse([rows[0]]).unwrap();
    let second = lines.browse([rows[1]]).unwrap();
    assert_eq!(first.cell(&mut tx, "owner_id").await.unwrap(), Cell::Null);
    f.call(&mut tx, receipt, "button_validate").await.unwrap();
    assert_eq!(
        first.cell(&mut tx, "owner_id").await.unwrap(),
        Cell::Id(vendor)
    );
    assert_eq!(
        second.cell(&mut tx, "owner_id").await.unwrap(),
        Cell::Id(other)
    );
    assert_eq!(on_hand(&mut tx, f.p, f.l, Some(vendor)).await, dec("2"));
    assert_eq!(on_hand(&mut tx, f.p, f.l, Some(other)).await, dec("3"));
    assert_eq!(on_hand(&mut tx, f.p, f.l, None).await, Decimal::ZERO);
}

#[tokio::test]
async fn automatic_putaway_uses_the_final_rule_and_keeps_the_manual_destination() {
    let f = fixture().await;
    let mut tx = f.h.begin().await.unwrap();
    enable_locations(&mut tx).await;
    let mut bins = Vec::new();
    for label in ["Original shelf", "Replacement shelf"] {
        bins.push(
            create(
                &mut tx,
                "stock.location",
                RawVals::new()
                    .set_cell("name", text(label))
                    .set_cell("usage", text("internal"))
                    .set_cell("location_id", Cell::Id(f.l)),
            )
            .await,
        );
    }
    let rule = create(
        &mut tx,
        "stock.putaway.rule",
        RawVals::new()
            .set_cell("company_id", Cell::Id(f.company))
            .set_cell("product_id", Cell::Id(f.p))
            .set_cell("location_in_id", Cell::Id(f.l))
            .set_cell("location_out_id", Cell::Id(bins[0])),
    )
    .await;
    let receipt = f.picking(&mut tx, f.receipt_type, f.vendor, f.l).await;
    let auto_move = f
        .move_in(&mut tx, Some(receipt), f.p, f.vendor, f.l, "2")
        .await;
    let manual_move = f
        .move_in(&mut tx, Some(receipt), f.p, f.vendor, f.l, "3")
        .await;
    let rows = f
        .add_lines(
            &mut tx,
            vec![
                line(auto_move, "2"),
                line(manual_move, "3").set_cell("location_dest_id", Cell::Id(bins[0])),
            ],
        )
        .await
        .unwrap();
    let env = f.env(&tx);
    let lines = env.records("stock.move.line").unwrap();
    let auto = lines.browse([rows[0]]).unwrap();
    let manual = lines.browse([rows[1]]).unwrap();
    assert_eq!(
        auto.cell(&mut tx, "auto_putaway").await.unwrap(),
        Cell::Bool(true)
    );
    assert_eq!(
        auto.cell(&mut tx, "location_dest_id").await.unwrap(),
        Cell::Id(bins[0])
    );
    assert_eq!(
        manual.cell(&mut tx, "auto_putaway").await.unwrap(),
        Cell::Bool(false)
    );
    env.records("stock.putaway.rule")
        .unwrap()
        .browse([rule])
        .unwrap()
        .write(
            &mut tx,
            RawVals::new().set_cell("location_out_id", Cell::Id(bins[1])),
        )
        .await
        .unwrap();
    f.call(&mut tx, receipt, "button_validate").await.unwrap();
    assert_eq!(
        auto.cell(&mut tx, "location_dest_id").await.unwrap(),
        Cell::Id(bins[1])
    );
    assert_eq!(
        auto.cell(&mut tx, "auto_putaway").await.unwrap(),
        Cell::Bool(true)
    );
    assert_eq!(
        manual.cell(&mut tx, "location_dest_id").await.unwrap(),
        Cell::Id(bins[0])
    );
    assert_eq!(on_hand(&mut tx, f.p, bins[0], None).await, dec("3"));
    assert_eq!(on_hand(&mut tx, f.p, bins[1], None).await, dec("2"));
}
