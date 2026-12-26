// SPDX-License-Identifier: MIT OR Apache-2.0
//! Physical counts: what a counted row posts, and which counts are refused.
use super::*;

/// The groups the count date settings and the apply right name; the schema-only fixture loads no
/// XML records.
pub(super) async fn count_groups(tx: &mut Transaction) {
    for (module, xml_name, label) in [
        ("base", "group_user", "Internal User"),
        ("base", "group_system", "Administration / Settings"),
        ("stock", "group_stock_manager", "Inventory / Administrator"),
    ] {
        let group: i64 = tx
            .query(
                "INSERT INTO res_groups (name) VALUES (jsonb_build_object('en_US', $1::text)) \
                 RETURNING id::int8",
                &[&label],
            )
            .await
            .unwrap()[0]
            .get(0);
        tx.execute(
            "INSERT INTO ir_model_data (module, name, model, res_id) \
             VALUES ($1, $2, 'res.groups', $3)",
            &[&module, &xml_name, &group],
        )
        .await
        .unwrap();
    }
}

/// The stored balance of `product` at L.
async fn quant_of(f: &Fixture, tx: &mut Transaction, product: i64) -> i64 {
    tx.query(
        "SELECT id FROM stock_quant WHERE product_id = $1 AND location_id = $2",
        &[&product, &f.l],
    )
    .await
    .unwrap()[0]
        .get(0)
}

async fn count(f: &Fixture, tx: &mut Transaction, quant: i64, counted: &str) {
    f.write_as(
        tx,
        "stock.quant",
        &[quant],
        RawVals::new().set_cell("inventory_quantity", Cell::Decimal(dec(counted))),
        false,
    )
    .await
    .unwrap();
}

async fn on_quants(
    f: &Fixture,
    tx: &mut Transaction,
    quants: &[i64],
    method: &'static str,
) -> Result<()> {
    let records = f
        .env(tx)
        .records("stock.quant")?
        .browse(quants.iter().copied())?;
    tx.savepoint(async move |tx| records.call::<(), ()>(tx, method, ()).await)
        .await
}

/// The quantities of the done inventory adjustments of `product`, oldest first.
async fn adjustments(tx: &mut Transaction, product: i64) -> Vec<Decimal> {
    tx.query(
        "SELECT quantity FROM stock_move WHERE product_id = $1 AND is_inventory \
           AND state = 'done' ORDER BY id",
        &[&product],
    )
    .await
    .unwrap()
    .iter()
    .map(|row| row.get(0))
    .collect()
}

#[tokio::test]
async fn an_empty_bin_counts_as_zero_and_a_row_without_a_count_is_named() {
    let f = fixture().await;
    let mut tx = f.h.begin().await.unwrap();
    count_groups(&mut tx).await;
    let other = product(&mut tx, f.company, "Uncounted", true).await;
    let ticked = product(&mut tx, f.company, "Ticked", true).await;
    for item in [f.p, other, ticked] {
        f.stock(&mut tx, item, "5").await;
    }
    tx.commit().await.unwrap();

    let mut tx = f.h.begin().await.unwrap();
    // only the quantity is written, as an API client does
    let empty = quant_of(&f, &mut tx, f.p).await;
    count(&f, &mut tx, empty, "0").await;
    // only Counted is ticked beside the zero the form shows
    let shown = quant_of(&f, &mut tx, ticked).await;
    f.write_as(
        &mut tx,
        "stock.quant",
        &[shown],
        RawVals::new().set_cell("inventory_quantity_set", Cell::Bool(true)),
        false,
    )
    .await
    .unwrap();
    let uncounted = quant_of(&f, &mut tx, other).await;
    let error = on_quants(
        &f,
        &mut tx,
        &[empty, shown, uncounted],
        "action_apply_inventory",
    )
    .await
    .unwrap_err();
    user_error(&error, "Uncounted in L is not marked as counted");
    assert_eq!(f.quant(&mut tx, f.p).await, Some((dec("5"), Decimal::ZERO)));
    on_quants(&f, &mut tx, &[empty, shown], "action_apply_inventory")
        .await
        .unwrap();
    for (item, left, posted) in [
        (f.p, None, vec![dec("5")]),
        (ticked, None, vec![dec("5")]),
        (other, Some((dec("5"), Decimal::ZERO)), vec![]),
    ] {
        assert_eq!(f.quant(&mut tx, item).await, left);
        assert_eq!(adjustments(&mut tx, item).await, posted);
    }
    // an emptied quantity takes the count back
    count(&f, &mut tx, uncounted, "4").await;
    f.write_as(
        &mut tx,
        "stock.quant",
        &[uncounted],
        RawVals::new().set_cell("inventory_quantity", Cell::Null),
        false,
    )
    .await
    .unwrap();
    let error = on_quants(&f, &mut tx, &[uncounted], "action_apply_inventory")
        .await
        .unwrap_err();
    user_error(&error, "is not marked as counted");
    tx.rollback().await.unwrap();
}
