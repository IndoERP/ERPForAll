// SPDX-License-Identifier: MIT OR Apache-2.0
//! Steward authority for credentials and impersonation. Both use the same effective groups.
use crate::{
    AccessPolicy, Actor, GroupId, GroupRefResolution, GroupSet, Principal, PrincipalKind,
    QualifiedXmlId, Transaction, UserId,
};
use erp_fields::{Error, Result};
use erp_registry::Registry;

pub(crate) fn original(principal: &Principal) -> &Principal {
    match principal.actor() {
        Some(Actor::Impersonator(original)) => original,
        _ => principal,
    }
}

fn group_id(policy: &dyn AccessPolicy, xmlid: &str) -> Result<GroupId> {
    match policy.resolve_group_ref(&QualifiedXmlId::parse(xmlid)?)? {
        GroupRefResolution::Known {
            id,
            debug_only: false,
        } => Ok(id),
        _ => Err(Error::access(format!(
            "Missing or unusable governed group {xmlid}."
        ))),
    }
}

pub(crate) fn check_groups(
    registry: &Registry,
    policy: &dyn AccessPolicy,
    caller: &GroupSet,
    target: &GroupSet,
) -> Result<()> {
    let mut protected = false;
    for (group, steward) in registry.governance().groups() {
        if target.contains(group_id(policy, group)?) {
            protected = true;
            if caller.contains(group_id(policy, steward)?) {
                return Ok(());
            }
        }
    }
    if protected {
        Err(Error::access(
            "Only the account itself, a steward, or System may manage a protected account.",
        ))
    } else {
        Ok(())
    }
}

/// Serialize protected account and membership changes with activation and deactivation.
/// The row version fence also forces an old repeatable-read transaction to retry.
///
/// # Errors
/// A database error, including a serialization failure while waiting for the fence.
pub async fn lock_access_protection(tx: &mut Transaction) -> Result<bool> {
    if tx.registry().model("ir.access.protection").is_none() {
        return Ok(false);
    }
    let rows = tx
        .query(
            "UPDATE ir_access_protection SET fence=false WHERE id=1 RETURNING enabled",
            &[],
        )
        .await?;
    if let Some(row) = rows.first() {
        return row.try_get(0).map_err(|e| Error::db(e.to_string()));
    }
    let rows = tx
        .query(
            "INSERT INTO ir_access_protection(id,enabled,fence) VALUES (1,false,false)
         ON CONFLICT(id) DO UPDATE SET fence=false RETURNING enabled",
            &[],
        )
        .await?;
    rows.first()
        .ok_or_else(|| Error::db("Missing access protection state."))?
        .try_get(0)
        .map_err(|e| Error::db(e.to_string()))
}

/// Restrict changes to an account's credentials in addition to the caller's ordinary rights.
/// A native authentication ceremony supplies its verified human even if its SQL transaction
/// runs as System. Read all targets' memberships under the same fence used by membership writes.
///
/// # Errors
/// A protected account without steward authority, inconsistent installation, or database failure.
pub async fn require_account_authority(
    tx: &mut Transaction,
    actor: &Principal,
    targets: &[UserId],
) -> Result<()> {
    let actor = original(actor);
    if (actor.kind() == PrincipalKind::System && actor.actor().is_none())
        || targets.iter().all(|target| *target == actor.subject())
        || !lock_access_protection(tx).await?
    {
        return Ok(());
    }
    let (groups, stewards): (Vec<_>, Vec<_>) = tx.registry().governance().groups().unzip();
    let targets: Vec<_> = targets
        .iter()
        .filter(|t| **t != actor.subject())
        .map(|t| t.get())
        .collect();
    let rows = tx.query(
        "WITH RECURSIVE declarations(g, s) AS (SELECT * FROM unnest($1::text[], $2::text[])),
         rules AS (SELECT d.g, g.res_id AS gid, s.res_id AS sid FROM declarations d
           LEFT JOIN ir_model_data g ON g.module = split_part(d.g,'.',1) AND g.name = split_part(d.g,'.',2) AND g.model='res.groups'
           LEFT JOIN ir_model_data s ON s.module = split_part(d.s,'.',1) AND s.name = split_part(d.s,'.',2) AND s.model='res.groups'),
         members(uid,gid) AS (SELECT r.uid, r.gid FROM res_groups_users_rel r WHERE r.uid = $3 OR r.uid = ANY($4)
           UNION SELECT m.uid, i.hid FROM members m JOIN res_groups_implied_rel i ON i.gid = m.gid),
         governed AS (SELECT m.uid,r.sid FROM members m JOIN rules r ON r.gid=m.gid WHERE m.uid = ANY($4))
         SELECT EXISTS(SELECT FROM rules WHERE gid IS NULL OR sid IS NULL),
           EXISTS(SELECT FROM governed t GROUP BY t.uid HAVING NOT bool_or(EXISTS(
              SELECT FROM members a WHERE a.uid = $3 AND a.gid=t.sid)))",
        &[&groups, &stewards, &actor.subject().get(), &targets],
    ).await?;
    let row = rows
        .first()
        .ok_or_else(|| Error::db("Missing account protection decision."))?;
    let invalid: bool = row.try_get(0).map_err(|e| Error::db(e.to_string()))?;
    let denied: bool = row.try_get(1).map_err(|e| Error::db(e.to_string()))?;
    if invalid {
        return Err(Error::access(
            "A configured protected group or steward is missing.",
        ));
    }
    if denied {
        return Err(Error::access(
            "Only the account itself, a steward, or System may manage a protected account.",
        ));
    }
    Ok(())
}
