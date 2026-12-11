// SPDX-License-Identifier: MIT OR Apache-2.0
//! Real installation of `stock_account`, its report data, repeat upgrade and uninstall, and the
//! upgrade that drops the valuation engine of versions up to 1.10.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration assertions"
)]
use erp_modules::system::ModuleSystemBuilder;
use erp_modules::{AddonIndex, InitOptions, ModuleName, ModuleSystem};
use erp_sdk::{Cell, Command, Context, ErrorKind, Orm, RawVals, RecId, SUPERUSER_ID, UserId};
use erp_security::{resolver::Resolver, source::PolicySource};
use erp_testkit::TestDb;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[path = "stock_account_install/cost_policy.rs"]
mod cost_policy;
#[path = "stock_account_install/engine_upgrade.rs"]
mod engine_upgrade;
#[path = "support/report_frame.rs"]
mod report_frame;

fn addons() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../addons")
        .canonicalize()
        .unwrap()
}

fn identities(addons: &Path) -> BTreeMap<ModuleName, String> {
    let mut index = AddonIndex::new(true);
    index.add_dev_path(addons);
    index
        .discover_entries()
        .unwrap()
        .into_iter()
        .map(|(name, entry)| {
            let snapshot = erp_modules::artifact_identity::ArtifactSnapshot::capture(
                name.as_str(),
                Path::new(entry.source_location()),
            )
            .unwrap();
            (name, snapshot.digest().to_owned())
        })
        .collect()
}

/// The module system over `addons`, still without the SQL objects of `stock_account`.
fn builder(db: &TestDb, addons: &Path) -> ModuleSystemBuilder {
    let mut index = AddonIndex::new(true);
    index.add_dev_path(addons);
    ModuleSystem::builder(db.pool().clone(), index)
        .require_sql_objects([
            &erp_addon_account::reconcile::history_guard::MANIFEST,
            &erp_addon_stock::schema_guards::MANIFEST,
        ])
        .native_artifact_identities(identities(addons))
        .view_types(erp_addon_web::view_type_contributions())
        .require_core_tables(erp_security::auth::core_tables())
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .code([
            &erp_addon_base::ADDON,
            &erp_addon_web::ADDON,
            &erp_addon_barcodes::ADDON,
            &erp_addon_barcodes_gs1_nomenclature::ADDON,
            &erp_addon_uom::ADDON,
            &erp_addon_product::ADDON,
            &erp_addon_stock::ADDON,
            &erp_addon_reporting::ADDON,
            &erp_addon_analytic::ADDON,
            &erp_addon_account::ADDON,
            &erp_addon_stock_account::ADDON,
        ])
}

fn system(db: &TestDb) -> ModuleSystem {
    builder(db, &addons())
        .require_sql_objects([&erp_addon_stock_account::history_guards::MANIFEST])
        .build()
        .unwrap()
}

#[test]
fn install_repeat_upgrade_and_uninstall_keep_the_stock_only_boundary() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(install());
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn install() {
    let db = TestDb::create().await.unwrap();
    let system = system(&db);
    let init = Box::pin(system.initialize(InitOptions::new().with_skip_auto_install(true)))
        .await
        .unwrap();
    assert!(init.post_commit.is_clean());
    let stock = Box::pin(system.button_immediate_install(
        &init.orm.env(SUPERUSER_ID, Context::new()),
        &[ModuleName::new("stock").unwrap()],
    ))
    .await
    .unwrap();
    assert!(stock.post_commit.is_clean());
    let mut tx = stock.orm.begin(SUPERUSER_ID).await.unwrap();
    assert_eq!(
        tx.query(
            "SELECT state::text FROM ir_module_module WHERE name='account'",
            &[]
        )
        .await
        .unwrap()[0]
            .get::<_, String>(0),
        "uninstalled"
    );
    tx.rollback().await.unwrap();
    drop(tx);
    let installed = Box::pin(system.button_immediate_install(
        &stock.orm.env(SUPERUSER_ID, Context::new()),
        &[ModuleName::new("stock_account").unwrap()],
    ))
    .await
    .unwrap();
    assert!(installed.post_commit.is_clean());
    let mut tx = installed.orm.begin(SUPERUSER_ID).await.unwrap();
    for name in ["stock_account", "account", "analytic", "stock"] {
        assert_eq!(
            tx.query(
                "SELECT state::text FROM ir_module_module WHERE name=$1",
                &[&name]
            )
            .await
            .unwrap()[0]
                .get::<_, String>(0),
            "installed"
        );
    }
    // A fresh install has nothing of the valuation engine that versions up to 1.10 shipped.
    assert_eq!(
        engine_upgrade::engine_leftovers(&mut tx).await,
        Vec::<String>::new()
    );
    tx.rollback().await.unwrap();
    drop(tx);
    let (company, product, stock_manager, stock_user) = actors(&installed.orm).await;
    // ModuleSystem's operation ORM is SuperuserOnly. Exercise actual installed ACLs through
    // a resolved user and the compiled database policy, as the runtime does.
    let runtime = runtime(&installed.orm, &db).await;
    verify_valuation_report(
        &installed.orm,
        &runtime,
        company,
        product,
        stock_manager,
        stock_user,
    )
    .await;
    let old_report = rewind_stock_report(&installed.orm).await;
    let stock_addon = ModuleName::new("stock").unwrap();
    let accounting_addon = ModuleName::new("stock_account").unwrap();
    let upgraded = Box::pin(system.button_immediate_upgrade(
        &installed.orm.env(SUPERUSER_ID, Context::new()),
        &[stock_addon.clone(), accounting_addon],
    ))
    .await
    .unwrap();
    assert!(upgraded.post_commit.is_clean());
    let mut tx = upgraded.orm.begin(SUPERUSER_ID).await.unwrap();
    let built_in_target = stock_report_route(&mut tx).await;
    assert_ne!(built_in_target, old_report);
    let report = tx.env().records("reporting.report").unwrap();
    assert_eq!(
        report
            .browse([old_report])
            .unwrap()
            .cell(&mut tx, "name")
            .await
            .unwrap(),
        Cell::Str("Customized legacy stock report".into())
    );
    assert_eq!(
        report
            .browse([built_in_target])
            .unwrap()
            .cell(&mut tx, "name")
            .await
            .unwrap(),
        Cell::Str("Stock Report".into())
    );
    assert_eq!(
        tx.query(
            "SELECT a.params->>'custom' FROM ir_act_client a JOIN ir_model_data x ON x.res_id=a.id
             WHERE x.module='stock' AND x.name='action_report_stock_position'",
            &[],
        )
        .await
        .unwrap()[0]
            .get::<_, String>(0),
        "preserve me"
    );
    tx.rollback().await.unwrap();
    drop(tx);
    // Reapply the cutover to a copy of the older version marker with a customized target.
    let mut tx = upgraded.orm.begin(SUPERUSER_ID).await.unwrap();
    let custom_target: i64 = tx.query(
        "SELECT res_id FROM ir_model_data WHERE module='stock' AND name='report_moves_analysis'",
        &[],
    ).await.unwrap()[0].get(0);
    set_stock_report_route(&mut tx, custom_target).await;
    tx.commit().await.unwrap();
    drop(tx);
    let upgraded = Box::pin(system.button_immediate_upgrade(
        &upgraded.orm.env(SUPERUSER_ID, Context::new()),
        &[stock_addon],
    ))
    .await
    .unwrap();
    assert!(upgraded.post_commit.is_clean());
    let mut tx = upgraded.orm.begin(SUPERUSER_ID).await.unwrap();
    assert_eq!(stock_report_route(&mut tx).await, custom_target);
    tx.rollback().await.unwrap();
    drop(tx);
    // Nothing keeps the addon installed: it uninstalls and installs again.
    let module = [ModuleName::new("stock_account").unwrap()];
    let caller = system.system_env(Context::new());
    let emptied = Box::pin(system.button_immediate_uninstall(&caller, &module))
        .await
        .unwrap();
    assert!(emptied.uninstalled.contains(&module[0]));
    let installed = Box::pin(system.button_immediate_install(&caller, &module))
        .await
        .unwrap();
    let mut tx = installed.orm.begin(SUPERUSER_ID).await.unwrap();
    assert_eq!(
        tx.query(
            "SELECT state::text FROM ir_module_module WHERE name='stock_account'",
            &[]
        )
        .await
        .unwrap()[0]
            .get::<_, String>(0),
        "installed"
    );
    tx.rollback().await.unwrap();
    drop(tx);
    db.cleanup().await.unwrap();
}

/// The main company, a product, an inventory manager and an inventory user.
async fn actors(orm: &Orm) -> (i64, i64, UserId, UserId) {
    let mut tx = erp_testkit::begin_audited_fixture(orm, SUPERUSER_ID)
        .await
        .unwrap();
    let company: i64 = tx
        .query(
            "SELECT res_id FROM ir_model_data WHERE module='base' AND name='main_company'",
            &[],
        )
        .await
        .unwrap()[0]
        .get(0);
    let admin_group: i64 = tx
        .query(
            "SELECT res_id FROM ir_model_data WHERE module='base' AND name='group_system'",
            &[],
        )
        .await
        .unwrap()[0]
        .get(0);
    let stock_group = tx.query("SELECT res_id::int8 FROM ir_model_data WHERE module='stock' AND name='group_stock_user'", &[]).await.unwrap()[0].get::<_,i64>(0);
    let stock_manager_group = tx
        .query(
            "SELECT res_id FROM ir_model_data WHERE module='stock' AND name='group_stock_manager'",
            &[],
        )
        .await
        .unwrap()[0]
        .get::<_, i64>(0);
    let users = tx.env().records("res.users").unwrap();
    let create_user = |name: &str, group: i64| {
        RawVals::new()
            .set_cell("name", Cell::Str(name.into()))
            .set_cell("login", Cell::Str(name.into()))
            .set_cell("company_id", Cell::Id(company))
            .set_commands(
                "company_ids",
                [Command::Set(vec![RecId::from_real(company).unwrap()])],
            )
            .set_commands(
                "group_ids",
                [Command::Set(vec![RecId::from_real(group).unwrap()])],
            )
    };
    let created = users
        .create(
            &mut tx,
            vec![
                // a database keeps at least one administrator
                create_user("administrator", admin_group),
                create_user("inventory_reader", stock_group),
                create_user("inventory_manager", stock_manager_group),
            ],
        )
        .await
        .unwrap();
    let stock_user = UserId::new(created.rec_ids()[1].get()).unwrap();
    let stock_manager = UserId::new(created.rec_ids()[2].get()).unwrap();
    let tmpl:i64=tx.query("INSERT INTO product_template(name,uom_id,type,tracking) SELECT '{\"en_US\":\"Valuation fixture\"}',id,'consu','none' FROM uom_uom ORDER BY id LIMIT 1 RETURNING id",&[]).await.unwrap()[0].get(0);
    let product: i64 = tx
        .query(
            "INSERT INTO product_product(product_tmpl_id) VALUES($1) RETURNING id",
            &[&tmpl],
        )
        .await
        .unwrap()[0]
        .get(0);
    tx.commit().await.unwrap();
    (company, product, stock_manager, stock_user)
}

/// The ORM a server runs for the installed registry: resolved users and the compiled policy.
async fn runtime(orm: &Orm, db: &TestDb) -> Orm {
    let policy = PolicySource::build(Arc::clone(orm.registry()), db.pool().clone())
        .await
        .unwrap();
    Orm::builder(Arc::clone(orm.registry()), db.pool().clone())
        .require_core_tables(erp_security::auth::core_tables())
        .resolver(Resolver::for_registry(orm.registry()).unwrap())
        .policy(Arc::new(policy) as Arc<dyn erp_orm::PolicyProvider>)
        .impls(erp_modules::base_models::IMPLS.iter().copied())
        .constraints(erp_modules::base_models::CONSTRAINTS.iter().copied())
        .unlink_hook(erp_data::model_data::UNLINK_HOOK)
        .build()
        .unwrap()
}

async fn stock_report_route(tx: &mut erp_sdk::Transaction) -> i64 {
    tx.query(
        "SELECT (a.params->>'report')::int8 FROM ir_act_client a
         JOIN ir_model_data x ON x.res_id=a.id AND x.model='ir.actions.client'
         WHERE x.module='stock' AND x.name='action_report_stock_position'",
        &[],
    )
    .await
    .unwrap()[0]
        .get(0)
}

async fn set_stock_report_route(tx: &mut erp_sdk::Transaction, target: i64) {
    tx.execute(
        "UPDATE ir_act_client a
         SET params=jsonb_build_object('report', $1::int8, 'custom', 'preserve me')
         FROM ir_model_data x WHERE x.res_id=a.id AND x.model='ir.actions.client'
           AND x.module='stock' AND x.name='action_report_stock_position'",
        &[&target],
    )
    .await
    .unwrap();
    tx.execute(
        "UPDATE ir_model_data SET noupdate=false
         WHERE module='stock' AND name='action_report_stock_position'",
        &[],
    )
    .await
    .unwrap();
    tx.execute(
        "UPDATE ir_module_module SET latest_version='1.11.0' WHERE name='stock'",
        &[],
    )
    .await
    .unwrap();
}

async fn rewind_stock_report(orm: &Orm) -> i64 {
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let legacy: i64 = tx.query(
        "SELECT res_id FROM ir_model_data WHERE module='stock' AND name='report_stock_position'",
        &[],
    ).await.unwrap()[0].get(0);
    let quantity = stock_report_route(&mut tx).await;
    set_stock_report_route(&mut tx, legacy).await;
    tx.execute("DELETE FROM reporting_report WHERE id=$1", &[&quantity])
        .await
        .unwrap();
    tx.execute(
        "DELETE FROM ir_model_data
         WHERE module='stock' AND starts_with(name, 'report_stock_quantity')",
        &[],
    )
    .await
    .unwrap();
    for (name, model) in [
        ("menu_report_stock_valuation", "ir.ui.menu"),
        ("action_report_stock_valuation", "ir.actions.client"),
    ] {
        let id: i64 = tx.query(
            "DELETE FROM ir_model_data WHERE module='stock_account' AND name=$1 RETURNING res_id",
            &[&name],
        ).await.unwrap()[0].get(0);
        tx.env()
            .records(model)
            .unwrap()
            .browse([id])
            .unwrap()
            .unlink(&mut tx)
            .await
            .unwrap();
    }
    tx.execute(
        "UPDATE ir_module_module SET latest_version='1.6.0' WHERE name='stock_account'",
        &[],
    )
    .await
    .unwrap();
    tx.env()
        .records("reporting.report")
        .unwrap()
        .browse([legacy])
        .unwrap()
        .write(
            &mut tx,
            RawVals::new().set_cell("name", Cell::Str("Customized legacy stock report".into())),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    legacy
}

async fn verify_valuation_report(
    system: &Orm,
    runtime: &Orm,
    company: i64,
    product: i64,
    manager: UserId,
    clerk: UserId,
) {
    use erp_addon_reporting::runtime::{report_lines, report_options};
    use serde_json::{Value as Json, json};
    let mut setup = system.begin(SUPERUSER_ID).await.unwrap();
    let report = setup.query("SELECT res_id::int8 FROM ir_model_data WHERE module='stock' AND name='report_stock_position'", &[]).await.unwrap()[0].get::<_,i64>(0);
    let place = setup.query("SELECT id FROM stock_location WHERE company_id=$1 AND usage='internal' ORDER BY id LIMIT 1", &[&company]).await.unwrap()[0].get::<_,i64>(0);
    let external = setup
        .env()
        .records("res.partner")
        .unwrap()
        .create(
            &mut setup,
            vec![RawVals::new().set_cell("name", Cell::Str("Consignment owner".into()))],
        )
        .await
        .unwrap()
        .ids()[0];
    setup.execute("INSERT INTO stock_quant(company_id,product_id,location_id,owner_id,quantity,reserved_quantity,in_date) VALUES ($1,$2,$3,NULL,4,0,now()),($1,$2,$3,$4,19,0,now())", &[&company,&product,&place,&external]).await.unwrap();
    let currency: i64 = setup
        .query(
            "SELECT currency_id FROM res_company WHERE id=$1",
            &[&company],
        )
        .await
        .unwrap()[0]
        .get(0);
    let foreign_company = setup
        .env()
        .records("res.company")
        .unwrap()
        .create(
            &mut setup,
            vec![
                RawVals::new()
                    .set_cell(
                        "name",
                        Cell::Str("Out of scope stock report company".into()),
                    )
                    .set_cell("currency_id", Cell::Id(currency)),
            ],
        )
        .await
        .unwrap()
        .ids()[0];
    let foreign_location: i64 = setup
        .query(
            "INSERT INTO stock_location(name,usage,company_id)
         VALUES('Out of scope stock report location','internal',$1) RETURNING id",
            &[&foreign_company],
        )
        .await
        .unwrap()[0]
        .get(0);
    setup.execute(
        "INSERT INTO stock_quant(company_id,product_id,location_id,quantity,reserved_quantity,in_date)
         VALUES ($1,$2,$3,100,0,now())",
        &[&foreign_company, &product, &foreign_location],
    ).await.unwrap();
    let quantity = stock_report_route(&mut setup).await;
    assert_ne!(quantity, report);
    let valuation_action = setup
        .query(
            "SELECT (a.params->>'report')::int8 FROM ir_act_client a
         JOIN ir_model_data x ON x.res_id=a.id AND x.model='ir.actions.client'
         WHERE x.module='stock_account' AND x.name='action_report_stock_valuation'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(valuation_action[0].get::<_, i64>(0), report);
    let menus = setup
        .query(
            "SELECT name, res_id FROM ir_model_data
         WHERE (module, name) IN (('stock', 'menu_report_stock_position'),
                                  ('stock', 'menu_report_moves_analysis'),
                                  ('stock', 'menu_stock_quant'),
                                  ('stock_account', 'menu_report_stock_valuation'))
         ORDER BY name",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(menus.len(), 4);
    setup.commit().await.unwrap();
    drop(setup);
    for (user, expected) in [(manager, true), (clerk, false)] {
        let mut tx = runtime.begin_caller(user).await.unwrap();
        let env = tx.env();
        let visible = erp_addon_base::ir_ui_menu::IrUiMenu::visible_menu_ids(&env, &mut tx, false)
            .await
            .unwrap();
        for menu in &menus {
            let name: &str = menu.get(0);
            let id: i64 = menu.get(1);
            assert_eq!(
                visible.contains(&id),
                name == "menu_report_stock_position" || expected,
                "visibility of {name}"
            );
        }

        let mut options = report_options(&env, &mut tx, quantity, &Json::Null)
            .await
            .unwrap()["options"]
            .clone();
        let labels: Vec<_> = options["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|column| column["label"].as_str().unwrap())
            .collect();
        assert_eq!(labels, ["on_hand", "reserved", "available"]);
        options["unfold_all"] = json!(true);
        let rows = report_lines(&env, &mut tx, &options).await.unwrap();
        assert!(
            rows["lines"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["name"] != "Out of scope stock report location")
        );
        let amounts = rows["lines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "Valuation fixture")
            .unwrap()["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|cell| {
                cell["value"]
                    .as_str()
                    .unwrap()
                    .parse::<erp_sdk::Decimal>()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(amounts, [23, 0, 23].map(erp_sdk::Decimal::from));
        for format in ["pdf", "xlsx"] {
            let body = json!({"report": quantity, "options": options, "format": format});
            let file = erp_addon_reporting::export::prepare(&mut tx, body.to_string().as_bytes())
                .await
                .unwrap();
            assert_eq!(file.file_name(), format!("Stock Report.{format}"));
            if format == "pdf" {
                use erp_report::LayoutEngine as _;
                let document = report_frame::through_frame(&file.document().unwrap());
                let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons/report_fonts");
                let engine =
                    erp_report_typst::TypstEngine::new(&fonts, erp_report::Limits::default())
                        .unwrap();
                let rendered = engine.render(&document).unwrap();
                let pdf = lopdf::Document::load_mem(rendered.bytes()).unwrap();
                let text = pdf.extract_text(&[1]).unwrap();
                assert!(
                    text.split_whitespace()
                        .collect::<String>()
                        .contains("Valuationfixture")
                );
            } else {
                let workbook = file.xlsx().unwrap();
                assert!(workbook.bytes.starts_with(b"PK\x03\x04"));
            }
        }
        tx.rollback().await.unwrap();
    }
    let mut tx = runtime.begin_caller(manager).await.unwrap();
    let env = tx.env();
    let options = report_options(&env, &mut tx, report, &Json::Null)
        .await
        .unwrap()["options"]
        .clone();
    assert!(
        options["columns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["label"] == "value")
    );
    // Stock Account alone keeps no inventory cost: the Value column says where one comes from.
    let missing = report_lines(&env, &mut tx, &options).await.unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::Validation);
    assert_eq!(
        missing.message(),
        format!(
            "A stock line (product id {product}) has no inventory cost. Publish an inventory posting book in Inventory Accounting before requesting Stock Value."
        )
    );
    tx.rollback().await.unwrap();
    drop(tx);

    let mut tx = runtime.begin_caller(clerk).await.unwrap();
    let env = tx.env();
    let options = report_options(&env, &mut tx, report, &Json::Null)
        .await
        .unwrap()["options"]
        .clone();
    assert!(
        options["columns"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["label"] != "value")
    );
    assert_eq!(
        report_lines(&env, &mut tx, &options).await.unwrap()["lines"][0]["cells"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    tx.rollback().await.unwrap();
}
