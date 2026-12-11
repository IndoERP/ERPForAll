// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use erp_addon_reporting::runtime;
use erp_fields::{Date, Decimal};
use erp_orm::Env;
use serde_json::{Value as Json, json};

async fn forecast(
    env: &Env,
    tx: &mut Transaction,
    company: i64,
    month: Date,
    metric: &str,
    measure: &str,
) -> Decimal {
    let id = xmlid(tx, "crm", "forecast_report").await;
    let (y, m, _) = month.ymd();
    let following = if m == 12 {
        Date::from_ymd(y + 1, 1, 1)
    } else {
        Date::from_ymd(y, m + 1, 1)
    }
    .unwrap();
    let end = Date::from_days(following.days() - 1);
    let options = runtime::report_options(
        env,
        tx,
        id,
        &json!({
            "report":id, "companies":[company],
            "date":{"preset":"custom","from":month.to_string(),"to":end.to_string()}
        }),
    )
    .await
    .unwrap()["options"]
        .clone();
    let column = options["columns"]
        .as_array()
        .unwrap()
        .iter()
        .position(|c| c["label"] == measure)
        .unwrap();
    let report = runtime::report_lines(env, tx, &options).await.unwrap();
    let row = report["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|line| line["name"] == metric)
        .unwrap();
    let cell = row["cells"].as_array().unwrap().get(column).unwrap();
    match cell.get("value").expect("every report cell has a value") {
        Json::String(n) => n.parse().unwrap(),
        Json::Null => Decimal::ZERO,
        value => panic!("invalid numeric report value {value}"),
    }
}

#[test]
fn monthly_forecast_separates_close_dates_quota_and_frozen_fx() {
    run(async {
        let (_db, system, _) = cloned_sale_system().await;
        let installed = Box::pin(system.button_immediate_install(
            &system.system_env(Context::new()),
            &[ModuleName::new("crm").unwrap()],
        ))
        .await
        .unwrap();
        let mut tx = erp_testkit::begin_audited_fixture(&installed.orm, SUPERUSER_ID)
            .await
            .unwrap();
        let world = world(&mut tx).await;
        admin(&mut tx).await;
        let seller = user(&mut tx, "forecast-owner", "group_sale_salesman").await;
        let team = team(&mut tx, "Forecast team", seller).await;
        let env = tx.env().with_company(world.company).unwrap();
        let today = env.context_today().unwrap();
        let (y, m, _) = today.ymd();
        let month = Date::from_ymd(y, m, 1).unwrap();
        let next = if m == 12 {
            Date::from_ymd(y + 1, 1, 1)
        } else {
            Date::from_ymd(y, m + 1, 1)
        }
        .unwrap();
        let yesterday = Date::from_days(today.days() - 1);
        let (home, foreign) = prices::foreign_rates(&mut tx, &world, yesterday, "0.01").await;
        let quotas = env.records("crm.quota").unwrap();
        let periods = [month, next]
            .map(|start| {
                RawVals::new()
                    .set_cell("user_id", Cell::Id(seller))
                    .set_cell("team_id", Cell::Id(team))
                    .set_cell("company_id", Cell::Id(world.company))
                    .set_cell("month", Cell::Date(start))
                    .set_cell("amount", Cell::Decimal(1_500.into()))
            })
            .to_vec();
        let quota_rows = quotas.create(&mut tx, periods).await.unwrap();
        let current_quota = quota_rows.iter().next().unwrap();
        assert_eq!(
            current_quota
                .cell(&mut tx, "achieved_amount")
                .await
                .unwrap(),
            Cell::Decimal(Decimal::ZERO)
        );
        let lead = env
            .records("crm.lead")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("kind", Cell::Str("opportunity".into()))
                        .set_cell("name", Cell::Str("Export deal".into()))
                        .set_cell("user_id", Cell::Id(seller))
                        .set_cell("team_id", Cell::Id(team))
                        .set_cell("partner_id", Cell::Id(world.customer))
                        .set_cell("date_deadline", Cell::Date(next))
                        .set_cell("deal_currency_id", Cell::Id(foreign))
                        .set_cell("deal_amount", Cell::Decimal(prices::dec("9.995"))),
                ],
            )
            .await
            .unwrap();
        // Quantize the original currency before applying the 100:1 rate. This keeps
        // the open forecast and the eventual Won amount based on the same principal.
        assert_eq!(
            lead.cell(&mut tx, "deal_amount").await.unwrap(),
            Cell::Decimal(10.into())
        );
        assert_eq!(
            lead.cell(&mut tx, "expected_revenue").await.unwrap(),
            Cell::Decimal(1_000.into())
        );
        assert_eq!(
            forecast(
                &env,
                &mut tx,
                world.company,
                next,
                "Open Forecast",
                "weighted"
            )
            .await,
            Decimal::from(100)
        );
        let _: () = lead
            .call(&mut tx, "action_win", ("Signed contract".to_string(),))
            .await
            .unwrap();
        assert_eq!(
            lead.cell(&mut tx, "closed_date").await.unwrap(),
            Cell::Date(today)
        );
        assert_eq!(
            lead.cell(&mut tx, "won_currency_id").await.unwrap(),
            Cell::Id(home)
        );
        assert_eq!(
            lead.cell(&mut tx, "won_amount").await.unwrap(),
            Cell::Decimal(1_000.into())
        );
        env.records("res.currency.rate")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("name", Cell::Date(today))
                        .set_cell("rate", Cell::Decimal(2.into()))
                        .set_cell("company_id", Cell::Id(world.company))
                        .set_cell("currency_id", Cell::Id(foreign)),
                ],
            )
            .await
            .unwrap();
        assert_eq!(
            lead.cell(&mut tx, "won_amount").await.unwrap(),
            Cell::Decimal(1_000.into())
        );
        assert_eq!(
            forecast(
                &env,
                &mut tx,
                world.company,
                next,
                "Remaining to Target",
                "amount"
            )
            .await,
            Decimal::from(1_500)
        );
        assert_eq!(
            forecast(&env, &mut tx, world.company, next, "Closed Won", "amount").await,
            Decimal::ZERO
        );
        assert_eq!(
            forecast(&env, &mut tx, world.company, month, "Closed Won", "amount").await,
            Decimal::from(1_000)
        );
        assert_eq!(
            forecast(
                &env,
                &mut tx,
                world.company,
                month,
                "Remaining to Target",
                "amount"
            )
            .await,
            Decimal::from(500)
        );
        assert_eq!(
            current_quota
                .cell(&mut tx, "remaining_amount")
                .await
                .unwrap(),
            Cell::Decimal(500.into())
        );
        let action: Value = current_quota
            .call(&mut tx, "action_view_credited_deals", ())
            .await
            .unwrap();
        let Value::Json(action) = action else {
            panic!("expected a window action")
        };
        let credited = erp_sdk::Domain::from_json(&action["domain"]).unwrap();
        assert_eq!(
            env.records("crm.lead")
                .unwrap()
                .search(&mut tx, &credited)
                .await
                .unwrap()
                .ids(),
            lead.ids()
        );
        // The winning period follows the date of the decision even when the expected close was next month.
        let _: () = lead.call(&mut tx, "action_reopen", ()).await.unwrap();
        assert_eq!(
            current_quota
                .cell(&mut tx, "remaining_amount")
                .await
                .unwrap(),
            Cell::Decimal(1_500.into())
        );
        assert_eq!(
            forecast(&env, &mut tx, world.company, month, "Closed Won", "amount").await,
            Decimal::ZERO
        );
        assert_eq!(
            forecast(
                &env,
                &mut tx,
                world.company,
                next,
                "Open Forecast",
                "amount"
            )
            .await,
            Decimal::from(1_000)
        );
        tx.rollback().await.unwrap();
    });
}

#[test]
fn upgrading_crm_twice_keeps_bookings_and_checks_existing_custom_expressions() {
    run(async {
        let (_db, system, _) = cloned_sale_system().await;
        let modules = ["crm", "sale_crm"].map(|name| ModuleName::new(name).unwrap());
        let env = system.system_env(Context::new());
        let installed = Box::pin(system.button_immediate_install(&env, &modules))
            .await
            .unwrap();
        assert!(
            installed.post_commit.is_clean(),
            "{:?}",
            installed.post_commit
        );
        let mut tx = installed.orm.begin(SUPERUSER_ID).await.unwrap();
        let line = xmlid(&mut tx, "sale_crm", "forecast_bookings").await;
        let shipped = xmlid(&mut tx, "sale_crm", "forecast_booking_amount").await;
        // Aggregates on a grouped line must select the same orders.
        let domain = tx
            .env()
            .records("reporting.report.expression")
            .unwrap()
            .browse([shipped])
            .unwrap()
            .cell(&mut tx, "domain")
            .await
            .unwrap();
        // A saved report designer expression has no module XML ID to reinstall or repair.
        let custom = tx
            .env()
            .records("reporting.report.expression")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("line_id", Cell::Id(line))
                        .set_cell("domain", domain)
                        .set_cell("label", Cell::Str("weighted".into()))
                        .set_cell("model", Cell::Str("sale.order".into()))
                        .set_cell("date_field", Cell::Str("date_order".into()))
                        .set_cell("field", Cell::Str("crm_booking_amount".into())),
                ],
            )
            .await
            .unwrap()
            .int()
            .unwrap();
        tx.commit().await.unwrap();
        drop(installed);

        for _ in 0..2 {
            let upgraded = Box::pin(system.button_immediate_upgrade(&env, &modules))
                .await
                .unwrap();
            assert!(
                upgraded.post_commit.is_clean(),
                "{:?}",
                upgraded.post_commit
            );
            let order = upgraded.orm.registry().model("sale.order").unwrap();
            assert!(order.field("crm_booking_amount").is_some());
            let mut tx = upgraded.orm.begin(SUPERUSER_ID).await.unwrap();
            assert_eq!(xmlid(&mut tx, "sale_crm", "forecast_bookings").await, line);
            assert_eq!(
                xmlid(&mut tx, "sale_crm", "forecast_booking_amount").await,
                shipped
            );
            for record in tx
                .env()
                .records("reporting.report.expression")
                .unwrap()
                .browse([shipped, custom])
                .unwrap()
                .iter()
            {
                assert_eq!(
                    record.cell(&mut tx, "line_id").await.unwrap(),
                    Cell::Id(line)
                );
                assert_eq!(
                    record.cell(&mut tx, "field").await.unwrap(),
                    Cell::Str("crm_booking_amount".into())
                );
            }
            tx.rollback().await.unwrap();
        }

        // Simulate a saved definition from a previous release whose field truly disappeared.
        // Ordinary current-version writes would refuse it before an upgrade could see it.
        let loaded = system.load().await.unwrap();
        let mut tx = loaded.orm.begin(SUPERUSER_ID).await.unwrap();
        tx.execute(
            "UPDATE reporting_report_expression SET field='retired_booking_amount' WHERE id=$1",
            &[&custom],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let failure = Box::pin(system.button_immediate_upgrade(&env, &modules))
            .await
            .expect_err("a permanently invalid saved field must block the upgrade");
        let message = erp_testkit::error_chain(&failure);
        assert!(message.contains("retired_booking_amount"), "{message}");
    });
}
