// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use erp_sdk::ValueMap;

fn object<const N: usize>(values: [(&str, Value); N]) -> Value {
    Value::Map(std::sync::Arc::new(
        values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

pub(super) async fn sequence_cursors(tx: &mut Transaction) -> Vec<(String, Option<i64>)> {
    tx.query("SELECT sequencename::text,last_value FROM pg_sequences WHERE schemaname=current_schema() AND sequencename ~ '^ir_sequence_[0-9]' UNION ALL SELECT concat('gapless:',id),number_next::bigint FROM ir_sequence WHERE implementation='no_gap' ORDER BY 1",&[])
        .await.unwrap().iter().map(|r|(r.get(0),r.get(1))).collect()
}

#[test]
fn billed_stock_order_adopts_original_items_atomically_and_replays_after_posting() {
    billed_stock_order(false);
}

#[test]
fn original_reservation_compares_different_units_in_their_exact_dimension() {
    billed_stock_order(true);
}

fn billed_stock_order(alternate_units: bool) {
    run(async move {
        let f = setup().await;
        let system = build_system(f.db.pool().clone(), true);
        let modules =
            ["sale_stock", "trade_history_migration"].map(|name| ModuleName::new(name).unwrap());
        let installation = system
            .button_immediate_install(&system.system_env(Context::new()), &modules)
            .await
            .unwrap();
        assert!(installation.post_commit.is_clean());
        let orm = installation.orm;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let env = env_of(&tx, f.company);
        let currency = env
            .records("res.company")
            .unwrap()
            .browse([f.company])
            .unwrap()
            .cell(&mut tx, "currency_id")
            .await
            .unwrap();
        let Cell::Id(currency) = currency else {
            panic!("missing currency")
        };
        let date = "2020-04-06 12:20:30";
        let stamp = erp_fields::DateTime::parse_odoo(date).unwrap();
        let unit = xmlid(&mut tx, "uom", "product_uom_unit").await;
        let commercial_lines = |sale| {
            [f.desk, f.service].map(|product| {
                Command::create(
                    RawVals::new()
                        .set_cell("product_id", Cell::Id(product))
                        .set_cell("product_uom_id", Cell::Id(unit))
                        .set_cell("name", text("Original item"))
                        .set_cell(
                            if sale { "product_uom_qty" } else { "quantity" },
                            Cell::Decimal(Decimal::TWO),
                        )
                        .set_cell("price_unit", Cell::Decimal(Decimal::TEN)),
                )
            })
        };
        let warehouse: i64 = tx
            .query(
                "SELECT id FROM stock_warehouse WHERE company_id=$1 ORDER BY id LIMIT 1",
                &[&f.company],
            )
            .await
            .unwrap()[0]
            .get(0);
        let order_id = create(
            &mut tx,
            f.company,
            "sale.order",
            RawVals::new()
                .set_cell("partner_id", Cell::Id(f.customer))
                .set_cell("name", text("Original Sale"))
                .set_cell("warehouse_id", Cell::Id(warehouse))
                .set_cell("date_order", Cell::DateTime(stamp))
                .set_commands("order_line", commercial_lines(true)),
        )
        .await;
        let order = env
            .records("sale.order")
            .unwrap()
            .browse([order_id])
            .unwrap();
        let invoice_id = create(
            &mut tx,
            f.company,
            "account.move",
            RawVals::new()
                .set_cell("move_type", text("out_invoice"))
                .set_cell("ref", text("Original Invoice"))
                .set_cell("partner_id", Cell::Id(f.customer))
                .set_cell(
                    "invoice_date",
                    Cell::Date(erp_fields::Date::parse_odoo("2020-04-07").unwrap()),
                )
                .set_commands("invoice_line_ids", commercial_lines(false)),
        )
        .await;
        let invoice = env
            .records("account.move")
            .unwrap()
            .browse([invoice_id])
            .unwrap();
        let lines = order.related(&mut tx, "order_line").await.unwrap();
        let items = invoice.related(&mut tx, "invoice_line_ids").await.unwrap();
        let mut line_ids = lines.ids();
        line_ids.sort_unstable();
        let mut item_ids = items.ids();
        item_ids.sort_unstable();
        for (model, alias, id) in [
            ("sale.order", "order", order_id),
            ("account.move", "invoice", invoice_id),
            ("sale.order.line", "s1", line_ids[0]),
            ("sale.order.line", "s2", line_ids[1]),
            ("account.move.line", "i1", item_ids[0]),
            ("account.move.line", "i2", item_ids[1]),
        ] {
            tx.execute("INSERT INTO ir_model_data(module,name,model,res_id,noupdate) VALUES('__import__',$1,$2,$3,true)", &[&alias,&model,&id]).await.unwrap();
        }
        let pair = |item, qty| {
            object([
                ("invoice_item", Value::str(item)),
                ("quantity", Value::str(qty)),
            ])
        };
        let original = ValueMap::from([
            ("model".into(), Value::str("sale.order")),
            ("state".into(), Value::str("done")),
            ("external_id".into(), Value::str("__import__.order")),
            ("order_id".into(), Value::Int(order_id)),
            ("company_id".into(), Value::Int(f.company)),
            ("partner_id".into(), Value::Int(f.customer)),
            ("currency_id".into(), Value::Int(currency)),
            ("number".into(), Value::str("Original Sale")),
            ("order_date".into(), Value::str(date)),
            ("line_count".into(), Value::Int(2)),
            ("amount_total".into(), Value::str("40")),
            ("digest".into(), Value::str("f".repeat(64))),
            ("source_has_stock_moves".into(), Value::Bool(true)),
            (
                "invoice_external_id".into(),
                Value::str("__import__.invoice"),
            ),
            ("invoice_reference".into(), Value::str("Original Invoice")),
            ("invoice_date".into(), Value::str("2020-04-07")),
            ("original_invoice_state".into(), Value::str("posted")),
            ("delivered_method".into(), Value::str("stock_move")),
            ("delivered_quantity".into(), Value::str("0")),
            (
                "pairs".into(),
                object([
                    ("__import__.s1", pair("__import__.i1", "2")),
                    ("__import__.s2", pair("__import__.i2", "2")),
                ]),
            ),
        ]);
        let import = env.records("trade.history.receipt").unwrap();
        let mut invalid = original.clone();
        invalid.insert(
            "pairs".into(),
            object([
                ("__import__.s1", pair("__import__.i2", "2")),
                ("__import__.s2", pair("__import__.i1", "2")),
            ]),
        );
        let call = |v: ValueMap| (Value::Map(std::sync::Arc::new(v)),);
        assert!(
            import
                .call::<_, i64>(&mut tx, "restore_invoiced_sale", call(invalid))
                .await
                .is_err()
        );
        assert_eq!(order.cell(&mut tx, "state").await.unwrap(), text("draft"));
        assert_eq!(
            items.cells(&mut tx, "sale_line_id").await.unwrap(),
            [Cell::Null, Cell::Null]
        );
        let mut foreign = original.clone();
        foreign.insert("company_id".into(), Value::Int(f.company + 900));
        let denied = import
            .call::<_, i64>(&mut tx, "restore_invoiced_sale", call(foreign))
            .await
            .unwrap_err();
        assert_eq!(denied.kind(), ErrorKind::Access);
        let before = sequence_cursors(&mut tx).await;
        let bad_item = items.browse([item_ids[1]]).unwrap();
        bad_item
            .write(
                &mut tx,
                RawVals::new().set_cell("product_id", Cell::Id(f.desk)),
            )
            .await
            .unwrap();
        assert!(
            import
                .call::<_, i64>(&mut tx, "restore_invoiced_sale", call(original.clone()))
                .await
                .is_err()
        );
        assert_eq!(
            items.cells(&mut tx, "sale_line_id").await.unwrap(),
            [Cell::Null, Cell::Null]
        );
        assert_eq!(order.cell(&mut tx, "state").await.unwrap(), text("draft"));
        bad_item
            .write(
                &mut tx,
                RawVals::new().set_cell("product_id", Cell::Id(f.service)),
            )
            .await
            .unwrap();
        let receipt = import
            .call::<_, i64>(&mut tx, "restore_invoiced_sale", call(original.clone()))
            .await
            .unwrap();
        assert_eq!(order.cell(&mut tx, "state").await.unwrap(), text("sale"));
        assert_eq!(
            order.cell(&mut tx, "locked").await.unwrap(),
            Cell::Bool(true)
        );
        assert_eq!(invoice.cell(&mut tx, "state").await.unwrap(), text("draft"));
        assert_eq!(
            lines.cells(&mut tx, "qty_delivered_method").await.unwrap(),
            [text("stock_move"), text("stock_move")]
        );
        assert!(
            lines
                .cells(&mut tx, "qty_invoiced")
                .await
                .unwrap()
                .iter()
                .all(|v| *v == Cell::Decimal(Decimal::TWO))
        );
        assert!(
            order
                .call::<(), Value>(&mut tx, "action_create_draft_invoice", ())
                .await
                .is_err()
        );
        assert_eq!(before, sequence_cursors(&mut tx).await);
        invoice
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        assert_eq!(
            import
                .call::<_, i64>(&mut tx, "restore_invoiced_sale", call(original.clone()))
                .await
                .unwrap(),
            receipt
        );
        let mut changed = original.clone();
        changed.insert("digest".into(), Value::str("b".repeat(64)));
        assert!(
            import
                .call::<_, i64>(&mut tx, "restore_invoiced_sale", call(changed))
                .await
                .is_err()
        );
        let row=&tx.query("SELECT (SELECT COUNT(*) FROM account_move),(SELECT COUNT(*) FROM stock_picking),(SELECT COUNT(*) FROM sale_invoice_item),(SELECT COUNT(*) FROM trade_history_receipt)",&[]).await.unwrap()[0];
        assert_eq!(
            (
                row.get::<_, i64>(0),
                row.get::<_, i64>(1),
                row.get::<_, i64>(2),
                row.get::<_, i64>(3)
            ),
            (1, 0, 2, 1)
        );
        let shipping = check_open_delivery(
            &mut tx,
            &env,
            &order,
            &original,
            receipt,
            date,
            alternate_units,
        )
        .await;
        tx.commit().await.unwrap();
        let mut locked = orm.begin(SUPERUSER_ID).await.unwrap();
        env_of(&locked, f.company)
            .records("sale.order")
            .unwrap()
            .browse([order_id])
            .unwrap()
            .lock_for_update(&mut locked, false)
            .await
            .unwrap();
        let mut competitor = orm.begin(SUPERUSER_ID).await.unwrap();
        let method = env_of(&competitor, f.company)
            .records("trade.history.receipt")
            .unwrap();
        let err = method
            .call::<_, i64>(
                &mut competitor,
                "restore_invoiced_sale",
                call(original.clone()),
            )
            .await
            .expect_err("competing writer must retry");
        assert_eq!(err.kind(), ErrorKind::Lock);
        assert_eq!(
            method
                .call::<_, i64>(
                    &mut competitor,
                    "restore_open_delivery",
                    call(shipping.clone())
                )
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::Lock
        );
        locked.rollback().await.unwrap();
        assert_eq!(
            method
                .call::<_, i64>(
                    &mut competitor,
                    "restore_invoiced_sale",
                    call(original.clone())
                )
                .await
                .unwrap(),
            receipt
        );
        assert_eq!(
            method
                .call::<_, i64>(
                    &mut competitor,
                    "restore_open_delivery",
                    call(shipping.clone())
                )
                .await
                .unwrap(),
            receipt
        );
        competitor.commit().await.unwrap();
        let secured = policy_orm(&f.db, &orm).await;
        let mut clerk = secured.begin(UserId::new(f.clerk).unwrap()).await.unwrap();
        let error = env_of(&clerk, f.company)
            .records("trade.history.receipt")
            .unwrap()
            .call::<_, i64>(&mut clerk, "restore_invoiced_sale", call(original))
            .await
            .expect_err("account clerk admitted archival orders");
        assert_eq!(error.kind(), ErrorKind::Access);
        let forbidden = env_of(&clerk, f.company)
            .records("trade.history.receipt")
            .unwrap()
            .call::<_, i64>(&mut clerk, "restore_open_delivery", call(shipping))
            .await
            .unwrap_err();
        assert_eq!(forbidden.kind(), ErrorKind::Access);
    });
}

async fn check_open_delivery(
    tx: &mut Transaction,
    env: &Env,
    order: &Records,
    original: &erp_sdk::ValueMap,
    receipt: i64,
    date: &str,
    alternate_units: bool,
) -> erp_sdk::ValueMap {
    let company = env.company_id().unwrap().unwrap();
    let routes=tx.query("SELECT out_type_id, lot_stock_id FROM stock_warehouse WHERE company_id=$1 ORDER BY id LIMIT 1",&[&company]).await.unwrap();
    let source: i64 = routes[0].get(1);
    let dest = xmlid(tx, "stock", "stock_location_customers").await;
    let stamp = Cell::DateTime(erp_fields::DateTime::parse_odoo(date).unwrap());
    let mut ids = order.related(tx, "order_line").await.unwrap().ids();
    ids.sort_unstable();
    let lines = env.records("sale.order.line").unwrap().browse(ids).unwrap();
    let products = lines.cells(tx, "product_id").await.unwrap();
    let unit = xmlid(tx, "uom", "product_uom_unit").await;
    let (units, demands) = if alternate_units {
        let mut units = Vec::new();
        for (name, ratio) in [
            ("Nominal piece", Decimal::ONE),
            ("Half piece", Decimal::new(5, 1)),
        ] {
            let alt = create(
                tx,
                company,
                "uom.uom",
                RawVals::new()
                    .set_cell("name", text(name))
                    .set_cell("relative_uom_id", Cell::Id(unit))
                    .set_cell("relative_factor", Cell::Decimal(ratio)),
            )
            .await;
            units.push(alt);
        }
        // Catalog units marked as used retain their dimensional roots and exact factors.
        erp_addon_uom::references::register(env, tx, &units)
            .await
            .unwrap();
        (units, [Decimal::TWO, Decimal::from(4)])
    } else {
        (vec![unit; 2], [Decimal::TWO; 2])
    };
    let move_values = products
        .into_iter()
        .zip(units)
        .zip(demands)
        .map(|((product, unit), demand)| {
            Command::create(
                RawVals::new()
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell("product_id", product)
                    .set_cell("uom_id", Cell::Id(unit))
                    .set_cell("location_id", Cell::Id(source))
                    .set_cell("location_dest_id", Cell::Id(dest))
                    .set_cell("product_uom_qty", Cell::Decimal(demand))
                    .set_cell("date", stamp.clone()),
            )
        })
        .collect::<Vec<_>>();
    let partner = order.cell(tx, "partner_shipping_id").await.unwrap();
    let picking_id = create(
        tx,
        company,
        "stock.picking",
        RawVals::new()
            .set_cell("company_id", Cell::Id(company))
            .set_cell("partner_id", partner)
            .set_cell("name", text("Original Transfer"))
            .set_cell("origin", text("Original Sale"))
            .set_cell("picking_type_id", Cell::Id(routes[0].get(0)))
            .set_cell("location_id", Cell::Id(source))
            .set_cell("location_dest_id", Cell::Id(dest))
            .set_cell("scheduled_date", stamp)
            .set_commands("move_ids", move_values),
    )
    .await;
    let picking = env
        .records("stock.picking")
        .unwrap()
        .browse([picking_id])
        .unwrap();
    picking
        .call::<(), ()>(tx, "action_assign", ())
        .await
        .unwrap();
    let mut moves = picking.related(tx, "move_ids").await.unwrap().ids();
    moves.sort_unstable();
    for (model, alias, id) in [
        ("stock.picking", "original_transfer", picking_id),
        ("stock.move", "open_move1", moves[0]),
        ("stock.move", "open_move2", moves[1]),
    ] {
        tx.execute("INSERT INTO ir_model_data(module,name,model,res_id,noupdate) VALUES('__import__',$1,$2,$3,true)",&[&alias,&model,&id]).await.unwrap();
    }
    let pair = |n, qty| {
        object([
            (
                "move_external_id",
                Value::str(format!("__import__.open_move{n}")),
            ),
            ("reserved_quantity", Value::str(qty)),
        ])
    };
    let mut ev = original.clone();
    ev.insert("receipt_id".into(), Value::Int(receipt));
    ev.insert("source_digest".into(), original["digest"].clone());
    ev.insert("delivery_digest".into(), Value::str("5".repeat(64)));
    ev.insert(
        "transfer_external_id".into(),
        Value::str("__import__.original_transfer"),
    );
    ev.insert("transfer_number".into(), Value::str("Original Transfer"));
    ev.insert("scheduled_date".into(), Value::str(date));
    ev.insert(
        "pairs".into(),
        object([
            ("__import__.s1", pair(1, "2")),
            (
                "__import__.s2",
                pair(2, if alternate_units { "4" } else { "2" }),
            ),
        ]),
    );
    let mut wrong = ev.clone();
    wrong.insert(
        "pairs".into(),
        object([
            ("__import__.s1", pair(1, "2")),
            ("__import__.s2", pair(2, "1.5")),
        ]),
    );
    let import = env.records("trade.history.receipt").unwrap();
    let submit = |ev| (Value::Map(std::sync::Arc::new(ev)),);
    let before = stock_outputs(tx).await;
    let cursors = sequence_cursors(tx).await;
    assert!(
        import
            .call::<_, i64>(tx, "restore_open_delivery", submit(wrong))
            .await
            .is_err()
    );
    assert_eq!(
        order.cell(tx, "delivery_count").await.unwrap(),
        Cell::Int(0)
    );
    // Simulate incoming historical documents with a numerically identical unit
    // from another dimension, then a same-root unit whose demand only rounds to match.
    let hour = xmlid(tx, "uom", "product_uom_hour").await;
    let near = create(
        tx,
        company,
        "uom.uom",
        RawVals::new()
            .set_cell("name", text("Nearly one piece"))
            .set_cell("relative_uom_id", Cell::Id(unit))
            .set_cell("relative_factor", Cell::Decimal(Decimal::new(100001, 5))),
    )
    .await;
    erp_addon_uom::references::register(env, tx, &[hour, near])
        .await
        .unwrap();
    for mismatched in [hour, near] {
        tx.execute(
            "UPDATE sale_order_line SET product_uom_id=$1 WHERE id=$2",
            &[&mismatched, &lines.ids()[0]],
        )
        .await
        .unwrap();
        let rejected = import
            .call::<_, i64>(tx, "restore_open_delivery", submit(ev.clone()))
            .await
            .unwrap_err();
        assert_eq!(rejected.kind(), ErrorKind::Validation);
        assert_eq!(
            order.cell(tx, "delivery_count").await.unwrap(),
            Cell::Int(0)
        );
    }
    tx.execute(
        "UPDATE sale_order_line SET product_uom_id=$1 WHERE id=$2",
        &[&unit, &lines.ids()[0]],
    )
    .await
    .unwrap();
    for _ in 0..2 {
        assert_eq!(
            import
                .call::<_, i64>(tx, "restore_open_delivery", submit(ev.clone()))
                .await
                .unwrap(),
            receipt
        );
    }
    let mut changed = ev.clone();
    changed.insert("delivery_digest".into(), Value::str("a".repeat(64)));
    assert!(
        import
            .call::<_, i64>(tx, "restore_open_delivery", submit(changed))
            .await
            .is_err()
    );
    assert_eq!(
        order.cell(tx, "direct_delivery_id").await.unwrap(),
        Cell::Id(picking_id)
    );
    assert_eq!(
        order.cell(tx, "delivery_count").await.unwrap(),
        Cell::Int(1)
    );
    assert_eq!(
        picking.cell(tx, "sale_order_id").await.unwrap(),
        Cell::Id(order.ensure_one().unwrap().int().unwrap())
    );
    assert_eq!(
        lines.cells(tx, "qty_delivered").await.unwrap(),
        [Cell::Decimal(Decimal::ZERO), Cell::Decimal(Decimal::ZERO)]
    );
    assert_eq!(stock_outputs(tx).await, before);
    assert_eq!(sequence_cursors(tx).await, cursors);
    ev
}

pub(super) async fn stock_outputs(tx: &mut Transaction) -> [i64; 5] {
    let rows=tx.query("SELECT (SELECT count(*) FROM stock_picking),(SELECT count(*) FROM stock_move),(SELECT count(*) FROM stock_move_line),(SELECT count(*) FROM stock_quant),(SELECT count(*) FROM account_move)",&[]).await.unwrap();
    std::array::from_fn(|i| rows[0].get(i))
}
