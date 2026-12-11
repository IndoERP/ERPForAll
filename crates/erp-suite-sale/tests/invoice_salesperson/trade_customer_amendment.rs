// SPDX-License-Identifier: MIT OR Apache-2.0

async fn check_customer_amendment(
    tx: &mut Transaction,
    import: &Records,
    order: &Records,
    original: &erp_sdk::ValueMap,
    receipt: i64,
    replacement: i64,
) {
    let mut data = original.clone();
    data.extend(erp_sdk::ValueMap::from([
        ("receipt_id".into(), Value::Int(receipt)),
        ("source_digest".into(), original["digest"].clone()),
        (
            "previous_customer_id".into(),
            original["partner_id"].clone(),
        ),
        ("amended_customer_id".into(), Value::Int(replacement)),
        (
            "customer_amendment_digest".into(),
            Value::str("b".repeat(64)),
        ),
        (
            "customer_amended_at".into(),
            Value::str("2020-04-08 12:00:00"),
        ),
        ("previous_sale_date".into(), original["order_date"].clone()),
        (
            "amended_sale_date".into(),
            Value::str("2020-04-07 10:00:00"),
        ),
    ]));
    let packet = |map: &erp_sdk::ValueMap| (Value::Map(std::sync::Arc::new(map.clone())),);
    for (key, value) in [
        ("previous_customer_id", Value::Int(replacement)),
        ("previous_sale_date", Value::str("2018-02-03 00:00:00")),
        ("customer_amendment_digest", Value::str("invalid")),
        ("source_digest", Value::str("e".repeat(64))),
    ] {
        let mut wrong = data.clone();
        wrong.insert(key.into(), value);
        assert!(
            import
                .call::<_, i64>(tx, "restore_sale_customer_change", packet(&wrong))
                .await
                .is_err()
        );
        assert_ne!(
            order.cell(tx, "partner_id").await.unwrap(),
            Cell::Id(replacement)
        );
    }
    order
        .write_base(
            tx,
            RawVals::new().set_cell(
                "date_order",
                Cell::DateTime(erp_fields::DateTime::parse_odoo("2020-04-07 09:59:59").unwrap()),
            ),
        )
        .await
        .unwrap();
    assert!(
        import
            .call::<_, i64>(tx, "restore_sale_customer_change", packet(&data))
            .await
            .is_err()
    );
    assert_ne!(
        order.cell(tx, "partner_id").await.unwrap(),
        Cell::Id(replacement)
    );
    order
        .write_base(
            tx,
            RawVals::new().set_cell(
                "date_order",
                Cell::DateTime(erp_fields::DateTime::parse_odoo("2020-04-07 10:00:00").unwrap()),
            ),
        )
        .await
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            import
                .call::<_, i64>(tx, "restore_sale_customer_change", packet(&data))
                .await
                .unwrap(),
            receipt
        );
        for k in ["partner_id", "partner_invoice_id", "partner_shipping_id"] {
            assert_eq!(order.cell(tx, k).await.unwrap(), Cell::Id(replacement));
        }
    }
    assert_eq!(
        import
            .call::<_, i64>(tx, "restore_service_order", packet(original))
            .await
            .unwrap(),
        receipt
    );
    data.insert(
        "customer_amendment_digest".into(),
        Value::str("c".repeat(64)),
    );
    assert!(
        import
            .call::<_, i64>(tx, "restore_sale_customer_change", packet(&data))
            .await
            .is_err()
    );
}
