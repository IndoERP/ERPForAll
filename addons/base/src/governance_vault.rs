// SPDX-License-Identifier: MIT OR Apache-2.0
//! Invalidate open authority when a membership edit removes an effective vault role.
use super::governance::Memberships;
use erp_sdk::prelude::*;

pub(crate) struct VaultRoles {
    name: String,
    pub(crate) member: i64,
    pub(crate) steward: i64,
}

pub(crate) async fn active(tx: &mut Transaction) -> Result<Vec<VaultRoles>> {
    let declared: Vec<_> = tx.registry().vaults().collect();
    if declared.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<_> = declared.iter().map(|v| v.name).collect();
    let members: Vec<_> = declared.iter().map(|v| v.member_group).collect();
    let stewards: Vec<_> = declared.iter().map(|v| v.steward_group).collect();
    // An installation transaction can run a static policy before auth schema exists.
    if !tx.policy().has_vault_catalog()
        && !tx
            .query("SELECT to_regclass('public.ir_vault') IS NOT NULL", &[])
            .await?[0]
            .get::<_, bool>(0)
    {
        return Ok(Vec::new());
    }
    let rows = tx.query("SELECT v.name, m.res_id, s.res_id FROM unnest($1::text[],$2::text[],$3::text[]) d(vault,member,steward)
        JOIN public.ir_vault v ON v.name=d.vault AND v.active
        LEFT JOIN ir_model_data m ON m.model='res.groups' AND m.module=split_part(d.member,'.',1) AND m.name=split_part(d.member,'.',2)
        LEFT JOIN ir_model_data s ON s.model='res.groups' AND s.module=split_part(d.steward,'.',1) AND s.name=split_part(d.steward,'.',2)
        ORDER BY v.name", &[&names,&members,&stewards]).await?;
    rows.iter()
        .map(|row| {
            let name: String = row.try_get(0).map_err(|e| Error::db(e.to_string()))?;
            let read = |idx| {
                row.try_get::<_, i64>(idx).map_err(|_| Error::validation(format!(
            "Repair the membership and steward groups of vault '{name}' before editing roles."
        )))
            };
            Ok(VaultRoles {
                member: read(1)?,
                steward: read(2)?,
                name,
            })
        })
        .collect()
}

pub(crate) async fn revoke(
    tx: &mut Transaction,
    roles: &[VaultRoles],
    before: &Memberships,
    after: &Memberships,
) -> Result<()> {
    let mut changed = false;
    for role in roles {
        let mut members = Vec::new();
        let mut stewards = Vec::new();
        for &(uid, gid) in before.difference(after) {
            if gid == role.member {
                members.push(uid);
            }
            if gid == role.steward {
                stewards.push(uid);
            }
        }
        if members.is_empty() && stewards.is_empty() {
            continue;
        }
        // The caller already holds the membership row. Regular browser requests
        // can also hold a shared vault lock when they attempt an edit. Try the
        // exclusive locks in lifecycle order so two editing requests cannot
        // deadlock upgrading their shared locks.
        let acquired = tx.query("SELECT CASE WHEN pg_try_advisory_xact_lock(hashtextextended('erpforall.vault.lifecycle',0))
            THEN pg_try_advisory_xact_lock(hashtextextended('erpforall.vault:'||$1::text,0)) ELSE false END", &[&role.name]).await?;
        if !acquired[0].get::<_, bool>(0) {
            return Err(Error::new(
                erp_sdk::ErrorKind::Concurrency,
                format!(
                    "A request is using vault '{}'. Retry the role change.",
                    role.name
                ),
            )
            .with_sqlstate(Some("40001".into())));
        }
        // Keep the passphrase-wrapped member copy. A later regrant requires
        // another unlock. Remove delegated authority and unconsumed invitations.
        tx.execute("WITH sessions AS (DELETE FROM erp_vault_session WHERE vault=$1 AND uid=ANY($2)),
            tickets AS (DELETE FROM erp_vault_job_ticket WHERE vault=$1 AND uid=ANY($2)),
            invites AS (DELETE FROM erp_vault_invite WHERE vault=$1 AND uid=ANY($2)),
            rotation_invites AS (DELETE FROM erp_vault_rotation_invite WHERE vault=$1 AND uid=ANY($2))
            DELETE FROM erp_vault_rotation WHERE vault=$1 AND (uid=ANY($2) OR uid=ANY($3))",
            &[&role.name,&members,&stewards]).await?;
        if members.contains(&tx.env().uid()) {
            tx.discard_vault_grant(&role.name);
        }
        changed = true;
    }
    if changed {
        tx.query(
            "SELECT setval('public.erp_vault_change',pg_current_xact_id()::text::bigint,true)",
            &[],
        )
        .await?;
    }
    Ok(())
}
