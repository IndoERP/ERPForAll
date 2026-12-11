// SPDX-License-Identifier: MIT OR Apache-2.0
//! Customer and vendor ranks through the sales and purchase flows: posting the invoice of a sales
//! order, the bill of a purchase order and a full refund raise the ranks, a sales user who cannot
//! read invoices finds the ranked partners by their ranks, and the backfill is the native step
//! that account's manifest requires.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration assertions"
)]

use std::path::Path;

use erp_fields::{Cell, Decimal, RecId};
use erp_modules::{AddonIndex, InitOptions, ModuleName, ModuleSystem};
use erp_orm::{Command, Context, Env, Orm, RawVals, Records, SUPERUSER_ID, Transaction, UserId};
use erp_sdk::{Domain, Value};
use erp_testkit::{TemplateDb, TestDb};
use serde_json::json;

/// The addons and install of `tests/report_providers.rs`: both binaries share the template
/// `erp-suite-sale:report-providers:v2`, so this builder and the install in [`installed`] must stay
/// identical to that file's.
fn system_for_pool(pool: erp_testkit::deadpool_postgres::Pool) -> ModuleSystem {
    let mut index = AddonIndex::new(true);
    index.add_dev_path(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../addons")
            .canonicalize()
            .unwrap(),
    );
    let identities = index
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
        .collect();
    ModuleSystem::builder(pool, index)
        .native_artifact_identities(identities)
        .view_types(erp_addon_web::view_type_contributions())
        .require_core_tables(erp_security::auth::core_tables())
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .require_sql_objects([&erp_addon_account::reconcile::history_guard::MANIFEST])
        .require_sql_uninstall_guards([&erp_addon_account::reconcile::history_guard::UNINSTALL])
        .code([
            &erp_addon_base::ADDON,
            &erp_addon_web::ADDON,
            &erp_addon_mail::ADDON,
            &erp_addon_uom::ADDON,
            &erp_addon_product::ADDON,
            &erp_addon_product_mail::ADDON,
            &erp_addon_analytic::ADDON,
            &erp_addon_account::ADDON,
            &erp_addon_account_mail::ADDON,
            &erp_addon_reporting::ADDON,
            &erp_addon_sales_team::ADDON,
            &erp_addon_sale::ADDON,
            &erp_addon_purchase::ADDON,
            &erp_addon_purchase_mail::ADDON,
        ])
        .build()
        .unwrap()
}

/// Run `body` on a thread with a large stack: a full install chain exceeds the default one.
fn run(body: impl std::future::Future<Output = ()> + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(body);
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn installed() -> (TestDb, Orm) {
    // the same addons and install as `tests/report_providers.rs`, so the template is shared
    let db = TemplateDb::clone_or_init("erp-suite-sale:report-providers:v2", |pool| async move {
        let system = system_for_pool(pool);
        let initialized = Box::pin(system.initialize(InitOptions::new()))
            .await
            .map_err(|e| e.to_string())?;
        if !initialized.post_commit.is_clean() {
            return Err(format!("initialize: {:?}", initialized.post_commit));
        }
        let modules = ["sale", "purchase"].map(|name| ModuleName::new(name).unwrap());
        let installed =
            Box::pin(system.button_immediate_install(&system.system_env(Context::new()), &modules))
                .await
                .map_err(|e| e.to_string())?;
        if !installed.post_commit.is_clean() {
            return Err(format!("install: {:?}", installed.post_commit));
        }
        Ok::<(), String>(())
    })
    .await
    .unwrap();
    let loaded = Box::pin(system_for_pool(db.pool().clone()).load())
        .await
        .unwrap();
    (db, loaded.orm)
}

/// The installed ORM with the database's compiled access policy, built after the fixture commit.
async fn policy_orm(db: &TestDb, installed: &Orm) -> Orm {
    let registry = std::sync::Arc::clone(installed.registry());
    let source = erp_security::source::PolicySource::build(registry.clone(), db.pool().clone())
        .await
        .unwrap();
    Orm::builder(registry.clone(), db.pool().clone())
        .generation_attachment(erp_orm::GenerationAttachment::new(
            registry.clone(),
            installed
                .env(SUPERUSER_ID, Context::new())
                .generation_attachment::<erp_views::PublishedViewTypes>()
                .unwrap(),
        ))
        .require_core_tables(erp_security::auth::core_tables())
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .resolver(erp_security::resolver::Resolver::for_registry(&registry).unwrap())
        .policy(std::sync::Arc::new(source) as std::sync::Arc<dyn erp_orm::PolicyProvider>)
        .impls(erp_modules::base_models::IMPLS.iter().copied())
        .constraints(erp_modules::base_models::CONSTRAINTS.iter().copied())
        .unlink_hook(erp_data::model_data::UNLINK_HOOK)
        .build()
        .unwrap()
}

async fn xmlid(tx: &mut Transaction, module: &str, name: &str) -> i64 {
    tx.query(
        "SELECT res_id::int8 FROM ir_model_data WHERE module = $1::text AND name = $2::text",
        &[&module, &name],
    )
    .await
    .unwrap()[0]
        .get(0)
}

fn id(value: i64) -> RecId {
    RecId::from_real(value).unwrap()
}

fn text(value: &str) -> Cell {
    Cell::Str(value.into())
}

async fn create(tx: &mut Transaction, env: &Env, model: &str, vals: RawVals) -> Records {
    env.records(model)
        .unwrap()
        .create(tx, vec![vals])
        .await
        .unwrap()
}

/// The record a document action opens.
async fn opened(tx: &mut Transaction, records: &Records, method: &'static str) -> Records {
    let action: Value = records.call(tx, method, ()).await.unwrap();
    let res_id = match action {
        Value::Map(map) => match map.get("res_id") {
            Some(Value::Int(res_id)) => *res_id,
            other => panic!("{method} opened {other:?}"),
        },
        Value::Json(json) => json["res_id"].as_i64().unwrap(),
        other => panic!("{method} returned {other:?}"),
    };
    records
        .env()
        .records("account.move")
        .unwrap()
        .browse([res_id])
        .unwrap()
}

async fn post(tx: &mut Transaction, document: &Records) {
    document
        .call::<(), ()>(tx, "action_post", ())
        .await
        .unwrap();
}

/// (customer rank, vendor rank) of `partner`.
async fn ranks(tx: &mut Transaction, env: &Env, partner: i64) -> (i32, i32) {
    let record = env
        .records("res.partner")
        .unwrap()
        .browse([partner])
        .unwrap();
    let int = |cell: Cell| match cell {
        Cell::Int(value) => value,
        other => panic!("a rank is {other:?}"),
    };
    (
        int(record.cell(tx, "customer_rank").await.unwrap()),
        int(record.cell(tx, "supplier_rank").await.unwrap()),
    )
}

/// Sales and purchase books of the main company: income, receivable, expense and payable accounts
/// and a sale and a purchase journal.
async fn books(tx: &mut Transaction, env: &Env, company: i64) {
    let mut defaults = Vec::new();
    for (code, kind) in [
        ("RK400", "income"),
        ("RK121", "asset_receivable"),
        ("RK600", "expense"),
        ("RK211", "liability_payable"),
    ] {
        let account = create(
            tx,
            env,
            "account.account",
            RawVals::new()
                .set_cell("code", text(code))
                .set_cell("name", text(code))
                .set_cell("account_type", text(kind)),
        )
        .await;
        if matches!(kind, "income" | "expense") {
            defaults.push(account.ids()[0]);
        }
    }
    for ((code, kind), account) in [("RKS", "sale"), ("RKP", "purchase")]
        .into_iter()
        .zip(defaults)
    {
        create(
            tx,
            env,
            "account.journal",
            RawVals::new()
                .set_cell("name", text(code))
                .set_cell("code", text(code))
                .set_cell("type", text(kind))
                .set_cell("company_id", Cell::Id(company))
                .set_cell("default_account_id", Cell::Id(account)),
        )
        .await;
    }
}

struct Fixture {
    db: TestDb,
    installed: Orm,
    company: i64,
    customer: i64,
    vendor: i64,
    invoice: i64,
}

/// A customer whose sales order invoice is posted and a vendor whose purchase order bill is posted,
/// each checked right after its posting, committed.
async fn ranked() -> Fixture {
    let (db, installed) = installed().await;
    let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
    let company = xmlid(&mut tx, "base", "main_company").await;
    let env = tx.env().with_company(company).unwrap();
    books(&mut tx, &env, company).await;
    let unit = xmlid(&mut tx, "uom", "product_uom_unit").await;
    let service = create(
        &mut tx,
        &env,
        "product.product",
        RawVals::new()
            .set_cell("name", text("Ranked service"))
            .set_cell("type", text("service"))
            .set_cell("uom_id", Cell::Id(unit)),
    )
    .await
    .ids()[0];
    let partner = |name: &str| RawVals::new().set_cell("name", text(name));
    let customer = create(&mut tx, &env, "res.partner", partner("Ranked customer"))
        .await
        .ids()[0];
    let vendor = create(&mut tx, &env, "res.partner", partner("Ranked vendor"))
        .await
        .ids()[0];
    assert_eq!(ranks(&mut tx, &env, customer).await, (0, 0));

    let order = create(
        &mut tx,
        &env,
        "sale.order",
        RawVals::new()
            .set_cell("partner_id", Cell::Id(customer))
            .set_cell("company_id", Cell::Id(company))
            .set_commands(
                "order_line",
                [Command::create(
                    RawVals::new()
                        .set_cell("product_id", Cell::Id(service))
                        .set_cell("product_uom_qty", Cell::Decimal(Decimal::ONE))
                        .set_cell("price_unit", Cell::Decimal(Decimal::from(100))),
                )],
            ),
    )
    .await;
    order
        .call::<(), ()>(&mut tx, "action_confirm", ())
        .await
        .unwrap();
    let invoice = opened(&mut tx, &order, "action_create_draft_invoice").await;
    post(&mut tx, &invoice).await;
    assert_eq!(ranks(&mut tx, &env, customer).await, (1, 0));

    let purchase = create(
        &mut tx,
        &env,
        "purchase.order",
        RawVals::new()
            .set_cell("partner_id", Cell::Id(vendor))
            .set_cell("company_id", Cell::Id(company))
            .set_commands(
                "order_line",
                [Command::create(
                    RawVals::new()
                        .set_cell("product_id", Cell::Id(service))
                        .set_cell("name", text("Ranked service"))
                        .set_cell("product_qty", Cell::Decimal(Decimal::ONE))
                        .set_cell("price_unit", Cell::Decimal(Decimal::from(60))),
                )],
            ),
    )
    .await;
    purchase
        .call::<(), ()>(&mut tx, "button_confirm", ())
        .await
        .unwrap();
    let bill = opened(&mut tx, &purchase, "action_create_vendor_bill").await;
    let today = erp_addon_base::company_calendar::business_date(&mut tx, company)
        .await
        .unwrap();
    bill.write(
        &mut tx,
        RawVals::new().set_cell("invoice_date", Cell::Date(today)),
    )
    .await
    .unwrap();
    post(&mut tx, &bill).await;
    assert_eq!(ranks(&mut tx, &env, vendor).await, (0, 1));
    assert_eq!(ranks(&mut tx, &env, customer).await, (1, 0));
    let invoice = invoice.ids()[0];
    tx.commit().await.unwrap();
    drop(tx);
    Fixture {
        db,
        installed,
        company,
        customer,
        vendor,
        invoice,
    }
}

#[test]
fn posting_an_invoice_and_a_bill_ranks_customer_and_vendor() {
    run(async {
        let f = ranked().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let env = tx.env().with_company(f.company).unwrap();
        // a full refund posts the credit note: one more customer document
        let wizard = create(
            &mut tx,
            &env,
            "account.move.reversal",
            RawVals::new()
                .set_cell("move_id", Cell::Id(f.invoice))
                .set_cell("refund_method", text("cancel"))
                .set_cell("reason", text("Returned")),
        )
        .await;
        let _: Value = wizard.call(&mut tx, "reverse_moves", ()).await.unwrap();
        let credits = tx
            .query(
                "SELECT id FROM account_move WHERE move_type = 'out_refund' AND state = 'posted' \
                 AND partner_id = $1",
                &[&f.customer],
            )
            .await
            .unwrap();
        assert_eq!(credits.len(), 1, "the wizard posted one credit note");
        assert_eq!(ranks(&mut tx, &env, f.customer).await, (2, 0));
        assert_eq!(ranks(&mut tx, &env, f.vendor).await, (0, 1));
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}

#[test]
fn a_sales_only_user_finds_customers_and_vendors_by_rank() {
    run(async {
        let f = ranked().await;
        let mut tx = erp_testkit::begin_audited_fixture(&f.installed, SUPERUSER_ID)
            .await
            .unwrap();
        // the base rule refuses a change of users while the database has no administrator
        let system = xmlid(&mut tx, "base", "group_system").await;
        let internal = xmlid(&mut tx, "base", "group_user").await;
        let salesman = xmlid(&mut tx, "sales_team", "group_sale_salesman").await;
        let env = tx.env().with_company(f.company).unwrap();
        let currency: i64 = tx
            .query(
                "SELECT currency_id::int8 FROM res_company WHERE id=$1",
                &[&f.company],
            )
            .await
            .unwrap()[0]
            .get(0);
        let other_company = create(
            &mut tx,
            &env,
            "res.company",
            RawVals::new()
                .set_cell("name", text("Other rank company"))
                .set_cell("currency_id", Cell::Id(currency)),
        )
        .await
        .ids()[0];
        let user = |login: &str, company: i64, groups: Vec<i64>| {
            RawVals::new()
                .set_cell("name", text(login))
                .set_cell("login", text(login))
                .set_cell("company_id", Cell::Id(company))
                .set_commands("company_ids", [Command::set([id(company)])])
                .set_commands("group_ids", [Command::set(groups.into_iter().map(id))])
        };
        create(
            &mut tx,
            &env,
            "res.users",
            user("ranks-admin", f.company, vec![system, internal]),
        )
        .await;
        let seller = create(
            &mut tx,
            &env,
            "res.users",
            user("ranks-seller", f.company, vec![salesman]),
        )
        .await
        .ids()[0];
        let other_seller = create(
            &mut tx,
            &env,
            "res.users",
            user("ranks-other-seller", other_company, vec![salesman]),
        )
        .await
        .ids()[0];
        tx.commit().await.unwrap();
        drop(tx);
        let orm = policy_orm(&f.db, &f.installed).await;
        let mut tx = orm.begin(UserId::new(seller).unwrap()).await.unwrap();
        let env = tx.env().with_company(f.company).unwrap();
        let invoices = env
            .records("account.move")
            .unwrap()
            .browse([f.invoice])
            .unwrap();
        invoices
            .cell(&mut tx, "state")
            .await
            .expect_err("a sales-only user cannot read invoices");
        let partners = env.records("res.partner").unwrap();
        for (field, found, left_out) in [
            ("customer_rank", f.customer, f.vendor),
            ("supplier_rank", f.vendor, f.customer),
        ] {
            let ids = partners
                .search(
                    &mut tx,
                    &Domain::from_json(&json!([[field, ">", 0]])).unwrap(),
                )
                .await
                .unwrap()
                .ids();
            assert!(ids.contains(&found), "{field} > 0 finds {found}: {ids:?}");
            assert!(
                !ids.contains(&left_out),
                "{field} > 0 leaves {left_out} out"
            );
        }
        tx.rollback().await.unwrap();
        drop(tx);
        let mut other = orm.begin(UserId::new(other_seller).unwrap()).await.unwrap();
        let env = other.env().with_company(other_company).unwrap();
        for (field, partner) in [("customer_rank", f.customer), ("supplier_rank", f.vendor)] {
            let records = env.records("res.partner").unwrap();
            assert_eq!(
                records
                    .browse([partner])
                    .unwrap()
                    .cell(&mut other, field)
                    .await
                    .unwrap(),
                Cell::Int(0),
                "shared contacts have no rank in the other company"
            );
            let found = records
                .search(
                    &mut other,
                    &Domain::from_json(&json!([[field, ">", 0]])).unwrap(),
                )
                .await
                .unwrap()
                .ids();
            assert!(!found.contains(&partner));
        }
        other.rollback().await.unwrap();
        drop(other);
        drop(orm);
        f.db.cleanup().await.unwrap();
    });
}

/// The backfill is linked as account's only 1.20 step, at `post`, and is the step the manifest
/// requires as `migrations/1.20/post-backfill_partner_ranks.sql` (a native step provides an entry
/// of its version, stage and name).
#[test]
fn the_rank_backfill_is_the_required_post_step_of_account_1_20() {
    let version = erp_modules::migrations::parse_migration_folder_version("1.20").unwrap();
    let steps: Vec<(&str, &str)> = erp_data::migration::MIGRATIONS
        .iter()
        .filter(|m| {
            m.addon() == "account"
                && erp_modules::migrations::parse_migration_folder_version(m.version())
                    == Some(version)
        })
        .map(|m| (m.stage().as_str(), m.name()))
        .collect();
    assert_eq!(steps, [("post", "backfill_partner_ranks")]);
    let manifest = include_str!("../../../addons/account/manifest.toml");
    let release: Vec<u32> = manifest
        .lines()
        .find_map(|line| line.strip_prefix("version = "))
        .unwrap()
        .trim_matches('"')
        .split('.')
        .map(|part| part.parse().unwrap())
        .collect();
    assert!(release >= vec![1, 20], "{release:?}");
    let (_, list) = manifest.split_once("required_migrations = [").unwrap();
    let (required, _) = list.split_once(']').unwrap();
    assert!(
        required.contains("\"migrations/1.20/post-backfill_partner_ranks.sql\""),
        "{required}"
    );
}
