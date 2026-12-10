// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::{
    access,
    args::AccessArgs,
    error::{CliError, Result},
};
use erp_fields::Error;

pub(crate) fn status(args: &AccessArgs) -> Result<String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| CliError::Execution("Could not start the vault status runtime.".into()))?
        .block_on(read(args))
}

async fn read(args: &AccessArgs) -> Result<String> {
    let pool = access::pool(access::connection_config(&args.database)?)?;
    let client = pool
        .get()
        .await
        .map_err(|_| Error::db("Unable to connect for vault status."))?;
    let names: Vec<_> = erp_registry::VAULTS.iter().map(|v| v.name).collect();
    let rows = client.query("SELECT d.name, coalesce(v.active,false), coalesce(v.epoch,0),
       (SELECT count(*) FROM erp_vault_member WHERE vault=d.name),
       (SELECT count(*) FROM erp_vault_invite WHERE vault=d.name AND expires_at>statement_timestamp()),
       (SELECT count(*) FROM erp_vault_session WHERE vault=d.name AND epoch=v.epoch AND expires_at>statement_timestamp()),
       r.job_uuid::text,j.state,r.epoch+1
       FROM unnest($1::text[]) d(name) JOIN ir_module_module m ON m.name=split_part(d.name,'.',1)
       LEFT JOIN ir_vault v ON v.name=d.name
       LEFT JOIN erp_vault_rotation r ON r.vault=d.name
       LEFT JOIN erp_job j ON j.job_uuid=r.job_uuid
       WHERE m.state IN ('installed','to upgrade','to remove') ORDER BY d.name", &[&names])
       .await.map_err(|_| Error::db("Unable to read vault status. Upgrade the database authentication schema."))?;
    let mut lines = Vec::new();
    for row in rows {
        let decode = |_| Error::db("Invalid vault status metadata.");
        let name: String = row.try_get(0).map_err(decode)?;
        let active: bool = row.try_get(1).map_err(decode)?;
        let epoch: i64 = row.try_get(2).map_err(decode)?;
        let members: i64 = row.try_get(3).map_err(decode)?;
        let invitations: i64 = row.try_get(4).map_err(decode)?;
        let sessions: i64 = row.try_get(5).map_err(decode)?;
        let job: Option<String> = row.try_get(6).map_err(decode)?;
        let rotation = if let Some(job) = job {
            let state: String = row.try_get(7).map_err(decode)?;
            let next: i64 = row.try_get(8).map_err(decode)?;
            format!(", rotation job={job}, state={state}, target epoch={next}")
        } else {
            String::new()
        };
        lines.push(format!("{name}: active={active}, epoch={epoch}, members={members}, pending invitations={invitations}, open sessions={sessions}{rotation}"));
    }
    Ok(if lines.is_empty() {
        "No installed vaults.".into()
    } else {
        lines.join("\n")
    })
}
