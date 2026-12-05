// SPDX-License-Identifier: MIT OR Apache-2.0
//! The payment status of a purchase order in the database. A blank form of a new order is an
//! unsaved record without an origin: opening it must not fail, and it has no bill to summarise.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration assertions"
)]

use std::path::Path;

use erp_fields::{Cell, Decimal};
use erp_modules::{AddonIndex, InitOptions, ModuleName, ModuleSystem};
use erp_orm::{Context, Orm, RawVals, SUPERUSER_ID, Transaction};
use erp_testkit::{TemplateDb, TestDb};

fn system_for_pool(pool: erp_testkit::deadpool_postgres::Pool) -> ModuleSystem {
    let mut index = AddonIndex::new(true);
    index.add_dev_path(
        std::env::var_os("ERP_TEST_ADDONS_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons"))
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
        .require_sql_objects([
            &erp_addon_account::reconcile::history_guard::MANIFEST,
            &erp_addon_stock::schema_guards::MANIFEST,
            &erp_addon_stock_account::history_guards::MANIFEST,
            &erp_addon_valuation::MANIFEST,
        ])
        .require_sql_uninstall_guards([&erp_addon_account::reconcile::history_guard::UNINSTALL])
        .native_artifact_identities(identities)
        .view_types(erp_addon_web::view_type_contributions())
        .require_core_tables(erp_security::auth::core_tables())
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .code([
            &erp_addon_base::ADDON,
            &erp_addon_barcodes::ADDON,
            &erp_addon_barcodes_gs1_nomenclature::ADDON,
            &erp_addon_uom::ADDON,
            &erp_addon_mail::ADDON,
            &erp_addon_product::ADDON,
            &erp_addon_product_mail::ADDON,
            &erp_addon_web::ADDON,
            &erp_addon_analytic::ADDON,
            &erp_addon_account::ADDON,
            &erp_addon_account_mail::ADDON,
            &erp_addon_reporting::ADDON,
            &erp_addon_stock::ADDON,
            &erp_addon_stock_account::ADDON,
            &erp_addon_valuation::ADDON,
            &erp_addon_stock_mail::ADDON,
            &erp_addon_sales_team::ADDON,
            &erp_addon_sale::ADDON,
            &erp_addon_sale_stock::ADDON,
            &erp_addon_purchase::ADDON,
            &erp_addon_purchase_mail::ADDON,
            &erp_addon_purchase_stock::ADDON,
            &erp_addon_purchase_payment_status::ADDON,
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

/// A database with the purchase payment status addon installed, cloned per test.
async fn installed() -> (TestDb, Orm) {
    let db = TemplateDb::clone_or_init(
        "erp-suite-sale:purchase-payment-status-orders:v1",
        |pool| async move {
            let system = system_for_pool(pool);
            let initialized = Box::pin(system.initialize(InitOptions::new()))
                .await
                .map_err(|e| e.to_string())?;
            if !initialized.post_commit.is_clean() {
                return Err(format!("initialize: {:?}", initialized.post_commit));
            }
            let modules = ["purchase_payment_status"].map(|name| ModuleName::new(name).unwrap());
            let installed = Box::pin(
                system.button_immediate_install(&system.system_env(Context::new()), &modules),
            )
            .await
            .map_err(|e| e.to_string())?;
            if !installed.post_commit.is_clean() {
                return Err(format!("install: {:?}", installed.post_commit));
            }
            Ok::<(), String>(())
        },
    )
    .await
    .unwrap();
    let loaded = Box::pin(system_for_pool(db.pool().clone()).load())
        .await
        .unwrap();
    (db, loaded.orm)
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

#[test]
fn unsaved_purchase_order_without_an_origin_is_no_invoice() {
    run(async {
        let (db, installed) = installed().await;
        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let company = xmlid(&mut tx, "base", "main_company").await;
        let orders = installed
            .env(SUPERUSER_ID, Context::new())
            .with_company(company)
            .unwrap()
            .records("purchase.order")
            .unwrap();
        let blank = tx
            .new_record(&orders, RawVals::new(), None, None)
            .await
            .unwrap();
        assert_eq!(
            blank.cell(&mut tx, "payment_status").await.unwrap(),
            Cell::Str("no_invoice".into())
        );
        for field in ["amount_billed", "amount_paid", "amount_due"] {
            assert_eq!(
                blank.cell(&mut tx, field).await.unwrap(),
                Cell::Decimal(Decimal::ZERO),
                "{field}"
            );
        }
        assert_eq!(
            blank.cell(&mut tx, "has_overdue").await.unwrap(),
            Cell::Bool(false)
        );
        drop(tx);
        drop(db);
    });
}
