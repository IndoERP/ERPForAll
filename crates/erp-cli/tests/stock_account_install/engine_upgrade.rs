// SPDX-License-Identifier: MIT OR Apache-2.0
//! The upgrade of a database installed at 1.10, the last version that shipped the valuation
//! engine nothing wrote to.
//!
//! The predecessor is the manifest and data files of that release with stand-ins for its native
//! side: a table per model of the engine, and a function, trigger or condition under every key
//! and name a database installed by that release records. The stand-ins do nothing; what an
//! upgrade must find and drop is their names. See `fixtures/stock_account_previous/README.md`.
use super::*;
use erp_modules::artifact_identity::ArtifactSnapshot;
use erp_registry::{FieldDecl, ModelDecl};
use erp_sdk::Transaction;
use erp_sdk::sql_objects::{
    SqlConditionDecl, SqlConditionKind, SqlEvent, SqlFunctionDecl, SqlLanguage, SqlLevel,
    SqlObjectDecl, SqlObjectManifest, SqlResult, SqlScalar, SqlTiming, SqlTriggerDecl, SqlType,
};
use std::collections::BTreeSet;

/// Addon, key, kind and physical identity of every SQL object the release recorded.
static OBJECTS: &str = include_str!("../fixtures/stock_account_previous/1.10.0/sql_objects.tsv");
/// Model and table of the engine's models.
static MODELS: &str = include_str!("../fixtures/stock_account_previous/1.10.0/models.tsv");
/// The objects of 1.10 that 1.11 still declares.
const KEPT: [&str; 4] = [
    "cost_method_default_scope",
    "fn_cost_default",
    "cost_default_insert",
    "cost_default_update",
];
static NAME: [FieldDecl; 1] = [FieldDecl::char("name")];
static ADMIT_ARGS: [SqlType; 3] = [
    SqlType::Scalar(SqlScalar::BigInt),
    SqlType::Scalar(SqlScalar::BigInt),
    SqlType::Scalar(SqlScalar::Integer),
];

fn recorded() -> Vec<[&'static str; 4]> {
    OBJECTS
        .lines()
        .map(|line| {
            let mut cells = line.split('\t');
            std::array::from_fn(|_| cells.next().unwrap())
        })
        .collect()
}
fn models() -> Vec<(&'static str, &'static str)> {
    MODELS
        .lines()
        .map(|line| line.split_once('\t').unwrap())
        .collect()
}
fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn old_models() -> Vec<&'static ModelDecl> {
    models()
        .into_iter()
        .map(|(model, table)| {
            let decl = ModelDecl::new("stock_account", model)
                .description("Stand-in of a 1.10 valuation model")
                .table(table)
                .fields(&NAME);
            // the one sequence of the engine that was not a table's own
            leak(if table == "stk_value_source" {
                decl.id_sequence("stk_value_source_seq")
            } else {
                decl
            })
        })
        .collect()
}

/// The model of `table`: one of the engine's, or one of the four tables that stay.
fn model_of(table: &str) -> &'static str {
    match table {
        "ir_default" => "ir.default",
        "product_category" => "product.category",
        "product_template" => "product.template",
        "product_product" => "product.product",
        _ => models().into_iter().find(|(_, t)| *t == table).unwrap().0,
    }
}

/// A stand-in for every recorded object that the current code does not declare.
fn old_objects() -> Vec<&'static SqlObjectDecl> {
    recorded()
        .into_iter()
        .filter(|[addon, key, ..]| *addon != "stock_account" || !KEPT.contains(key))
        .map(|[addon, key, kind, identity]| {
            // the quoted names of the physical identity
            let names: Vec<&'static str> = identity.split('"').skip(1).step_by(2).collect();
            leak(match kind {
                "condition" => SqlObjectDecl::condition(
                    addon,
                    key,
                    SqlConditionDecl::new(identity.split(' ').nth(1).unwrap(), names[0], "Gone.")
                        .kind(SqlConditionKind::Validation),
                ),
                "function" if addon == "valuation" => SqlObjectDecl::function(
                    addon,
                    key,
                    SqlFunctionDecl::new(
                        names[1],
                        SqlLanguage::PlPgSql,
                        SqlResult::Void,
                        "BEGIN RETURN; END",
                    )
                    .args(&ADMIT_ARGS),
                ),
                "function" => SqlObjectDecl::function(
                    addon,
                    key,
                    SqlFunctionDecl::new(
                        names[1],
                        SqlLanguage::PlPgSql,
                        SqlResult::Trigger,
                        "BEGIN RETURN NULL; END",
                    ),
                ),
                "trigger" => {
                    let on = |timing, events: &'static [SqlEvent]| {
                        SqlTriggerDecl::new(
                            names[0],
                            model_of(names[1]),
                            ("stock_account", "fn_history"),
                            timing,
                            events,
                            SqlLevel::Statement,
                        )
                    };
                    let decl = match key.rsplit('_').next().unwrap() {
                        "truncate" => on(SqlTiming::Before, &[SqlEvent::Truncate]),
                        "update" => on(SqlTiming::After, &[SqlEvent::Update])
                            .old_table("old_rows")
                            .new_table("new_rows"),
                        "delete" => on(SqlTiming::After, &[SqlEvent::Delete]).old_table("old_rows"),
                        event => panic!("trigger {key}: no stand-in for {event}"),
                    };
                    SqlObjectDecl::trigger(addon, key, decl)
                }
                kind => panic!("{addon}/{key}: no stand-in for a {kind}"),
            })
        })
        .collect()
}

fn old_manifests() -> [&'static SqlObjectManifest; 2] {
    ["stock_account", "valuation"].map(|addon| {
        let keys: Vec<&'static str> = recorded()
            .into_iter()
            .filter(|[owner, ..]| *owner == addon)
            .map(|[_, key, ..]| key)
            .collect();
        leak(SqlObjectManifest::new(addon, keys.leak()))
    })
}

/// The current addons with `stock_account` 1.10.0 and the manifest of `valuation` 1.6.2 in place.
fn predecessor_addons() -> tempfile::TempDir {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stock_account_previous/1.10.0");
    let staged = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(addons()).unwrap() {
        let entry = entry.unwrap();
        if !entry.path().join("manifest.toml").is_file() {
            continue;
        }
        let name = entry.file_name().into_string().unwrap();
        let source = if name == "stock_account" {
            fixture.join("stock_account")
        } else {
            entry.path()
        };
        for (file, bytes) in ArtifactSnapshot::capture(&name, &source).unwrap().files() {
            let path = staged.path().join(&name).join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }
    std::fs::copy(
        fixture.join("valuation/manifest.toml"),
        staged.path().join("valuation/manifest.toml"),
    )
    .unwrap();
    staged
}

fn old_system(db: &TestDb, addons: &Path) -> ModuleSystem {
    builder(db, addons)
        .code([&erp_addon_valuation::ADDON])
        .decls(old_models())
        .with_sql_objects(old_objects())
        .require_sql_objects(old_manifests())
        .build()
        .unwrap()
}

fn current_system(db: &TestDb, previous: Option<BTreeMap<ModuleName, String>>) -> ModuleSystem {
    let builder = builder(db, &addons())
        .code([&erp_addon_valuation::ADDON])
        .require_sql_objects([
            &erp_addon_stock_account::history_guards::MANIFEST,
            &erp_addon_valuation::MANIFEST,
        ]);
    match previous {
        Some(previous) => builder.identity_previous(previous),
        None => builder,
    }
    .build()
    .unwrap()
}

/// What the database still holds of that engine: relations, functions, triggers, models and
/// provenance. The default costing method rule is the part that stays.
pub(super) async fn engine_leftovers(tx: &mut Transaction) -> Vec<String> {
    tx.query(
        r"SELECT 'relation ' || relname FROM pg_class WHERE relnamespace = 'public'::regnamespace
            AND (relname LIKE 'stk\_%' OR relname LIKE 'stock\_cost\_book%')
        UNION ALL SELECT 'function ' || proname FROM pg_proc
            WHERE pronamespace = 'public'::regnamespace AND proname LIKE 'stk\_%'
            AND proname <> 'stk_val_fn_cost_default'
        UNION ALL SELECT 'trigger ' || tgname FROM pg_trigger WHERE NOT tgisinternal
            AND tgname LIKE 'stk\_%'
            AND tgname NOT IN ('stk_val_cost_default_insert', 'stk_val_cost_default_update')
        UNION ALL SELECT 'model ' || model FROM ir_model
            WHERE model = 'stock.cost.book' OR (model LIKE 'stock.valuation.%'
                AND model <> 'stock.valuation.adjustment.lines')
        UNION ALL SELECT 'external id ' || module || '.' || name FROM ir_model_data
            WHERE model = 'stock.cost.book' OR (model LIKE 'stock.valuation.%'
                AND model <> 'stock.valuation.adjustment.lines')
        UNION ALL SELECT 'object ' || addon || '/' || key FROM erp_schema_sql_object
            WHERE addon IN ('stock_account', 'valuation') AND key NOT IN
                ('cost_method_default_scope', 'fn_cost_default', 'cost_default_insert',
                 'cost_default_update')
        UNION ALL SELECT 'generated ' || table_name || '.' || column_name
            FROM erp_schema_generated
            WHERE table_name LIKE 'stk\_%' OR table_name = 'stock_cost_book'
        UNION ALL SELECT 'parameter ' || key FROM ir_config_parameter
            WHERE key = 'valuation.admission_lock_timeout_ms'
        ORDER BY 1",
        &[],
    )
    .await
    .unwrap()
    .iter()
    .map(|row| row.get(0))
    .collect()
}

/// What an install leaves in the database, by name: relations, functions, triggers, SQL object
/// provenance, models, fields, selection values, external ids, parameters and module versions.
async fn shape(orm: &Orm) -> BTreeSet<String> {
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let rows = tx
        .query(
            "SELECT 'relation ' || relkind::text || ' ' || relname FROM pg_class
                WHERE relnamespace = 'public'::regnamespace
            UNION ALL SELECT 'function ' || proname || '(' ||
                    pg_get_function_identity_arguments(oid) || ')' FROM pg_proc
                WHERE pronamespace = 'public'::regnamespace
            UNION ALL SELECT 'trigger ' || tgname || ' on ' || tgrelid::regclass::text
                FROM pg_trigger WHERE NOT tgisinternal
            UNION ALL SELECT 'object ' || addon || '/' || key || ' ' || kind::text || ' ' ||
                    physical_identity FROM erp_schema_sql_object
            UNION ALL SELECT 'model ' || model FROM ir_model
            UNION ALL SELECT 'field ' || model || '.' || name FROM ir_model_fields
            UNION ALL SELECT 'selection ' || f.model || '.' || f.name || ' ' || s.value
                FROM ir_model_fields_selection s JOIN ir_model_fields f ON f.id = s.field_id
            UNION ALL SELECT 'external id ' || module || '.' || name || ' ' || model
                FROM ir_model_data
            UNION ALL SELECT 'parameter ' || key FROM ir_config_parameter
            UNION ALL SELECT 'module ' || name || ' ' || state::text || ' ' ||
                    coalesce(latest_version, '') FROM ir_module_module",
            &[],
        )
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    rows.iter().map(|row| row.get(0)).collect()
}

#[test]
fn upgrade_from_1_10_drops_the_valuation_engine_like_a_fresh_install() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(upgrade());
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn upgrade() {
    let modules = ["stock_account", "valuation"].map(|name| ModuleName::new(name).unwrap());
    let db = TestDb::create().await.unwrap();
    let staged = predecessor_addons();
    let staged = staged.path().canonicalize().unwrap();
    let old = old_system(&db, &staged);
    let init = Box::pin(old.initialize(InitOptions::new().with_skip_auto_install(true)))
        .await
        .unwrap();
    let installed = Box::pin(
        old.button_immediate_install(&init.orm.env(SUPERUSER_ID, Context::new()), &modules),
    )
    .await
    .unwrap();
    assert!(installed.post_commit.is_clean());

    let mut tx = installed.orm.begin(SUPERUSER_ID).await.unwrap();
    // the stand-ins record what a database installed by the release records
    let mut stored: Vec<[String; 4]> = tx
        .query(
            "SELECT addon, key, kind::text, physical_identity FROM erp_schema_sql_object
             WHERE addon IN ('stock_account', 'valuation')",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| std::array::from_fn(|column| row.get(column)))
        .collect();
    stored.sort();
    let mut expected: Vec<[String; 4]> = recorded()
        .into_iter()
        .map(|object| object.map(str::to_owned))
        .collect();
    expected.sort();
    assert_eq!(stored, expected);
    let before = engine_leftovers(&mut tx).await;
    for present in [
        "relation stk_value_source_seq",
        "relation stock_cost_book",
        "function stk_admit_receipt_control",
        "trigger stk_val_cost_default_delete",
        "model stock.valuation.control",
    ] {
        assert!(before.iter().any(|left| left == present), "{present}");
    }
    tx.batch(
        "INSERT INTO stk_cost_control (name) VALUES ('lost with the table');
         INSERT INTO stock_cost_book (name) VALUES ('first'), ('second');
         INSERT INTO ir_model_data (module, name, model, res_id, noupdate)
             SELECT 'stock_account', 'book_first', 'stock.cost.book', id, true
             FROM stock_cost_book WHERE name = 'first';
         INSERT INTO ir_config_parameter (key, value)
             VALUES ('valuation.admission_lock_timeout_ms', '5000')",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    drop(tx);

    let current = current_system(&db, Some(identities(&staged)));
    let upgraded =
        Box::pin(current.button_immediate_upgrade(&current.system_env(Context::new()), &modules))
            .await
            .unwrap();
    assert!(upgraded.post_commit.is_clean());
    // every table of the engine is reported with the rows that went with it
    let mut lost = upgraded.retired_tables.clone();
    lost.sort();
    let mut tables: Vec<(String, i64)> = models()
        .into_iter()
        .map(|(_, table)| {
            let rows = match table {
                "stk_cost_control" => 1,
                "stock_cost_book" => 2,
                _ => 0,
            };
            (table.to_owned(), rows)
        })
        .collect();
    tables.sort();
    assert_eq!(lost, tables);
    let mut tx = upgraded.orm.begin(SUPERUSER_ID).await.unwrap();
    assert_eq!(engine_leftovers(&mut tx).await, Vec::<String>::new());
    let company: i64 = tx
        .query("SELECT id FROM res_company ORDER BY id LIMIT 1", &[])
        .await
        .unwrap()[0]
        .get(0);
    // every costing method is still offered: the engine went, the choice of FIFO did not
    let fifo = Cell::Str("fifo".into());
    for (model, field) in [
        ("res.company", "cost_method"),
        ("product.category", "property_cost_method"),
        ("product.template", "cost_method"),
    ] {
        let spec = upgraded.orm.registry().model(model).unwrap();
        let erp_sdk::FieldType::Selection {
            values: Some(methods),
            ..
        } = &spec.field(field).unwrap().ty
        else {
            panic!("{model}.{field} is not a selection")
        };
        for method in ["standard", "average", "fifo"] {
            assert!(
                methods.iter().any(|(key, _)| key == method),
                "{model}.{field} lost {method}"
            );
        }
        let reflected = tx
            .query(
                "SELECT count(*) FROM ir_model_fields_selection s JOIN ir_model_fields f \
                 ON f.id = s.field_id WHERE f.model = $1 AND f.name = $2 AND s.value = 'fifo'",
                &[&model, &field],
            )
            .await
            .unwrap()[0]
            .get::<_, i64>(0);
        assert_eq!(reflected, 1, "{model}.{field}");
    }
    let main = tx
        .env()
        .records("res.company")
        .unwrap()
        .browse([company])
        .unwrap();
    main.write(
        &mut tx,
        RawVals::new().set_cell("cost_method", fifo.clone()),
    )
    .await
    .unwrap();
    assert_eq!(main.cell(&mut tx, "cost_method").await.unwrap(), fifo);
    cost_policy::default_scope_is_guarded(&mut tx, company).await;
    tx.rollback().await.unwrap();
    drop(tx);

    let fresh_db = TestDb::create().await.unwrap();
    let fresh = current_system(&fresh_db, None);
    let init = Box::pin(fresh.initialize(InitOptions::new().with_skip_auto_install(true)))
        .await
        .unwrap();
    let fresh_install = Box::pin(
        fresh.button_immediate_install(&init.orm.env(SUPERUSER_ID, Context::new()), &modules),
    )
    .await
    .unwrap();
    let after = shape(&upgraded.orm).await;
    let fresh_shape = shape(&fresh_install.orm).await;
    let differing: Vec<_> = after.symmetric_difference(&fresh_shape).collect();
    assert!(
        differing.is_empty(),
        "an upgrade and a fresh install differ in {differing:#?}"
    );
    fresh_db.cleanup().await.unwrap();

    // a second upgrade finds nothing to do
    let repeated =
        Box::pin(current.button_immediate_upgrade(&current.system_env(Context::new()), &modules))
            .await
            .unwrap();
    assert!(repeated.retired_tables.is_empty());
    let again = shape(&repeated.orm).await;
    let differing: Vec<_> = again.symmetric_difference(&after).collect();
    assert!(
        differing.is_empty(),
        "a second upgrade changed {differing:#?}"
    );

    // and the Stock Report answers as it does after a fresh install
    let (company, product, stock_manager, stock_user) = actors(&repeated.orm).await;
    let runtime = runtime(&repeated.orm, &db).await;
    verify_valuation_report(
        &repeated.orm,
        &runtime,
        company,
        product,
        stock_manager,
        stock_user,
    )
    .await;
    db.cleanup().await.unwrap();
}
