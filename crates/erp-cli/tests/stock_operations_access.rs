// SPDX-License-Identifier: MIT OR Apache-2.0
//! Installed stock operational permissions: an employee can maintain reference rows,
//! but reading and creating moves, transfers and move lines requires an operational role.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration assertions"
)]
use std::path::Path;
use std::sync::Arc;

use erp_fields::{Cell, RecId};
use erp_modules::{AddonIndex, InitOptions, ModuleName, ModuleSystem};
use erp_orm::{Command, Context, Orm, RawVals, SUPERUSER_ID, UserId};
use erp_security::{resolver::Resolver, source::PolicySource};
use erp_testkit::TestDb;

fn system(db: &TestDb) -> ModuleSystem {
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
    ModuleSystem::builder(db.pool().clone(), index)
        .require_sql_objects([&erp_addon_stock::schema_guards::MANIFEST])
        .native_artifact_identities(identities)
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

#[path = "support/stock_access.rs"]
mod stock_access;
use stock_access::refusal;

#[test]
fn internal_user_can_maintain_references_but_not_operational_rows() {
    run(async {
        let db = TestDb::builder().pool_size(8).create().await.unwrap();
        let system = system(&db);
        let initialized = system.initialize(InitOptions::new()).await.unwrap();
        assert!(initialized.post_commit.is_clean());
        let installed = system
            .button_immediate_install(
                &system.system_env(Context::new()),
                &[ModuleName::new("stock").unwrap()],
            )
            .await
            .unwrap();
        assert!(
            installed.post_commit.is_clean(),
            "{:?}",
            installed.post_commit
        );
        let installed = installed.orm;
        // Activate the optional feature before checking ordinary-user model permissions.
        let mut features = installed.begin(SUPERUSER_ID).await.unwrap();
        let env = features.env();
        for group in [
            "stock.group_stock_multi_locations",
            "stock.group_stock_production_lot",
            "stock.group_stock_tracking_owner",
        ] {
            erp_addon_base::ir_config_setting::toggle_group(&env, &mut features, group, true)
                .await
                .unwrap();
        }
        features.commit().await.unwrap();
        drop(features);
        // the compiled policy of the installed access data, as the server builds it
        let source = PolicySource::build(Arc::clone(installed.registry()), db.pool().clone())
            .await
            .unwrap();
        let orm = Orm::builder(Arc::clone(installed.registry()), db.pool().clone())
            .generation_attachment(erp_orm::GenerationAttachment::new(
                Arc::clone(installed.registry()),
                installed
                    .env(SUPERUSER_ID, Context::new())
                    .generation_attachment::<erp_views::PublishedViewTypes>()
                    .unwrap(),
            ))
            .require_core_tables(erp_security::auth::core_tables())
            .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
            .resolver(Resolver::for_registry(installed.registry()).unwrap())
            .policy(Arc::new(source) as Arc<dyn erp_orm::PolicyProvider>)
            .impls(erp_modules::base_models::IMPLS.iter().copied())
            .constraints(erp_modules::base_models::CONSTRAINTS.iter().copied())
            .unlink_hook(erp_data::model_data::UNLINK_HOOK)
            .build()
            .unwrap();
        let mut tx = erp_testkit::begin_audited_fixture(&orm, SUPERUSER_ID)
            .await
            .unwrap();
        let mut ids = Vec::new();
        for name in ["main_company", "group_system", "group_user"] {
            let rows = tx
                .query(
                    "SELECT res_id FROM ir_model_data WHERE module = 'base' AND name = $1",
                    &[&name],
                )
                .await
                .unwrap();
            ids.push(rows[0].get::<_, i64>(0));
        }
        let company = ids[0];
        // the base rules want an administrator before an ordinary user is created
        let mut users = Vec::new();
        for (login, group) in [("stock-admin", ids[1]), ("stock-clerk", ids[2])] {
            let created = tx
                .env()
                .records("res.users")
                .unwrap()
                .create(
                    &mut tx,
                    vec![
                        RawVals::new()
                            .set_cell("name", Cell::Str(login.into()))
                            .set_cell("login", Cell::Str(login.into()))
                            .set_cell(
                                "password",
                                Cell::Str(format!("{login}-fixture-password").into()),
                            )
                            .set_cell("company_id", Cell::Id(company))
                            .set_commands(
                                "company_ids",
                                [Command::Set(vec![RecId::from_real(company).unwrap()])],
                            )
                            .set_commands(
                                "group_ids",
                                [Command::Set(vec![RecId::from_real(group).unwrap()])],
                            ),
                    ],
                )
                .await
                .unwrap();
            users.push(created.ids()[0]);
        }
        let user = users[1];
        let template = tx
            .env()
            .records("product.template")
            .unwrap()
            .create(
                &mut tx,
                vec![RawVals::new().set_cell("name", Cell::Str("Access fixture".into()))],
            )
            .await
            .unwrap()
            .ids()[0];
        let product: i64 = tx
            .query(
                "SELECT id FROM product_product WHERE product_tmpl_id = $1",
                &[&template],
            )
            .await
            .unwrap()[0]
            .get(0);
        tx.install_audit_schema().await.unwrap();
        tx.commit().await.unwrap();
        drop(tx);
        let mut tx = orm.begin(UserId::new(user).unwrap()).await.unwrap();
        let references = tx.env().records("stock.reference").unwrap();
        let created = references
            .create(
                &mut tx,
                vec![RawVals::new().set_cell("name", Cell::Str("EMPLOYEE-REF".into()))],
            )
            .await
            .unwrap();
        assert_eq!(
            created.cell(&mut tx, "name").await.unwrap(),
            Cell::Str("EMPLOYEE-REF".into())
        );
        created
            .write(
                &mut tx,
                RawVals::new().set_cell("name", Cell::Str("EDITED-REF".into())),
            )
            .await
            .unwrap();
        assert_eq!(
            created.cell(&mut tx, "name").await.unwrap(),
            Cell::Str("EDITED-REF".into())
        );
        for model in [
            "stock.picking",
            "stock.move",
            "stock.move.line",
            "stock.move.line.serial",
            "stock.move.line.correction",
        ] {
            // the refusal names the model's description, read from the installed registry
            let description = installed
                .registry()
                .model(model)
                .unwrap()
                .description
                .clone();
            let description = description.as_str();
            let records = tx.env().records(model).unwrap();
            let error = records
                .search_count(&mut tx, &erp_sdk::Domain::constant(true), None)
                .await
                .unwrap_err();
            assert_eq!(error.kind(), erp_fields::ErrorKind::Access, "{model}");
            assert_eq!(
                error.message(),
                refusal(&orm, "access", "r", description, model).await
            );
            let error = records
                .create(&mut tx, vec![RawVals::new()])
                .await
                .unwrap_err();
            assert_eq!(error.kind(), erp_fields::ErrorKind::Access, "{model}");
            assert_eq!(
                error.message(),
                refusal(&orm, "create", "c", description, model).await
            );
        }
        // the access check comes before the unit work of a move create: a product-unit demand the
        // unit service would refuse by name does not speak first for a caller without access
        let description = installed
            .registry()
            .model("stock.move")
            .unwrap()
            .description
            .clone();
        let error = tx
            .env()
            .records("stock.move")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("product_id", Cell::Id(product))
                        .set_cell("product_uom_qty", Cell::Decimal("2".parse().unwrap()))
                        .set_cell("product_qty", Cell::Decimal("7".parse().unwrap())),
                ],
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind(), erp_fields::ErrorKind::Access, "{error:?}");
        assert_eq!(
            error.message(),
            refusal(&orm, "create", "c", description.as_str(), "stock.move").await
        );
        tx.rollback().await.unwrap();
        drop(tx);
        db.cleanup().await.unwrap();
    });
}
