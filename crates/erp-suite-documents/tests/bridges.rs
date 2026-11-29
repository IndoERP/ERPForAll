// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::expect_used, clippy::panic, reason = "integration assertions")]
use erp_modules::{AddonIndex, InitOptions, ModuleName, ModuleSystem};
use erp_orm::{Context, GenerationAttachment, Orm, SUPERUSER_ID, UserId};
use erp_sdk::ValueMap;
use erp_sdk::prelude::*;
use erp_sdk::serde_json::Value as Json;
use erp_testkit::TestDb;
use std::path::Path;

#[test]
fn bridges_lower_native_views_and_protect_provenance() {
    std::thread::Builder::new()
        .stack_size(24 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("test runtime")
                .block_on(check_bridges());
        })
        .expect("spawn")
        .join()
        .expect("bridge scenario");
}

const VIEW_MODULES: [&str; 7] = [
    "documents_account",
    "documents_approvals",
    "documents_hr",
    "documents_project",
    "documents_purchase",
    "documents_sale",
    "documents_sign",
];

async fn xml_id(tx: &mut Transaction, module: &str, name: &str) -> i64 {
    let rows = tx
        .query(
            "SELECT res_id FROM ir_model_data WHERE module=$1 AND name=$2",
            &[&module, &name],
        )
        .await
        .expect("external identity");
    rows.first().expect("XML id exists").get(0)
}

fn has_wire_name(value: &Json, name: &str, object_button: bool) -> bool {
    match value {
        Json::Object(fields) => {
            let named = fields.get("name").and_then(Json::as_str) == Some(name);
            (named
                && (!object_button
                    || fields.get("button_type").and_then(Json::as_str) == Some("object")))
                || fields
                    .values()
                    .any(|value| has_wire_name(value, name, object_button))
        }
        Json::Array(items) => items
            .iter()
            .any(|value| has_wire_name(value, name, object_button)),
        _ => false,
    }
}

async fn check_installed_views(db: &TestDb, installed: &Orm) {
    let mut setup = installed.begin(SUPERUSER_ID).await.expect("setup");
    let company: i64 = setup
        .query("SELECT id FROM res_company ORDER BY id LIMIT 1", &[])
        .await
        .expect("company")[0]
        .get(0);
    let group = xml_id(&mut setup, "base", "group_system").await;
    let user = setup
        .env()
        .records("res.users")
        .expect("users")
        .create(
            &mut setup,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("Workspace administrator".into()))
                    .set_cell("login", Cell::Str("workspace-view-admin".into()))
                    .set_cell("company_id", Cell::Id(company))
                    .set_commands(
                        "company_ids",
                        [Command::link(
                            RecId::from_real(company).expect("company id"),
                        )],
                    )
                    .set_commands(
                        "group_ids",
                        [Command::link(RecId::from_real(group).expect("group id"))],
                    ),
            ],
        )
        .await
        .expect("administrator")
        .int()
        .expect("user id");
    setup.commit().await.expect("publish membership");
    drop(setup);

    let registry = installed.registry();
    let policy = erp_security::source::PolicySource::build(Arc::clone(registry), db.pool().clone())
        .await
        .expect("policy with installed groups");
    let published = installed
        .env(SUPERUSER_ID, Context::new())
        .generation_attachment::<erp_views::PublishedViewTypes>()
        .expect("installed view types");
    let runtime = Orm::builder(Arc::clone(registry), db.pool().clone())
        .generation_attachment(GenerationAttachment::new(Arc::clone(registry), published))
        .policy(Arc::new(policy) as Arc<dyn erp_orm::PolicyProvider>)
        .resolver(erp_security::resolver::Resolver::for_registry(registry).expect("resolver"))
        .require_core_tables(erp_security::auth::core_tables())
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .impls(erp_modules::base_models::IMPLS.iter().copied())
        .constraints(erp_modules::base_models::CONSTRAINTS.iter().copied())
        .build()
        .expect("request ORM");
    let mut request = runtime
        .begin(UserId::new(user).expect("user id"))
        .await
        .expect("request");
    check_web_views(&mut request).await;
    request.rollback().await.expect("finish request");
}

async fn check_web_views(tx: &mut Transaction) {
    let env = tx.env();
    let actions = env
        .records("ir.actions.act_window")
        .expect("window actions");
    for name in [
        "document_action",
        "folder_action",
        "tag_action",
        "request_action",
        "rule_action",
    ] {
        let id = xml_id(tx, "documents", name).await;
        let action = actions.browse([id]).expect("explicit action");
        let bundle: Value = action
            .call(
                tx,
                "erp_load_web_action_views",
                (1_u64, None::<ValueMap>, None::<bool>),
            )
            .await
            .unwrap_or_else(|error| panic!("documents.{name}: {error}"));
        assert!(
            matches!(bundle, Value::Json(value) if value.get("action").is_some() && value.get("views").is_some()),
            "documents.{name}"
        );
    }

    for (model, module, view, names) in [
        (
            "documents.version",
            "documents",
            "version_form",
            &[
                "action_download",
                "action_request_signature",
                "erp_release_document",
            ][..],
        ),
        (
            "documents.document",
            "documents",
            "document_form",
            &[
                "version_ids",
                "signing_link_ids",
                "released_version_id",
                "source_sale_order_id",
                "source_purchase_order_id",
                "source_account_move_id",
                "source_employee_id",
                "source_project_id",
                "source_task_id",
            ][..],
        ),
        (
            "sale.order",
            "sale",
            "view_order_form",
            &["managed_document_ids"][..],
        ),
        (
            "purchase.order",
            "purchase",
            "purchase_order_form",
            &["managed_document_ids"][..],
        ),
        (
            "account.move",
            "account",
            "view_invoice_form",
            &["managed_document_ids"][..],
        ),
        (
            "project.project",
            "project",
            "project_project_view_form",
            &["managed_document_ids"][..],
        ),
        (
            "project.task",
            "project",
            "project_task_view_form",
            &["managed_document_ids"][..],
        ),
        (
            "hr.employee",
            "hr",
            "hr_employee_view_form",
            &["managed_document_ids"][..],
        ),
    ] {
        let id = xml_id(tx, module, view).await;
        let request = vec![Value::list([Value::Int(id), Value::str("form")])];
        let lowered: Value = env
            .records(model)
            .expect("form model")
            .call(tx, "get_views", (request, 1_u64, None::<ValueMap>))
            .await
            .unwrap_or_else(|error| panic!("{module}.{view}: {error}"));
        let Value::Json(description) = lowered else {
            panic!("{module}.{view} did not return a JSON view description");
        };
        let layout = description.get("views").expect("form view descriptions");
        for name in names {
            assert!(
                has_wire_name(layout, name, model == "documents.version"),
                "{module}.{view} omits {name}"
            );
        }
    }
}

async fn check_bridges() {
    let db = TestDb::create().await.expect("isolated database");
    let mut index = AddonIndex::new(true);
    let addons = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../addons")
        .canonicalize()
        .expect("addon tree");
    let names = [
        "account",
        "analytic",
        "approvals",
        "base",
        "uom",
        "web",
        "mail",
        "web_gantt",
        "project",
        "hr",
        "sign",
        "documents",
        "documents_approvals",
        "documents_business",
        "documents_hr",
        "documents_sign",
        "product",
        "purchase",
        "reporting",
        "sale",
        "sales_team",
    ];
    // Keep the install and its post-commit identity checks on the same snapshot.
    let snapshot_dir = tempfile::tempdir().expect("temporary addon directory");
    let root = snapshot_dir.path().canonicalize().expect("snapshot path");
    let mut identities = std::collections::BTreeMap::new();
    for name in names.into_iter().chain(
        VIEW_MODULES
            .into_iter()
            .filter(|name| !names.contains(name)),
    ) {
        let snapshot =
            erp_modules::artifact_identity::ArtifactSnapshot::capture(name, &addons.join(name))
                .expect("capture addon");
        let target = root.join(name);
        for (relative, bytes) in snapshot.files() {
            let file = target.join(relative);
            std::fs::create_dir_all(file.parent().expect("file parent"))
                .expect("snapshot directory");
            std::fs::write(file, bytes).expect("snapshot file");
        }
        index.add_dev_path(target);
        if names.contains(&name) {
            identities.insert(
                ModuleName::new(name).expect("module name"),
                snapshot.digest().to_owned(),
            );
        }
    }
    let system = ModuleSystem::builder(db.pool().clone(), index)
        .native_artifact_identities(identities)
        .require_sql_objects([&erp_addon_account::reconcile::history_guard::MANIFEST])
        .require_sql_uninstall_guards([&erp_addon_account::reconcile::history_guard::UNINSTALL])
        .view_types(erp_addon_web::view_type_contributions())
        .view_types(erp_addon_web_gantt::view_type_contributions())
        .require_core_tables(erp_security::auth::core_tables())
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .code([
            &erp_addon_account::ADDON,
            &erp_addon_analytic::ADDON,
            &erp_addon_approvals::ADDON,
            &erp_addon_base::ADDON,
            &erp_addon_uom::ADDON,
            &erp_addon_web::ADDON,
            &erp_addon_mail::ADDON,
            &erp_addon_web_gantt::ADDON,
            &erp_addon_project::ADDON,
            &erp_addon_hr::ADDON,
            &erp_addon_sign::ADDON,
            &erp_addon_documents::ADDON,
            &erp_addon_documents_approvals::ADDON,
            &erp_addon_documents_business::ADDON,
            &erp_addon_documents_hr::ADDON,
            &erp_addon_documents_sign::ADDON,
            &erp_addon_product::ADDON,
            &erp_addon_purchase::ADDON,
            &erp_addon_reporting::ADDON,
            &erp_addon_sale::ADDON,
            &erp_addon_sales_team::ADDON,
        ])
        .build()
        .expect("test module system");
    let initialized = Box::pin(system.initialize(InitOptions::new().with_skip_auto_install(true)))
        .await
        .expect("base");
    let installer = initialized.orm.env(SUPERUSER_ID, Context::new());
    let names = VIEW_MODULES.map(|n| ModuleName::new(n).expect("valid module name"));
    let installed = Box::pin(system.button_immediate_install(&installer, &names))
        .await
        .expect("Documents extensions");
    assert!(installed.post_commit.is_clean());
    assert!(
        installed.data_notices.is_empty(),
        "{:?}",
        installed.data_notices
    );
    check_installed_views(&db, &installed.orm).await;
    let mut tx = installed
        .orm
        .begin(SUPERUSER_ID)
        .await
        .expect("transaction");
    let company: i64 = tx
        .query("SELECT id FROM res_company ORDER BY id LIMIT 1", &[])
        .await
        .expect("company")[0]
        .get(0);
    let make = |name: &str| {
        RawVals::new()
            .set_cell("name", Cell::Str(name.into()))
            .set_cell("company_id", Cell::Id(company))
    };
    let folders = tx.env().records("documents.folder").expect("folders");
    let folder = folders
        .create(&mut tx, vec![make("Shared")])
        .await
        .expect("shared folder")
        .ensure_one()
        .expect("one")
        .int()
        .expect("id");
    let projects = tx.env().records("project.project").expect("projects");
    let project = projects
        .create(&mut tx, vec![make("Client implementation")])
        .await
        .expect("project")
        .ensure_one()
        .expect("one")
        .int()
        .expect("id");
    let documents = tx.env().records("documents.document").expect("documents");
    let file = documents
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("Brief".into()))
                    .set_cell("folder_id", Cell::Id(folder))
                    .set_cell("source_project_id", Cell::Id(project)),
            ],
        )
        .await
        .expect("business file");
    assert!(
        file.write(
            &mut tx,
            RawVals::new().set_cell("source_project_id", Cell::Null)
        )
        .await
        .is_err()
    );
    let employee = tx
        .env()
        .records("hr.employee")
        .expect("employees")
        .create(&mut tx, vec![make("Employee")])
        .await
        .expect("employee")
        .ensure_one()
        .expect("one")
        .int()
        .expect("id");
    assert!(
        file.write(
            &mut tx,
            RawVals::new().set_cell("source_employee_id", Cell::Id(employee))
        )
        .await
        .is_err(),
        "employee records require confidential folders"
    );
    let document = installed
        .orm
        .registry()
        .model("documents.document")
        .expect("document registry");
    for field in [
        "source_employee_id",
        "source_project_id",
        "source_task_id",
        "signing_link_ids",
    ] {
        assert!(document.field(field).is_some(), "{field}");
    }
    tx.rollback().await.expect("finish");
    drop(tx);
    drop(installed);
    drop(initialized);
    drop(system);
    db.cleanup().await.expect("cleanup isolated database");
}
