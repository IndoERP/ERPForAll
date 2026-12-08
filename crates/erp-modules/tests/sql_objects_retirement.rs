// SPDX-License-Identifier: MIT OR Apache-2.0
//! SQL objects and models an addon retired, through a real module upgrade.
//! Synthetic addons/models have no default data; each test owns its database.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]
mod common;
use common::*;
use erp_modules::{
    InitOptions,
    error::{Error, ModuleStep},
    system::{ModuleSystem, ModuleSystemBuilder},
};
use erp_orm::Orm;
use erp_registry::{
    AddonDescriptor, SqlDep, SqlEvent, SqlFunctionDecl, SqlLanguage, SqlLevel, SqlObjectDecl,
    SqlObjectManifest, SqlResult, SqlScalar, SqlTiming, SqlTriggerDecl,
};
use erp_testkit::TestDb;

static A: AddonDescriptor = AddonDescriptor {
    name: "sq_a",
    depends: &["base"],
    exact_only: false,
};
/// The first version: a guard that stays, and one on a model the next version gives up, which
/// also fires on the table that stays.
static V1: SqlObjectManifest = SqlObjectManifest::new(
    "sq_a",
    &[
        "fn_keep",
        "trg_keep",
        "fn_gone",
        "trg_gone",
        "trg_gone_item",
    ],
);
static V2: SqlObjectManifest = SqlObjectManifest::new("sq_a", &["fn_keep", "trg_keep"])
    .retired(&["fn_gone", "trg_gone", "trg_gone_item"])
    .retired_models(&[("sq_a.old", "sq_a_old")]);

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}
fn fixture() -> Addons {
    let addons = Addons::new();
    addons.add("sq_a", "name='SQL A'\ndepends=['base']\n");
    addons
}
fn module_builder(db: &TestDb, addons: &Addons) -> ModuleSystemBuilder {
    builder(db, addons).code([&A])
}
fn function(
    key: &'static str,
    name: &'static str,
    deps: &'static [SqlDep],
) -> &'static SqlObjectDecl {
    let body = "BEGIN RETURN NEW; END";
    leak(SqlObjectDecl::function(
        "sq_a",
        key,
        SqlFunctionDecl::new(name, SqlLanguage::PlPgSql, SqlResult::Trigger, body).deps(deps),
    ))
}
/// A BEFORE INSERT row trigger named after its key.
fn trigger(
    key: &'static str,
    model: &'static str,
    function: &'static str,
) -> &'static SqlObjectDecl {
    leak(SqlObjectDecl::trigger(
        "sq_a",
        key,
        SqlTriggerDecl::new(
            key,
            model,
            ("sq_a", function),
            SqlTiming::Before,
            &[SqlEvent::Insert],
            SqlLevel::Row,
        ),
    ))
}
fn kept() -> Vec<&'static SqlObjectDecl> {
    vec![
        function("fn_keep", "sq_a_keep", &[SqlDep::Model("sq_a.item")]),
        trigger("trg_keep", "sq_a.item", "fn_keep"),
    ]
}
fn v1(db: &TestDb, addons: &Addons) -> ModuleSystem {
    let mut objects = kept();
    objects.extend([
        function(
            "fn_gone",
            "sq_a_gone",
            &[SqlDep::Model("sq_a.old"), SqlDep::Model("sq_a.item")],
        ),
        trigger("trg_gone", "sq_a.old", "fn_gone"),
        trigger("trg_gone_item", "sq_a.item", "fn_gone"),
    ]);
    module_builder(db, addons)
        .decls([model("sq_a", "sq_a.item"), model("sq_a", "sq_a.old")])
        .require_sql_objects([&V1])
        .with_sql_objects(objects)
        .build()
        .unwrap()
}
fn v2(db: &TestDb, addons: &Addons) -> ModuleSystem {
    module_builder(db, addons)
        .decls([model("sq_a", "sq_a.item")])
        .require_sql_objects([&V2])
        .with_sql_objects(kept())
        .build()
        .unwrap()
}
async fn install(system: &ModuleSystem) -> Orm {
    let root = system
        .initialize(InitOptions::new().with_skip_auto_install(true))
        .await
        .unwrap()
        .orm;
    system
        .button_immediate_install(&su(&root), &[n("sq_a")])
        .await
        .unwrap()
        .orm
}
/// What the addon left in the database: relations, functions, triggers and provenance.
async fn shape(orm: &Orm) -> Vec<Vec<Option<String>>> {
    rows(
        orm,
        "SELECT 'relation', relname::text FROM pg_class WHERE relnamespace = 'public'::regnamespace \
         UNION ALL SELECT 'function', proname::text FROM pg_proc WHERE pronamespace = \
         'public'::regnamespace UNION ALL SELECT 'trigger', tgname::text FROM pg_trigger WHERE \
         NOT tgisinternal UNION ALL SELECT 'object', addon || '/' || key FROM \
         erp_schema_sql_object ORDER BY 1, 2",
    )
    .await
}

#[tokio::test]
async fn upgrade_drops_retired_objects_and_tables_like_a_fresh_install() {
    let db = TestDb::create().await.unwrap();
    let addons = fixture();
    let installed = install(&v1(&db, &addons)).await;
    exec(
        &installed,
        "INSERT INTO sq_a_old (name) VALUES ('lost with the table')",
    )
    .await;
    let old = shape(&installed).await;
    for gone in ["sq_a_old", "sq_a_gone", "trg_gone", "trg_gone_item"] {
        assert!(old.iter().any(|r| r[1].as_deref() == Some(gone)), "{gone}");
    }

    let second = v2(&db, &addons);
    let outcome = second
        .button_immediate_upgrade(&second.system_env(erp_orm::Context::new()), &[n("sq_a")])
        .await
        .unwrap();
    // what was lost is reported with the outcome
    assert_eq!(outcome.retired_tables, [("sq_a_old".to_owned(), 1)]);
    let upgraded = outcome.orm;
    assert_eq!(state(&upgraded, "sq_a").await, "installed");
    assert!(!table_exists(&upgraded, "sq_a_old").await);
    assert!(table_exists(&upgraded, "sq_a_item").await);
    // nothing in the database still names what was retired
    for (table, content) in snapshot(&upgraded).await {
        for gone in ["sq_a_old", "sq_a.old", "sq_a_gone", "trg_gone"] {
            assert!(
                !content.contains(gone),
                "{table} still names {gone}: {content}"
            );
        }
    }
    let fresh_db = TestDb::create().await.unwrap();
    let fresh = install(&v2(&fresh_db, &addons)).await;
    let after = shape(&upgraded).await;
    assert_eq!(after, shape(&fresh).await);

    // a second upgrade finds nothing to do
    let repeated = second
        .button_immediate_upgrade(&su(&upgraded), &[n("sq_a")])
        .await
        .unwrap();
    assert!(repeated.retired_tables.is_empty());
    assert_eq!(shape(&repeated.orm).await, after);
    fresh_db.cleanup().await.unwrap();
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_table_something_still_references_stops_the_upgrade() {
    let db = TestDb::create().await.unwrap();
    let addons = fixture();
    let installed = install(&v1(&db, &addons)).await;
    exec(
        &installed,
        "INSERT INTO sq_a_old (name) VALUES ('kept'); \
         CREATE TABLE sq_keeps_old (old_id bigint REFERENCES sq_a_old (id))",
    )
    .await;
    let before = snapshot(&installed).await;

    let second = v2(&db, &addons);
    let err = second
        .button_immediate_upgrade(&second.system_env(erp_orm::Context::new()), &[n("sq_a")])
        .await
        .unwrap_err();
    let (module, step, _, source) = step_failed(&err);
    assert_eq!((module, step), ("sq_a", ModuleStep::Schema));
    assert!(
        matches!(source, Error::SchemaDropBlocked { modules, detail, .. }
            if *modules == vec![n("sq_a")] && detail.contains("sq_keeps_old")),
        "{source:?}"
    );
    // the whole upgrade rolled back: the retired trigger and function are still there too
    assert_eq!(snapshot(&installed).await, before);
    assert!(
        shape(&installed)
            .await
            .iter()
            .any(|r| r[1].as_deref() == Some("sq_a_gone"))
    );
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn an_addon_left_without_objects_or_models_retires_what_it_had() {
    static ONLY: SqlObjectManifest = SqlObjectManifest::new("sq_a", &["fn_only"]);
    static NONE: SqlObjectManifest = SqlObjectManifest::new("sq_a", &[]).retired(&["fn_only"]);
    let db = TestDb::create().await.unwrap();
    let addons = fixture();
    let first = module_builder(&db, &addons)
        .require_sql_objects([&ONLY])
        .with_sql_objects([leak(SqlObjectDecl::function(
            "sq_a",
            "fn_only",
            SqlFunctionDecl::new(
                "sq_a_only",
                SqlLanguage::PlPgSql,
                SqlResult::Scalar(SqlScalar::Text),
                "BEGIN RETURN 'v1'; END",
            ),
        ))])
        .build()
        .unwrap();
    let installed = install(&first).await;
    assert_eq!(
        rows(&installed, "SELECT sq_a_only()").await[0][0].as_deref(),
        Some("v1")
    );
    let second = module_builder(&db, &addons)
        .require_sql_objects([&NONE])
        .build()
        .unwrap();
    let upgraded = second
        .button_immediate_upgrade(&second.system_env(erp_orm::Context::new()), &[n("sq_a")])
        .await
        .unwrap()
        .orm;
    let left = shape(&upgraded).await;
    assert!(
        !left
            .iter()
            .any(|r| { matches!(r[1].as_deref(), Some("sq_a_only" | "sq_a/fn_only")) }),
        "{left:?}"
    );
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn an_uninstall_before_the_upgrade_takes_the_retired_tables_too() {
    static MODELS: SqlObjectManifest =
        SqlObjectManifest::new("sq_a", &[]).retired_models(&[("sq_a.old", "sq_a_old")]);
    let db = TestDb::create().await.unwrap();
    let addons = fixture();
    let first = module_builder(&db, &addons)
        .decls([model("sq_a", "sq_a.item"), model("sq_a", "sq_a.old")])
        .build()
        .unwrap();
    let installed = install(&first).await;
    exec(
        &installed,
        "INSERT INTO sq_a_old (name) VALUES ('lost with the table')",
    )
    .await;
    // the build that retired the model uninstalls the addon without upgrading it first
    let second = module_builder(&db, &addons)
        .decls([model("sq_a", "sq_a.item")])
        .require_sql_objects([&MODELS])
        .build()
        .unwrap();
    let outcome = second
        .button_immediate_uninstall(&second.system_env(erp_orm::Context::new()), &[n("sq_a")])
        .await
        .unwrap();
    assert_eq!(outcome.retired_tables, [("sq_a_old".to_owned(), 1)]);
    for table in ["sq_a_old", "sq_a_item"] {
        assert!(!table_exists(&outcome.orm, table).await, "{table}");
    }
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn an_uninstall_with_retired_objects_still_installed_asks_for_the_upgrade() {
    let db = TestDb::create().await.unwrap();
    let addons = fixture();
    let installed = install(&v1(&db, &addons)).await;
    let before = snapshot(&installed).await;
    let second = v2(&db, &addons);
    let err = second
        .button_immediate_uninstall(&second.system_env(erp_orm::Context::new()), &[n("sq_a")])
        .await
        .unwrap_err();
    let said = chain(&err).join("; ");
    assert!(
        said.contains("'sq_a/fn_gone': retired by addon 'sq_a' but still installed; upgrade"),
        "{said}"
    );
    assert_eq!(snapshot(&installed).await, before);
    db.cleanup().await.unwrap();
}
