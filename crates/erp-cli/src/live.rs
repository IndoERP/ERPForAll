//! Live execution of `erp module install | upgrade | uninstall`: the operation runs through
//! [`erp_modules::ModuleSystem`] on the database named by `-d`, as the superuser, in the
//! module system's own transaction.
//!
//! A protected server configuration supplies the owner connection, addon paths and SQL roles.
//! Without it, credentials come from `DATABASE_URL` and addons from `--addons-path`. The `erp` binary
//! composes the same linked native addons as the server, with their build-generated per-addon
//! provenance. Additional data-only addons remain discoverable through the configured paths.

use std::sync::Arc;

use erp_modules::system::SchemaStepOutcome;
use erp_modules::wasm_lifecycle::{HostLoader, WasmLifecycle, WasmPackages};
use erp_modules::{AddonIndex, ModuleSystem, OperationOutcome, PostCommitFailure, PostCommitStop};
use erp_orm::{Context, SUPERUSER_ID, Signal};
use erp_wasm_host::{Limits, WasmHost};

use crate::access::{connection_config, lifecycle_pool};
use crate::args::DatabaseName;
use crate::error::{CliError, Result};
use crate::module::{ExecutionReport, LifecycleRequest, ModuleLifecycleExecutor, ModuleOperation};

/// Connections the module system may use at once: the operation's transaction, its lock
/// connection, and the post-commit phase.
const POOL_SIZE: usize = 4;

/// Default lifecycle executor for live execution: runs the operation through
/// [`erp_modules::ModuleSystem`].
///
/// Needs an owner connection and a database initialized by the module system.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultLifecycleExecutor;

impl ModuleLifecycleExecutor for DefaultLifecycleExecutor {
    fn installed_package_manifests(
        &self,
        database: &DatabaseName,
        config: Option<&erp_server::config::ServerConfig>,
    ) -> Result<Vec<Arc<erp_modules::Manifest>>> {
        let connection = match config {
            Some(config) => config.owner_connection(),
            None => connection_config(database)?,
        };
        crate::human::runtime()?.block_on(async {
            // Discovery only. Verify the stored components through the same lifecycle as the
            // executing node without binding a second settings catalogue or recovering jobs.
            let pool = lifecycle_pool(connection, POOL_SIZE)?;
            let host = WasmHost::new().map_err(|e| {
                CliError::Execution(format!("could not start the WebAssembly host: {e}"))
            })?;
            let packages =
                WasmPackages::new(Arc::new(HostLoader::new(Arc::new(host), Limits::default())));
            let system = Arc::new(
                ModuleSystem::builder(pool, AddonIndex::new(false))
                    .package_runtime(packages.clone())
                    .build()
                    .map_err(operation_error)?,
            );
            WasmLifecycle::new(system.clone(), packages)
                .admit_installed_packages()
                .await
                .map_err(operation_error)?;
            let manifests = system
                .with_index(AddonIndex::discover_all)
                .map_err(operation_error)?;
            Ok(manifests.into_values().collect())
        })
    }

    fn execute(
        &self,
        operation: ModuleOperation,
        request: &LifecycleRequest<'_>,
    ) -> Result<ExecutionReport> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| CliError::Execution(format!("could not start the async runtime: {e}")))?;
        runtime.block_on(run(operation, request))
    }
}

fn operation_error(error: erp_modules::Error) -> CliError {
    CliError::ModuleOperation(Box::new(error))
}

async fn run(
    operation: ModuleOperation,
    request: &LifecycleRequest<'_>,
) -> Result<ExecutionReport> {
    let (connection, options) = match request.config {
        Some(config) => (
            config.owner_connection(),
            crate::sql_object_publication::options(config)?,
        ),
        None => (
            connection_config(request.database)?,
            erp_orm::SchemaSyncOptions::new(),
        ),
    };
    let pool = lifecycle_pool(connection, POOL_SIZE)?;
    // Observe before source discovery/load; every live CLI operation participates in the same
    // durable registry fence as server and package operations.
    let baseline = {
        let client = pool.get().await.map_err(|error| {
            erp_fields::Error::db("could not acquire module baseline connection").with_source(error)
        })?;
        let initialized: bool = client
            .query_one(
                "SELECT to_regclass('public.ir_module_module') IS NOT NULL",
                &[],
            )
            .await
            .map_err(|error| {
                erp_fields::Error::db("could not inspect module initialization").with_source(error)
            })?
            .try_get(0)
            .map_err(|error| {
                erp_fields::Error::db("invalid module initialization state").with_source(error)
            })?;
        if !initialized {
            return Err(operation_error(
                erp_modules::Error::DatabaseNotInitialized {
                    database: request.database.as_str().to_owned(),
                },
            ));
        }
        Signal::read(&client).await?
    };
    let mut index = AddonIndex::new(true);
    for path in request.addons_path {
        index.add_dev_path(crate::identity::configured_addon_path(path)?);
    }
    // The WebAssembly packages stored in the database are loaded as the server and `erp addon`
    // load them: an installed package addon is then a known module here (its source is never on
    // the addon path), so an upgrade of a module it depends on includes it instead of refusing it
    // as unavailable.
    let host = WasmHost::new()
        .map_err(|e| CliError::Execution(format!("could not start the WebAssembly host: {e}")))?;
    let packages = WasmPackages::new(Arc::new(HostLoader::new(Arc::new(host), Limits::default())));
    let demo_pool = pool.clone();
    let builder = ModuleSystem::builder(pool, index)
        .schema_sync_options(options)
        .require_sql_objects(crate::native_addons::SQL_MANIFESTS.iter().copied())
        .require_sql_uninstall_guards(crate::native_addons::UNINSTALL_MANIFESTS.iter().copied())
        .code(crate::native_addons::descriptors()?.iter().copied())
        .not_linked(crate::native_addons::NOT_LINKED.iter().copied())
        .view_types(erp_addon_web::view_type_contributions())
        .view_types(erp_addon_web_grid::view_type_contributions())
        .view_types(erp_addon_web_gantt::view_type_contributions())
        .view_types(erp_addon_web_map::view_type_contributions())
        // Native lifecycle operations must retain and validate authentication's framework DDL
        // at this composition site, just as the serving node does.
        .require_core_tables(erp_security::auth::core_tables())
        .native_artifact_identities(crate::identity::native_artifact_identities()?)
        .package_runtime(packages.clone())
        .signal(Signal::new(baseline).with_refresh(crate::node::OwnerRefresh))
        .lifecycle_hook(Arc::new(crate::ui_assets::AssetLifecycle::new(
            crate::ui_assets::host_options()?,
        )))
        .lifecycle_hook(Arc::new(
            crate::attachment_schedules::AttachmentScheduleLifecycle,
        ));
    let builder = match request.identity_previous {
        Some(previous) => match crate::identity::previous_release_identities(previous)? {
            crate::identity::PreviousRelease::Verified(hashes) => builder.identity_previous(hashes),
            crate::identity::PreviousRelease::Legacy => builder.identity_previous_enrolled(),
        },
        None => builder,
    };
    let system = Arc::new(builder.build().map_err(operation_error)?);
    // Settings module toggles resolve against this composition's install catalogue, as when serving.
    crate::module::bind_settings_catalogue(Arc::clone(&system))?;
    let lifecycle = WasmLifecycle::new(Arc::clone(&system), packages);
    let mut caller =
        if operation == ModuleOperation::Upgrade && !has_pending_operations(&demo_pool).await? {
            // An installed addon can gain a dependency which the locked upgrade will install.
            // Its candidate code may extend that dependency, so the old installed set cannot
            // even be composed first. Admit packages and let the upgrade plan validate the
            // complete candidate graph and its previous-release identities under the lock.
            lifecycle
                .admit_installed_packages()
                .await
                .map_err(operation_error)?;
            system.system_env(Context::new())
        } else {
            // Recover scheduled work before accepting a new request. This pre-operation registry
            // omits register hooks until the final registry has loaded its new data.
            lifecycle
                .load_before_operation()
                .await
                .map_err(operation_error)?
                .orm
                .env(SUPERUSER_ID, Context::new())
        };
    let mut demo_loaded = None;
    if let Some(asked) = request.demo {
        // the database's choice is `base`'s demo flag, set when it was initialized
        let stored = base_demo(&demo_pool, request.database).await?;
        match (asked, stored) {
            // a database without demo data becomes a demo database first
            (true, false) => {
                let outcome = system.force_demo(&caller).await.map_err(operation_error)?;
                refuse_without_demo(&demo_pool, request.database, "the demo data load").await?;
                caller = outcome.orm.env(SUPERUSER_ID, Context::new());
                demo_loaded = Some(outcome);
            }
            (false, true) => {
                return Err(CliError::InvalidInput {
                    arg: "--without-demo".into(),
                    reason: format!(
                        "database {} has demo data, and demo data cannot be switched off; install without --without-demo",
                        request.database
                    ),
                });
            }
            _ => {}
        }
    }
    let outcome = match operation {
        ModuleOperation::Install => {
            system
                .button_immediate_install(&caller, request.requested)
                .await
        }
        ModuleOperation::Upgrade => {
            if request.restore_generated_restrictions {
                system
                    .button_immediate_upgrade_restoring(&caller, request.requested)
                    .await
            } else {
                system
                    .button_immediate_upgrade(&caller, request.requested)
                    .await
            }
        }
        ModuleOperation::Uninstall => {
            system
                .button_immediate_uninstall(&caller, request.requested)
                .await
        }
    }
    .map_err(operation_error)?;
    if request.demo == Some(true) {
        refuse_without_demo(&demo_pool, request.database, "the install").await?;
    }
    let mut report = report_of(&outcome);
    if let Some(loaded) = demo_loaded {
        // the demo data load committed before the install: its post-commit work is reported too
        let before = report_of(&loaded);
        report.post_commit_done += before.post_commit_done;
        report.post_commit_failed.extend(before.post_commit_failed);
        report.post_commit_stopped = report.post_commit_stopped.or(before.post_commit_stopped);
    }
    Ok(report)
}

async fn has_pending_operations(pool: &deadpool_postgres::Pool) -> Result<bool> {
    let client = pool.get().await.map_err(|error| {
        erp_fields::Error::db("could not acquire a connection to check scheduled module work")
            .with_source(error)
    })?;
    let row = client
        .query_one(
            "SELECT EXISTS (SELECT FROM ir_module_module WHERE state IN ('to install','to upgrade','to remove'))",
            &[],
        )
        .await
        .map_err(|error| erp_fields::Error::db("could not inspect scheduled module work").with_source(error))?;
    row.try_get(0).map_err(|error| {
        erp_fields::Error::db("invalid scheduled module state")
            .with_source(error)
            .into()
    })
}

/// The demo data choice of `database`: `base`'s demo flag, set when it was initialized.
async fn base_demo(pool: &deadpool_postgres::Pool, database: &DatabaseName) -> Result<bool> {
    let client = pool.get().await.map_err(|error| {
        erp_fields::Error::db("could not acquire a connection to read the demo data choice")
            .with_source(error)
    })?;
    let row = client
        .query_one("SELECT demo FROM ir_module_module WHERE name = 'base'", &[])
        .await
        .map_err(|error| {
            erp_fields::Error::db(format!("could not read the demo data choice of {database}"))
                .with_source(error)
        })?;
    // the column allows NULL: an empty flag is an error by name, not a panic
    let demo: bool = row.try_get(0).map_err(|error| {
        erp_fields::Error::db(format!(
            "the demo data choice of {database} cannot be read: base's demo flag is empty or not a boolean"
        ))
        .with_source(error)
    })?;
    Ok(demo)
}

/// The installed modules of `database` without demo data, by name.
async fn without_demo(
    pool: &deadpool_postgres::Pool,
    database: &DatabaseName,
) -> Result<Vec<String>> {
    let client = pool.get().await.map_err(|error| {
        erp_fields::Error::db("could not acquire a connection to read the demo data choice")
            .with_source(error)
    })?;
    let rows = client
        .query(
            "SELECT name FROM ir_module_module WHERE state = 'installed' AND NOT demo ORDER BY name",
            &[],
        )
        .await
        .map_err(|error| {
            erp_fields::Error::db(format!("could not read the demo data choice of {database}"))
                .with_source(error)
        })?;
    Ok(rows.iter().map(|row| row.get(0)).collect())
}

/// Fail when an installed module of `database` has no demo data after `step` asked for it (its
/// demo files failed and were rolled back; the step itself committed).
async fn refuse_without_demo(
    pool: &deadpool_postgres::Pool,
    database: &DatabaseName,
    step: &str,
) -> Result<()> {
    let missing = without_demo(pool, database).await?;
    if missing.is_empty() {
        return Ok(());
    }
    Err(CliError::Execution(format!(
        "{step} committed, but these installed modules of {database} have no demo data (their demo files failed): {}",
        missing.join(", ")
    )))
}

fn report_of(outcome: &OperationOutcome) -> ExecutionReport {
    ExecutionReport {
        installed: outcome.installed.clone(),
        upgraded: outcome.upgraded.clone(),
        uninstalled: outcome.uninstalled.clone(),
        unavailable: outcome.unavailable.clone(),
        restored_restrictions: outcome
            .restored_restrictions
            .iter()
            .map(|r| format!("{}: {}", r.model, r.what))
            .collect(),
        retired_tables: outcome
            .retired_tables
            .iter()
            .map(|(table, rows)| format!("{table} ({rows} rows)"))
            .collect(),
        post_commit_done: outcome.post_commit.done.len(),
        post_commit_failed: outcome
            .post_commit
            .failed
            .iter()
            .map(describe_failure)
            .collect(),
        post_commit_stopped: outcome.post_commit.stopped.as_ref().map(describe_stop),
        schema_nothing_left: outcome
            .post_commit
            .schema
            .iter()
            .filter(|done| done.outcome == SchemaStepOutcome::NothingLeft)
            .map(|done| format!("{}/{}", done.step.module, done.step.key))
            .collect(),
        schema_kept_comments: outcome
            .post_commit
            .schema
            .iter()
            .flat_map(|done| done.report.kept_comments())
            .map(|kept| {
                format!(
                    "{}.{}: {}",
                    kept.table(),
                    kept.column(),
                    kept.comment().unwrap_or("(none)")
                )
            })
            .collect(),
    }
}

fn describe_failure(failure: &PostCommitFailure) -> String {
    let module = &failure.step.module;
    match &failure.sqlstate {
        Some(sqlstate) => format!(
            "{module}/{}: {} (SQLSTATE {sqlstate})",
            failure.step.key, failure.error
        ),
        None => format!("{module}/{}: {}", failure.step.key, failure.error),
    }
}

fn describe_stop(stop: &PostCommitStop) -> String {
    match stop {
        PostCommitStop::Busy {
            holder_pid: Some(pid),
        } => format!(
            "another post-commit phase (server process {pid}) holds the lock and runs the \
             pending steps"
        ),
        PostCommitStop::Busy { holder_pid: None } => {
            "another post-commit phase holds the lock and runs the pending steps".to_owned()
        }
        PostCommitStop::Failed { message, sqlstate } => match sqlstate {
            Some(sqlstate) => format!("{message} (SQLSTATE {sqlstate})"),
            None => message.clone(),
        },
        PostCommitStop::PassLimit { passes } => format!(
            "stopped after {passes} passes over the queue because steps kept being scheduled; \
             the rest stay pending, run the phase again"
        ),
        // `PostCommitStop` is `#[non_exhaustive]`: say so rather than hide a new reason.
        other => format!("{other:?}"),
    }
}
