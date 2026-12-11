//! `erp access` (Revision 2 S3): the access policy of a database, read and
//! repaired as the `System` principal.
//!
//! - `erp access report`: what the policy holds ([`erp_security::admin::AccessReport`]).
//! - `erp access disable-rule <module.name>`: switch off a rule
//!   ([`erp_security::admin::disable_rule`]), the recovery path for a rule that cannot be
//!   compiled.
//!
//! The connection credentials come from `DATABASE_URL`, the database from `-d`. The registry is
//! composed from the addons linked into this binary (`base` and the external-id model); composing
//! the registry of a given database (its installed modules and overlay) comes with.

#[path = "access_governance.rs"]
mod governance;

use std::str::FromStr;
use std::sync::Arc;

use erp_orm::{BeginOptions, OperationIdentity, Orm, SUPERUSER_ID, Transaction};
// the report checks the capabilities the server declares: link the crates that declare them
use erp_registry::{Registry, RegistryBuilder};
use erp_rpc as _;
use erp_security::admin::{AccessReport, disable_rule};
use erp_security::loader::{check_registry, load_rows_from};

use crate::args::{AccessAction, AccessArgs};
use crate::error::{CliError, Result};

/// Run an `erp access` action and return what to print.
///
/// # Errors
///
/// [`CliError::InvalidInput`] for a connection string that does not parse or names no database;
/// [`CliError::Execution`] when the runtime cannot start; [`CliError::Access`] for the errors of
/// the registry, the database, the loader and the rule update.
pub fn execute(action: &AccessAction) -> Result<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| CliError::Execution(format!("could not start the async runtime: {e}")))?;
    match action {
        AccessAction::Report(args) => runtime.block_on(report(args)),
        AccessAction::Protect(args) => runtime.block_on(switch(args, true)),
        AccessAction::Unprotect(args) => runtime.block_on(switch(args, false)),
        AccessAction::DisableRule(args) => runtime.block_on(disable(&args.db, &args.xmlid)),
    }
}

/// The environment variable holding the connection credentials (cli.md: credentials never come
/// from the command line).
pub const DATABASE_URL: &str = "DATABASE_URL";

/// The connection configuration: the credentials of [`DATABASE_URL`], the database of `-d`. The
/// connection string itself is never echoed (it may hold a password).
fn config(args: &AccessArgs) -> Result<tokio_postgres::Config> {
    connection_config(&args.database)
}

/// The connection configuration for `database`: the credentials come from [`DATABASE_URL`]
/// (never from the command line), the database name from `-d`. Shared with the live module
/// operations of `erp module`.
///
/// # Errors
///
/// [`CliError::InvalidInput`] when `DATABASE_URL` is not set, not UTF-8, or not a PostgreSQL
/// connection string. The message never contains the connection string.
pub(crate) fn connection_config(
    database: &crate::args::DatabaseName,
) -> Result<tokio_postgres::Config> {
    let invalid = |reason: &str| CliError::InvalidInput {
        arg: DATABASE_URL.to_owned(),
        reason: reason.to_owned(),
    };
    let url = std::env::var(DATABASE_URL).map_err(|e| match e {
        std::env::VarError::NotPresent => {
            invalid("not set: the connection credentials come from the environment")
        }
        std::env::VarError::NotUnicode(_) => invalid("not valid UTF-8"),
    })?;
    let mut config = tokio_postgres::Config::from_str(&url)
        .map_err(|_| invalid("not a PostgreSQL connection string (URL or key=value form)"))?;
    let database = erp_modules::system::DatabaseName::parse(database.as_str())
        .map_err(|_| CliError::InvalidDatabaseName(database.as_str().to_owned()))?;
    config.dbname(database.as_str());
    Ok(config)
}

/// The registry of the addons linked into this binary.
pub(crate) fn registry() -> Result<Arc<Registry>> {
    let registry = RegistryBuilder::new([&erp_addon_base::ADDON, &erp_data::model_data::ADDON])
        .with_decls([&erp_data::IR_MODEL_DATA])
        .build()?;
    check_registry(&registry)?;
    Ok(Arc::new(registry))
}

pub(crate) fn pool(config: tokio_postgres::Config) -> Result<deadpool_postgres::Pool> {
    pool_with_size(config, 1)
}

/// A connection pool of at most `size` connections.
pub(crate) fn pool_with_size(
    config: tokio_postgres::Config,
    size: usize,
) -> Result<deadpool_postgres::Pool> {
    erp_orm::pool::create_pool(config, size).map_err(|e| {
        CliError::Execution(format!("could not build the database connection pool: {e}"))
    })
}

/// The native module owner pool keeps schema probes' temporary namespace after a connection
/// is recycled. Search it last so a later lifecycle request keeps the configured tenant
/// schemas and PostgreSQL's ordinary catalog precedence.
pub(crate) fn lifecycle_pool(
    config: tokio_postgres::Config,
    size: usize,
) -> Result<deadpool_postgres::Pool> {
    use deadpool_postgres::{Hook, HookError, Runtime};
    erp_orm::pool::pool_builder(config)
        .max_size(size)
        .runtime(Runtime::Tokio1)
        .post_create(Hook::async_fn(|client, _| {
            Box::pin(async move {
                client.query_one(
                    "SELECT pg_catalog.set_config('search_path', pg_catalog.current_setting('search_path') OPERATOR(pg_catalog.||) ', pg_temp', false)",
                    &[],
                ).await.map_err(HookError::Backend)?;
                Ok(())
            })
        }))
        .build()
        .map_err(|e| CliError::Execution(format!("could not build the lifecycle owner pool: {e}")))
}

async fn report(args: &AccessArgs) -> Result<String> {
    let config = config(args)?;
    let registry = registry()?;
    let pool = pool(config)?;
    let mut client = pool.get().await.map_err(|e| {
        CliError::Access(Box::new(erp_fields::Error::new(
            erp_fields::ErrorKind::Database,
            format!("could not connect to the database: {e}"),
        )))
    })?;
    let rows = load_rows_from(&mut client).await?;
    drop(client);
    let mut report = AccessReport::build(&rows, registry.clone())?.to_string();
    let orm = Orm::builder(registry, pool).build()?;
    let mut tx = orm.begin(SUPERUSER_ID).await?;
    report.push_str(&governance::run(&mut tx, None).await?);
    tx.rollback().await?;
    Ok(report)
}

async fn switch(args: &AccessArgs, enabled: bool) -> Result<String> {
    let orm = Orm::builder(registry()?, pool(config(args)?)?).build()?;
    orm.check_audit_store().await?;
    let mut tx = begin_access_change(&orm).await?;
    let report = governance::run(&mut tx, Some(enabled)).await?;
    tx.commit().await?;
    Ok(report)
}

async fn disable(args: &AccessArgs, xmlid: &erp_orm::QualifiedXmlId) -> Result<String> {
    let config = config(args)?;
    let orm = Orm::builder(registry()?, pool(config)?).build()?;
    let mut tx = begin_access_change(&orm).await?;
    let rule = disable_rule(&mut tx, xmlid).await?;
    tx.commit().await?;
    Ok(rule.to_string())
}

async fn begin_access_change(orm: &Orm) -> Result<Transaction> {
    let options =
        BeginOptions::new(SUPERUSER_ID).operation_identity(OperationIdentity::generate()?);
    let mut tx = orm.begin_opts(options).await?;
    tx.audit_origin(erp_orm::audit::AuditOrigin::Cli)?;
    Ok(tx)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "PostgreSQL fixture assertions")]

    #[tokio::test]
    async fn lifecycle_pool_preserves_tenant_lookup_after_a_temporary_schema_probe() {
        let db = erp_testkit::TestDb::create().await.unwrap();
        db.client()
            .await
            .unwrap()
            .batch_execute("CREATE SCHEMA lifecycle_tenant; CREATE TABLE lifecycle_tenant.signal_probe (marker bigint)")
            .await
            .unwrap();
        let mut config = db.config();
        config.options("-csearch_path=lifecycle_tenant,public");
        let pool = super::lifecycle_pool(config, 1).unwrap();
        let client = pool.get().await.unwrap();
        let pid: i32 = client
            .query_one("SELECT pg_catalog.pg_backend_pid()", &[])
            .await
            .unwrap()
            .get(0);
        client
            .batch_execute("BEGIN; CREATE TEMP TABLE signal_probe (unplanned text) ON COMMIT DROP; SET LOCAL search_path=public; COMMIT")
            .await
            .unwrap();
        drop(client);

        let client = pool.get().await.unwrap();
        let row = client
            .query_one("SELECT pg_catalog.pg_backend_pid(), pg_catalog.current_schema(), pg_catalog.current_schemas(true)", &[])
            .await
            .unwrap();
        assert_eq!(row.get::<_, i32>(0), pid);
        assert_eq!(row.get::<_, String>(1), "lifecycle_tenant");
        let effective = row.get::<_, Vec<String>>(2);
        assert_eq!(
            &effective[..3],
            ["pg_catalog", "lifecycle_tenant", "public"]
        );
        assert!(effective[3].starts_with("pg_temp_"));
        drop(client);
        drop(pool);
        db.cleanup().await.unwrap();
    }
}
