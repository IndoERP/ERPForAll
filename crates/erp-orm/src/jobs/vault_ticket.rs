// SPDX-License-Identifier: MIT OR Apache-2.0
//! Only the original enrolling member may supply a job ticket. The queue never stores it in
//! the payload, job history or a diagnostic. A retry keeps the original expiry.

use super::{ClaimedJob, EnqueueOutcome, JobKindDecl, JobRef};
use crate::{Env, Transaction, UserId};
use erp_fields::{Condition, Error, Result, Uuid};

fn locked(vault: &str) -> Error {
    Error::access(format!("Vault '{vault}' is locked for this job."))
        .with_condition(Condition::VaultLocked)
}

fn aad(database: Uuid, job: JobRef, kind: &str, expires: i64) -> Vec<u8> {
    let mut context = b"erpforall.job.v1".to_vec();
    context.extend_from_slice(database.as_bytes());
    context.extend_from_slice(job.uuid().as_bytes());
    context.extend_from_slice(&expires.to_be_bytes());
    context.extend_from_slice(kind.as_bytes());
    context
}

async fn member(
    tx: &mut Transaction,
    env: &Env,
    vault: &str,
    epoch: i64,
) -> Result<(UserId, Uuid, i64)> {
    let user = env.principal().subject();
    let member_group = tx
        .registry()
        .vault(vault)
        .ok_or_else(|| locked(vault))?
        .member_group;
    if env.principal().kind() != crate::PrincipalKind::User
        || env.principal().actor().is_some()
        || !tx.has_group(env, member_group).await?
    {
        return Err(locked(vault));
    }
    // Membership editors bump this row; block a concurrent implication or membership change
    // for the chunk, and force an older repeatable-read snapshot to retry.
    let rows = tx
        .query(
            "SELECT v.name, p.value::uuid, floor(extract(epoch FROM clock_timestamp()))::bigint
        FROM ir_vault v JOIN erp_vault_member m ON m.vault=v.name
        JOIN ir_config_parameter p ON p.key='database.uuid'
        JOIN ir_access_protection f ON f.id=1
        WHERE v.name=$1 AND v.epoch=$2 AND v.active AND m.uid=$3
        FOR SHARE OF v,m,f",
            &[&vault, &epoch, &user.get()],
        )
        .await?;
    let row = rows.first().ok_or_else(|| locked(vault))?;
    Ok((
        user,
        row.try_get(1).map_err(|_| locked(vault))?,
        row.try_get(2).map_err(|_| locked(vault))?,
    ))
}

pub(super) async fn issue(
    tx: &mut Transaction,
    env: &Env,
    decl: &JobKindDecl,
    outcome: EnqueueOutcome,
    vault: &str,
) -> Result<()> {
    let Some(epoch) = tx.vault_epoch_for_use(vault).await? else {
        return Ok(());
    };
    let (user, database, now) = member(tx, env, vault, epoch).await?;
    let job = outcome.job();
    if outcome.is_new() {
        let expires = now + 900;
        let ticket = tx.vault_ticket(user, vault, &aad(database, job, decl.name, expires))?;
        tx.execute("INSERT INTO erp_vault_job_ticket (job_uuid,vault,uid,epoch,expires_at,envelope) VALUES ($1,$2,$3,$4,$5,$6)", &[&job.uuid(), &vault, &user.get(), &epoch, &expires, &ticket]).await?;
    } else {
        // Coalescing cannot transfer the original authority or extend its lifetime. Require
        // an open session even when reusing one's own job.
        tx.cache.vaults.verify_subject(vault, env.principal())?;
        let rows = tx.query("SELECT 1 FROM erp_vault_job_ticket WHERE job_uuid=$1 AND vault=$2 AND uid=$3 AND epoch=$4 AND expires_at>$5", &[&job.uuid(),&vault,&user.get(),&epoch,&now]).await?;
        if rows.is_empty() {
            return Err(locked(vault));
        }
    }
    Ok(())
}

pub(super) async fn open(tx: &mut Transaction, claimed: &ClaimedJob, vault: &str) -> Result<()> {
    let Some(epoch) = tx.vault_epoch_for_use(vault).await? else {
        return Ok(());
    };
    let env = tx.env();
    let (user, database, now) = member(tx, &env, vault, epoch).await?;
    let job = claimed.job();
    let rows = tx.query("SELECT expires_at,envelope FROM erp_vault_job_ticket WHERE job_uuid=$1 AND vault=$2 AND uid=$3 AND epoch=$4 AND expires_at>$5", &[&job.uuid(),&vault,&user.get(),&epoch,&now]).await?;
    let row = rows.first().ok_or_else(|| locked(vault))?;
    let expires = row.try_get(0).map_err(|_| locked(vault))?;
    let envelope: &[u8] = row.try_get(1).map_err(|_| locked(vault))?;
    tx.bind_vault_ticket(
        user,
        vault,
        epoch,
        &aad(database, job, claimed.decl.name, expires),
        envelope,
    )
}
