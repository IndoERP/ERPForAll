// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use erp_addon_reporting::runtime;
use serde_json::{Value as Json, json};

pub(super) async fn dimension(tx: &mut Transaction, company: i64, name: &str) -> i64 {
    create(
        tx,
        "account.analytic.plan",
        RawVals::new()
            .set_cell("name", Cell::Str(name.into()))
            .set_cell("company_id", Cell::Id(company)),
    )
    .await
    .int()
    .unwrap()
}
pub(super) async fn member(
    tx: &mut Transaction,
    company: i64,
    plan: i64,
    name: &str,
    parent: Option<i64>,
) -> i64 {
    create(
        tx,
        "account.analytic.account",
        RawVals::new()
            .set_cell("name", Cell::Str(name.into()))
            .set_cell("company_id", Cell::Id(company))
            .set_cell("plan_id", Cell::Id(plan))
            .set_cell("parent_id", parent.map_or(Cell::Null, Cell::Id)),
    )
    .await
    .int()
    .unwrap()
}
fn cell(row: &Json, column: usize) -> Decimal {
    row["cells"][column]["value"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}
async fn verify_title_upgrade(tx: &mut Transaction) {
    let report = external(tx, "account_reporting", "report_analytic_report").await;
    let migration = erp_sdk::__private::MIGRATIONS
        .iter()
        .find(|m| m.addon() == "account_reporting" && m.name() == "label_primary_assignment_report")
        .unwrap();
    let from = erp_sdk::migrations::SemverVersion::new(1, 17, 0);
    let menu = external(tx, "account_reporting", "menu_analytic_report").await;
    let action = external(tx, "account_reporting", "action_analytic_report").await;
    let pre = erp_sdk::__private::MIGRATIONS
        .iter()
        .find(|m| m.addon() == "account_reporting" && m.name() == "preserve_primary_report_labels")
        .unwrap();
    for (source, expected) in [
        ("Custom management report", "Custom management report"),
        ("Analytic Report", "Primary Assignment Report"),
    ] {
        tx.execute("UPDATE reporting_report SET name=jsonb_build_object('en_US',$2::text,'id_ID','Analisis') WHERE id=$1", &[&report,&source]).await.unwrap();
        tx.execute(
            "UPDATE ir_ui_menu SET name=$2 WHERE id=$1",
            &[&menu, &source],
        )
        .await
        .unwrap();
        tx.execute(
            "UPDATE ir_act_client SET name=$2 WHERE id=$1",
            &[&action, &source],
        )
        .await
        .unwrap();
        for _ in 0..2 {
            (pre.run())(tx, &from).await.unwrap();
            (migration.run())(tx, &from).await.unwrap();
        }
        let row = tx
            .query(
                "SELECT name->>'en_US',name->>'id_ID' FROM reporting_report WHERE id=$1",
                &[&report],
            )
            .await
            .unwrap();
        assert_eq!(row[0].get::<_, String>(0), expected);
        assert_eq!(row[0].get::<_, String>(1), "Analisis");
        let labels = tx
            .query(
                "SELECT m.name,a.name FROM ir_ui_menu m,ir_act_client a WHERE m.id=$1 AND a.id=$2",
                &[&menu, &action],
            )
            .await
            .unwrap();
        assert_eq!(labels[0].get::<_, String>(0), expected);
        assert_eq!(labels[0].get::<_, String>(1), expected);
    }
}

#[test]
fn performance_reports_hierarchies_intersections_and_unique_open_sources() {
    run(|| async {
        let (db, orm) = installed(&["account_reporting", "hr_expense"], false).await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let company = external(&mut tx, "base", "main_company").await;
        drop(tx);
        let mut tx = erp_testkit::begin_audited_fixture_with(
            &orm,
            erp_orm::BeginOptions::new(SUPERUSER_ID)
                .context(Context::new().with_company_id(company)),
        )
        .await
        .unwrap();
        let env = tx.env();
        for group in [
            erp_addon_account::COST_CENTER_GROUP,
            erp_addon_account::BUDGET_AVC_GROUP,
        ] {
            erp_addon_base::ir_config_setting::toggle_group(&env, &mut tx, group, true)
                .await
                .unwrap();
        }
        verify_title_upgrade(&mut tx).await;
        let costs = dimension(&mut tx, company, "Cost centers").await;
        let projects = dimension(&mut tx, company, "Projects in delivery").await;
        let parent = member(&mut tx, company, costs, "Operations", None).await;
        let a = member(&mut tx, company, costs, "East", Some(parent)).await;
        let b = member(&mut tx, company, costs, "West", Some(parent)).await;
        let p = member(&mut tx, company, projects, "Transit", None).await;
        let date = Date::from_ymd(2026, 10, 1).unwrap();
        for (center, signed, active) in [(a, -60, true), (b, -40, true), (a, -1000, false)] {
            let row = create(
                &mut tx,
                "account.analytic.line",
                RawVals::new()
                    .set_cell("name", Cell::Str("Performance source".into()))
                    .set_cell("date", Cell::Date(date))
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell("account_id", Cell::Id(center))
                    .set_cell("amount", Cell::Decimal(Decimal::from(signed)))
                    .set_cell(
                        "analytic_distribution",
                        Cell::Json(json!({format!("{center},{p}"):100}).into()),
                    ),
            )
            .await;
            if !active {
                tx.execute(
                    "UPDATE account_analytic_line SET sealed=true,active=false WHERE id=$1",
                    &[&row.int().unwrap()],
                )
                .await
                .unwrap();
            }
        }
        let budget = create(
            &mut tx,
            "account.budget",
            RawVals::new()
                .set_cell("name", Cell::Str("October allocation".into()))
                .set_cell("company_id", Cell::Id(company))
                .set_cell("date_from", Cell::Date(date))
                .set_cell("date_to", Cell::Date(date)),
        )
        .await
        .int()
        .unwrap();
        let line = create(
            &mut tx,
            "account.budget.line",
            RawVals::new()
                .set_cell("name", Cell::Str("Operations / Transit".into()))
                .set_cell("budget_id", Cell::Id(budget))
                .set_cell("original_amount", Cell::Decimal(Decimal::from(500)))
                .set_cell("analytic_account_id", Cell::Id(parent))
                .set_cell("date_from", Cell::Date(date))
                .set_cell("date_to", Cell::Date(date))
                .set_commands(
                    "dimension_account_ids",
                    [erp_orm::Command::link(
                        erp_fields::RecId::from_real(p).unwrap(),
                    )],
                ),
        )
        .await
        .int()
        .unwrap();
        let approval = tx
            .env()
            .records("account.budget")
            .unwrap()
            .browse([budget])
            .unwrap();
        for action in ["action_budget_confirm", "action_budget_validate"] {
            approval.call::<_, ()>(&mut tx, action, ()).await.unwrap();
        }
        let distribution = json!({format!("{a},{p}"):60,format!("{b},{p}"):40}).to_string();
        // Same PO source can reserve more than one matching budget envelope.
        for _ in 0..2 {
            tx.execute("INSERT INTO account_budget_commitment(name,company_id,budget_line_id,source_model,source_id,date,state,
                allocation_basis,source_distribution,source_ordered_amount,source_open_amount,ordered_amount,open_amount)
                VALUES('PO test',$1,$2,'purchase.order.line',437,'2026-10-01','partially_billed','{}',$3::text::jsonb,100,50,100,50)", &[&company,&line,&distribution]).await.unwrap();
        }
        let report = external(
            &mut tx,
            "account_reporting",
            "report_cost_center_performance",
        )
        .await;
        let env = tx
            .env()
            .with_company(company)
            .unwrap()
            .with_context([("active_test", Value::Bool(false))]);
        let opts=runtime::report_options(&env,&mut tx,report,&json!({"report":report,"companies":[company],"date":{"preset":"custom","from":"2026-10-01","to":"2026-10-31"}})).await.unwrap();
        let data = runtime::report_lines(&env, &mut tx, &opts["options"])
            .await
            .unwrap();
        let lines = data["lines"].as_array().unwrap();
        for (name, actual, committed, released) in [
            ("Cost centers · Operations", 100, 50, 500),
            ("Cost centers · East", 60, 30, 0),
            ("Cost centers · West", 40, 20, 0),
            ("Projects in delivery · Transit", 100, 50, 500),
            ("Total across unique source amounts", 100, 50, 500),
        ] {
            let line = lines.iter().find(|row| row["name"] == name).unwrap();
            assert_eq!(
                (cell(line, 2), cell(line, 3), cell(line, 4)),
                (actual.into(), committed.into(), released.into()),
                "{name}"
            );
        }
        let project = lines
            .iter()
            .find(|r| r["name"] == "Projects in delivery · Transit")
            .unwrap()["id"]
            .as_str()
            .unwrap();
        let detail = runtime::report_expand(&env, &mut tx, &opts["options"], project, 0)
            .await
            .unwrap();
        assert_eq!(detail["lines"].as_array().unwrap().len(), 2);
        let drill =
            runtime::report_drill(&env, &mut tx, &opts["options"], project, &json!({"cell":3}))
                .await
                .unwrap();
        assert_eq!(drill["res_model"], "account.budget.commitment");
        let ids = env
            .records("account.budget.commitment")
            .unwrap()
            .search(
                &mut tx,
                &erp_sdk::Domain::from_json(&drill["domain"]).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ids.len(), 1);

        // The same item belongs to its leaf, the parent and an independent project.
        // Force a second page, with entry order different from date order.
        env.records("reporting.report")
            .unwrap()
            .browse([report])
            .unwrap()
            .write(
                &mut tx,
                RawVals::new().set_cell("load_more_limit", Cell::Int(10)),
            )
            .await
            .unwrap();
        for day in (1..=11).rev() {
            create(
                &mut tx,
                "account.analytic.line",
                RawVals::new()
                    .set_cell("name", Cell::Str(format!("November {day}").into()))
                    .set_cell("date", Cell::Date(Date::from_ymd(2026, 11, day).unwrap()))
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell("account_id", Cell::Id(a))
                    .set_cell("amount", Cell::Decimal(Decimal::from(-1)))
                    .set_cell(
                        "analytic_distribution",
                        Cell::Json(json!({format!("{a},{p}"):100}).into()),
                    ),
            )
            .await;
        }
        let all_options = json!({
            "report":report, "companies":[company], "unfold_all":true,
            "date":{"preset":"custom","from":"2026-10-01","to":"2026-11-30"}
        });
        let all = runtime::report_lines(&env, &mut tx, &all_options)
            .await
            .unwrap();
        let rows = all["lines"].as_array().unwrap();
        for center in [parent, a, b, p] {
            let id = format!(
                "root~reporting.report~{report}|group:account_id~account.analytic.account~{center}"
            );
            let page = runtime::report_expand(&env, &mut tx, &all_options, &id, 0)
                .await
                .unwrap();
            let batch: Vec<_> = rows
                .iter()
                .filter(|r| r["parent"] == id && r["kind"] != "total")
                .collect();
            assert_eq!(json!(batch), page["lines"]);
            if center == b {
                assert_eq!(batch.len(), 1);
                continue;
            }
            assert_eq!(batch.len(), 11);
            assert_eq!(batch[10]["next_offset"], 10);
            let rest = runtime::report_expand(&env, &mut tx, &all_options, &id, 10)
                .await
                .unwrap();
            let remaining = rest["lines"].as_array().unwrap();
            assert_eq!(batch[10]["remaining"], remaining.len());
            assert_eq!(remaining.last().unwrap()["name"], "November 11");
        }
        ensure_admin(&mut tx, company).await;
        let actors = ExpenseActors::create(&mut tx, company).await;
        tx.commit().await.unwrap();
        drop(tx);
        let authenticated = ui_orm(&db, &orm).await;
        let mut tx = authenticated
            .begin_with(
                erp_orm::UserId::new(actors.accountant).unwrap(),
                Context::new().with_company_id(company),
            )
            .await
            .unwrap();
        let env = tx.env().with_context([("active_test", Value::Bool(false))]);
        for (model, kind) in [
            ("account.analytic.line", "form"),
            ("account.analytic.line.dimension", "list"),
        ] {
            erp_addon_web::metadata_test_support::test_get_views(
                &env,
                &mut tx,
                model,
                vec![Value::list([Value::False, Value::str(kind)])],
                32 * 1024 * 1024,
            )
            .await
            .unwrap();
        }
        let items = env.records("account.analytic.line").unwrap();
        let response = items
            .call::<_, Value>(
                &mut tx,
                "analyse_dimensions",
                (
                    costs,
                    projects,
                    vec![p],
                    "2026-10-01".to_owned(),
                    "2026-10-31".to_owned(),
                ),
            )
            .await
            .unwrap();
        assert!(matches!(response, Value::Json(_)));
        let matrix = erp_fields::convert::value_to_json(&response).unwrap();
        assert_eq!(
            matrix["total"]
                .as_str()
                .unwrap()
                .parse::<Decimal>()
                .unwrap(),
            Decimal::from(-100)
        );
        let portions = matrix["cells"].as_array().unwrap();
        assert_eq!(portions.len(), 2);
        for (center, signed) in [(a, -60), (b, -40)] {
            let portion = portions
                .iter()
                .find(|v| v["row"] == center && v["column"] == p)
                .unwrap();
            assert_eq!(portion["items"], 1);
            assert_eq!(
                portion["amount"]
                    .as_str()
                    .unwrap()
                    .parse::<Decimal>()
                    .unwrap(),
                Decimal::from(signed)
            );
        }
        assert_eq!(
            items
                .search(
                    &mut tx,
                    &erp_sdk::Domain::from_json(&matrix["domain"]).unwrap()
                )
                .await
                .unwrap()
                .len(),
            2
        );
        tx.rollback().await.unwrap();
        drop(tx);
        db.cleanup().await.unwrap();
    });
}
