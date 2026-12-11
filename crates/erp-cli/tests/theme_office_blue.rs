//! Real addon installation, centralized theme settings, authorization, uninstall reset and tenant-local CSS publication.
#![allow(
    clippy::unwrap_used,
    reason = "integration-test helpers deliberately fail on unexpected fixture errors, matching the repository's test-only panic policy"
)]
use erp_addon_base::ir_config_setting::describe;
use erp_addon_base::themes::{ThemeCatalog, activate_theme, list_themes};
use erp_fields::{Cell, RecId};
use erp_modules::{AddonIndex, InitOptions, ModuleName, ModuleSystem};
use erp_orm::{Command, Context, Orm, RawVals, SUPERUSER_ID};
use erp_sdk::theme::{ACTIVE_THEME_SETTING_KEY, DEFAULT_THEME_ID};
use erp_sdk::views::wire::SettingsScope;
use std::{path::Path, sync::Arc};

const CSS: &str = "/theme_office_blue/static/src/theme.css";

fn system(db: &erp_testkit::TestDb) -> ModuleSystem {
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
    let options = erp_addon_web::assets::assembly::AssemblyOptions::new(
        "theme-test",
        erp_cli::ui_assets::RUNTIME_ABI,
        "en_US",
        "main",
        erp_sdk::ui_compiler::CompileOptions::new(erp_sdk::ui_compiler::BuildMode::Prod),
    )
    .unwrap();
    ModuleSystem::builder(db.pool().clone(), index)
        .native_artifact_identities(identities)
        .code([
            &erp_addon_base::ADDON,
            &erp_addon_web::ADDON,
            &erp_addon_theme_office_blue::ADDON,
        ])
        .lifecycle_hook(Arc::new(erp_cli::ui_assets::AssetLifecycle::new(options)))
        .build()
        .unwrap()
}

async fn assert_css(orm: &Orm, installed: bool) {
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let bundle = erp_addon_web::assets::store::current(
        &mut tx,
        "en_US",
        "main",
        erp_cli::ui_assets::RUNTIME_ABI,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(bundle.static_files().contains_key(CSS), installed);
    if installed {
        let url = &bundle.static_files()[CSS];
        assert!(url.starts_with("/erp/assets/"));
        assert!(url.ends_with(".css"));
        assert!(bundle.blobs().iter().any(|blob| blob.bytes()
            == include_bytes!("../../../addons/theme_office_blue/static/src/theme.css")));
    }
    tx.rollback().await.unwrap();
}

async fn catalog(orm: &Orm) -> ThemeCatalog {
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let env = tx.env();
    let result = list_themes(&env, &mut tx).await.unwrap();
    tx.rollback().await.unwrap();
    result
}

#[test]
fn install_select_isolate_and_uninstall_real_theme() {
    // Same native install/RPC chain stack requirement as human_base_bootstrap.rs.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(theme_lifecycle());
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn theme_lifecycle() {
    let a = erp_testkit::TestDb::create().await.unwrap();
    let b = erp_testkit::TestDb::create().await.unwrap();
    let sa = system(&a);
    let sb = system(&b);
    let initial = sa.initialize(InitOptions::new()).await.unwrap();
    let other = sb.initialize(InitOptions::new()).await.unwrap();
    assert_css(&initial.orm, false).await;
    assert_css(&other.orm, false).await;

    // Before installing theme_office_blue, Default is active and activating office-blue is refused.
    let initial_cat = catalog(&initial.orm).await;
    assert_eq!(initial_cat.active_theme, DEFAULT_THEME_ID);
    {
        let mut tx = initial.orm.begin(SUPERUSER_ID).await.unwrap();
        let env = tx.env();
        let err = activate_theme(&env, &mut tx, "office-blue", initial_cat.revision.clone())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), erp_fields::ErrorKind::Validation);
        tx.rollback().await.unwrap();
    }

    // Install theme_office_blue in database A only.
    let installed = sa
        .button_immediate_install(
            &sa.system_env(Context::new()),
            &[ModuleName::new("theme_office_blue").unwrap()],
        )
        .await
        .unwrap();
    assert_css(&installed.orm, true).await;
    assert_css(&other.orm, false).await;

    // No per-theme Settings tab or theme_office_blue.appearance setting is created;
    // web.active_theme lives under General Settings (app="base", block="Themes").
    {
        let mut tx = installed.orm.begin(SUPERUSER_ID).await.unwrap();
        let env = tx.env();
        let desc = describe(&env, &mut tx, SettingsScope::Global {})
            .await
            .unwrap();
        assert!(
            !desc
                .declarations
                .iter()
                .any(|d| d.app == "theme_office_blue")
        );
        let active_decl = desc
            .declarations
            .iter()
            .find(|d| d.key == ACTIVE_THEME_SETTING_KEY)
            .unwrap();
        assert_eq!(active_decl.app, "base");
        assert_eq!(active_decl.block, "Themes");
        tx.rollback().await.unwrap();
    }

    let before_activate = catalog(&installed.orm).await;
    assert_eq!(before_activate.active_theme, DEFAULT_THEME_ID);
    assert!(
        before_activate
            .themes
            .iter()
            .any(|t| t.id == "office-blue" && t.state == "installed")
    );

    // Activate office-blue atomically via erp_activate_theme.
    {
        let mut tx = installed.orm.begin(SUPERUSER_ID).await.unwrap();
        let env = tx.env();
        let updated = activate_theme(&env, &mut tx, "office-blue", before_activate.revision)
            .await
            .unwrap();
        assert_eq!(updated.active_theme, "office-blue");
        assert!(
            updated
                .themes
                .iter()
                .any(|t| t.id == "office-blue" && t.state == "active")
        );
        assert!(
            updated
                .themes
                .iter()
                .any(|t| t.id == DEFAULT_THEME_ID && t.state == "installed")
        );
        tx.commit().await.unwrap();
    }

    // Verify audit log records web.active_theme.
    {
        let mut audit_tx = installed.orm.begin(SUPERUSER_ID).await.unwrap();
        let audit = audit_tx
            .query(
                "SELECT setting_key, new_value, revision FROM ir_config_setting_audit WHERE setting_key=$1",
                &[&ACTIVE_THEME_SETTING_KEY],
            )
            .await
            .unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].get::<_, String>(0), ACTIVE_THEME_SETTING_KEY);
        assert_eq!(audit[0].get::<_, String>(1), "\"office-blue\"");
        assert_eq!(audit[0].get::<_, String>(2), "1");
        audit_tx.rollback().await.unwrap();
    }

    // Reload preserves selection in A while database B stays isolated on default.
    let loaded = sa.load().await.unwrap();
    assert_eq!(catalog(&loaded.orm).await.active_theme, "office-blue");
    assert_eq!(catalog(&other.orm).await.active_theme, DEFAULT_THEME_ID);

    let other_installed = sb
        .button_immediate_install(
            &sb.system_env(Context::new()),
            &[ModuleName::new("theme_office_blue").unwrap()],
        )
        .await
        .unwrap();
    assert_css(&other_installed.orm, true).await;
    assert_eq!(
        catalog(&other_installed.orm).await.active_theme,
        DEFAULT_THEME_ID
    );
    assert_eq!(catalog(&installed.orm).await.active_theme, "office-blue");

    assert_internal_reader_cannot_save(&installed.orm, &a).await;

    // Uninstalling the active theme addon automatically resets web.active_theme back to "default".
    let uninstalled = sa
        .button_immediate_uninstall(
            &sa.system_env(Context::new()),
            &[ModuleName::new("theme_office_blue").unwrap()],
        )
        .await
        .unwrap();
    assert_css(&uninstalled.orm, false).await;
    let after_uninstall = catalog(&uninstalled.orm).await;
    assert_eq!(after_uninstall.active_theme, DEFAULT_THEME_ID);
    assert!(
        !after_uninstall
            .themes
            .iter()
            .any(|t| t.id == "office-blue" && t.state != "available")
    );

    a.cleanup().await.unwrap();
    b.cleanup().await.unwrap();
}

async fn assert_internal_reader_cannot_save(installed: &Orm, db: &erp_testkit::TestDb) {
    let mut tx = erp_testkit::begin_audited_fixture(installed, SUPERUSER_ID)
        .await
        .unwrap();
    let group: i64 = tx
        .query(
            "SELECT res_id::int8 FROM ir_model_data WHERE module='base' AND name='group_user'",
            &[],
        )
        .await
        .unwrap()[0]
        .get(0);
    let company: i64 = tx
        .query(
            "SELECT res_id::int8 FROM ir_model_data WHERE module='base' AND name='main_company'",
            &[],
        )
        .await
        .unwrap()[0]
        .get(0);
    let admin_group: i64 = tx
        .query(
            "SELECT res_id::int8 FROM ir_model_data WHERE module='base' AND name='group_system'",
            &[],
        )
        .await
        .unwrap()[0]
        .get(0);
    let administrators = tx
        .env()
        .records("res.users")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("Theme administrator".into()))
                    .set_cell("login", Cell::Str("theme-administrator".into()))
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell("lang", Cell::Str("en_US".into()))
                    .set_cell("tz", Cell::Str("UTC".into()))
                    .set_commands(
                        "company_ids",
                        [Command::set([RecId::from_real(company).unwrap()])],
                    )
                    .set_commands(
                        "group_ids",
                        [Command::set([RecId::from_real(admin_group).unwrap()])],
                    ),
            ],
        )
        .await
        .unwrap();
    let users = tx
        .env()
        .records("res.users")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("Theme reader".into()))
                    .set_cell("login", Cell::Str("theme-reader".into()))
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell("lang", Cell::Str("en_US".into()))
                    .set_cell("tz", Cell::Str("UTC".into()))
                    .set_commands(
                        "company_ids",
                        [Command::set([RecId::from_real(company).unwrap()])],
                    )
                    .set_commands(
                        "group_ids",
                        [Command::set([RecId::from_real(group).unwrap()])],
                    ),
            ],
        )
        .await
        .unwrap();
    let uid = users.ids()[0];
    let admin_uid = administrators.ids()[0];
    tx.commit().await.unwrap();
    drop(tx);
    let policy = erp_security::source::PolicySource::build(
        Arc::clone(installed.registry()),
        db.pool().clone(),
    )
    .await
    .unwrap();
    let provider: Arc<dyn erp_orm::PolicyProvider> = Arc::new(policy);
    let orm = Orm::builder(Arc::clone(installed.registry()), db.pool().clone())
        .resolver(erp_security::resolver::Resolver::for_registry(installed.registry()).unwrap())
        .policy(provider)
        .impls(erp_modules::base_models::IMPLS.iter().copied())
        .constraints(erp_modules::base_models::CONSTRAINTS.iter().copied())
        .build()
        .unwrap();

    // Admin can list (can_manage = true) and activate theme.
    let mut admin_tx = orm
        .begin(erp_orm::UserId::new(admin_uid).unwrap())
        .await
        .unwrap();
    let admin_env = admin_tx.env();
    let current = list_themes(&admin_env, &mut admin_tx).await.unwrap();
    assert!(current.can_manage);
    let saved = activate_theme(&admin_env, &mut admin_tx, "office-blue", current.revision)
        .await
        .unwrap();
    assert_eq!(saved.active_theme, "office-blue");
    admin_tx.commit().await.unwrap();
    drop(admin_tx);

    // Internal user can list (can_manage = false) and read active theme, but activation is denied.
    let mut tx = orm.begin(erp_orm::UserId::new(uid).unwrap()).await.unwrap();
    let env = tx.env();
    let reader_cat = list_themes(&env, &mut tx).await.unwrap();
    assert!(!reader_cat.can_manage);
    assert_eq!(reader_cat.active_theme, "office-blue");
    let denied = activate_theme(&env, &mut tx, DEFAULT_THEME_ID, reader_cat.revision)
        .await
        .unwrap_err();
    assert_eq!(denied.kind(), erp_fields::ErrorKind::Access);
    tx.rollback().await.unwrap();
}
