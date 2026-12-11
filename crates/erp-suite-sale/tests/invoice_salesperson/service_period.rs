// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

#[test]
fn service_period_follows_each_order_line_to_its_invoice_or_bill() {
    run(async {
        let f = setup().await;
        let mut setup = erp_testkit::begin_audited_fixture(&f.installed, SUPERUSER_ID)
            .await
            .unwrap();
        let internal = xmlid(&mut setup, "base", "group_user").await;
        let sales = xmlid(&mut setup, "sales_team", "group_sale_manager").await;
        let purchase = xmlid(&mut setup, "purchase", "group_purchase_manager").await;
        let viewer = user(
            &mut setup,
            f.company,
            "commercial-manager",
            &[internal, sales, purchase],
        )
        .await;
        setup.commit().await.unwrap();
        drop(setup);
        let orm = policy_orm(&f.db, &f.installed).await;
        for enabled in [false, true] {
            let mut settings = f.installed.begin(SUPERUSER_ID).await.unwrap();
            env_of(&settings, f.company)
                .records("res.company")
                .unwrap()
                .browse([f.company])
                .unwrap()
                .write(
                    &mut settings,
                    RawVals::new().set_cell("deferral_from_lines", Cell::Bool(enabled)),
                )
                .await
                .unwrap();
            settings.commit().await.unwrap();
            drop(settings);
            let mut tx = orm
                .begin_with(
                    UserId::new(viewer).unwrap(),
                    Context::new().with_company_id(f.company),
                )
                .await
                .unwrap();
            let env = tx.env();
            for model in ["sale.order.line", "purchase.order.line"] {
                let requested = ["list", "form"]
                    .map(|kind| Value::list([Value::False, Value::str(kind)]))
                    .to_vec();
                let Value::Json(compiled) = env
                    .records(model)
                    .unwrap()
                    .call(
                        &mut tx,
                        "get_views",
                        (requested, 1_u64, None::<erp_fields::ValueMap>),
                    )
                    .await
                    .unwrap()
                else {
                    panic!("expected compiled order line views");
                };
                let views = compiled["views"].as_array().unwrap();
                assert_eq!(views.len(), 2);
                for view in views {
                    for field in ["service_start_date", "service_end_date"] {
                        let present = view["nodes"].as_array().unwrap().iter().any(|node| {
                            node["kind"] == "field"
                                && node["field"]["model"] == model
                                && node["field"]["name"] == field
                        });
                        assert_eq!(present, enabled, "{model}.{field} on {}", view["type"]);
                    }
                }
            }
            tx.rollback().await.unwrap();
        }

        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let env = env_of(&tx, f.company);
        let start = Cell::Date(erp_fields::Date::parse_odoo("2027-01-01").unwrap());
        let end = Cell::Date(erp_fields::Date::parse_odoo("2027-12-31").unwrap());
        for (model, partner, product, quantity, confirm, generate) in [
            (
                "sale.order",
                f.customer,
                f.desk,
                "product_uom_qty",
                "action_confirm",
                "action_create_draft_invoice",
            ),
            (
                "purchase.order",
                f.vendor,
                f.service,
                "product_qty",
                "button_confirm",
                "action_create_vendor_bill",
            ),
        ] {
            let line = RawVals::new()
                .set_cell("product_id", Cell::Id(product))
                .set_cell(quantity, Cell::Decimal(Decimal::ONE))
                .set_cell("price_unit", Cell::Decimal(Decimal::from(100)));
            let order = create(
                &mut tx,
                f.company,
                model,
                RawVals::new()
                    .set_cell("partner_id", Cell::Id(partner))
                    .set_cell("company_id", Cell::Id(f.company))
                    .set_commands(
                        "order_line",
                        [
                            Command::create(
                                line.clone()
                                    .set_cell("name", text("Annual service"))
                                    .set_cell("service_start_date", start.clone())
                                    .set_cell("service_end_date", end.clone()),
                            ),
                            Command::create(line.set_cell("name", text("One-off service"))),
                        ],
                    ),
            )
            .await;
            let order = env.records(model).unwrap().browse([order]).unwrap();
            order.call::<(), ()>(&mut tx, confirm, ()).await.unwrap();
            let action: Value = order.call(&mut tx, generate, ()).await.unwrap();
            let lines = opened(&env, action, "account.move")
                .related(&mut tx, "invoice_line_ids")
                .await
                .unwrap();
            assert_eq!(lines.len(), 2);
            for id in lines.ids() {
                let line = lines.browse([id]).unwrap();
                let expected = match line.cell(&mut tx, "name").await.unwrap() {
                    Cell::Str(name) if name.as_ref() == "Annual service" => {
                        (start.clone(), end.clone())
                    }
                    Cell::Str(name) if name.as_ref() == "One-off service" => {
                        (Cell::Null, Cell::Null)
                    }
                    name => panic!("unexpected {model} line {name:?}"),
                };
                assert_eq!(
                    (
                        line.cell(&mut tx, "service_start_date").await.unwrap(),
                        line.cell(&mut tx, "service_end_date").await.unwrap()
                    ),
                    expected
                );
            }
        }
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}
