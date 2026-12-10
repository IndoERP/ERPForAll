// SPDX-License-Identifier: MIT OR Apache-2.0
//! The host changes protection through its CLI. Membership writers share the singleton write
//! fence, including while protection is off, so an overlapping activation cannot miss a grant.
use std::collections::{BTreeMap, BTreeSet};

use erp_sdk::audit::{AuthEvent, prepare_access_audit};
use erp_sdk::prelude::*;
use erp_sdk::{Actor, PrincipalKind};

/// A singleton without access rows. Both the unchecked bootstrap and upgrades start off.
/// Updating only the fence does not invalidate the policy snapshot.
#[model(
    name = "ir.access.protection",
    description = "Host-operated Access Protection",
    constraints = [("_singleton", "CHECK(id = 1)", "Access protection has one state per database.")],
    signal_triggers = [("_policy_bump", "policy", update_of = ["enabled"])]
)]
pub struct IrAccessProtection {
    /// The host-operated switch.
    #[field(boolean, readonly = true)]
    pub enabled: bool,
    /// Serializes changes to membership or the switch, including under repeatable read.
    #[field(boolean, readonly = true)]
    pub fence: bool,
}

// No ORM method can set the switch, even through an elevated script.
#[methods(IrAccessProtection)]
impl IrAccessProtection {
    #[method(override, sealed)]
    async fn create(
        _this: &RecordSet<IrAccessProtection>,
        _tx: &mut Transaction,
        _vals_list: Vec<RawVals>,
        _sup: Super,
    ) -> Result<Records> {
        Err(Error::access(
            "Change access protection with the host command.",
        ))
    }
    #[method(override, sealed)]
    async fn write(
        _this: &RecordSet<IrAccessProtection>,
        _tx: &mut Transaction,
        _vals: RawVals,
        _sup: Super,
    ) -> Result<()> {
        Err(Error::access(
            "Change access protection with the host command.",
        ))
    }
    #[method(override, sealed)]
    async fn unlink(
        _this: &RecordSet<IrAccessProtection>,
        _tx: &mut Transaction,
        _sup: Super,
    ) -> Result<()> {
        Err(Error::access(
            "Change access protection with the host command.",
        ))
    }
}

/// Bootstrap and offline module operations may run before a store is initialized. A user RPC
/// always needs a writable audit store, including in an elevated environment.
pub async fn audit_change(tx: &mut Transaction, event: AuthEvent) -> Result<()> {
    // The module system reloads shipped access rules and memberships in one transaction.
    // Its operation control is held by the host and cannot be supplied in an RPC context.
    if tx.is_operation_managed()
        && matches!(
            event,
            AuthEvent::PolicyRowChanged { .. } | AuthEvent::MembershipChanged { .. }
        )
    {
        let env = tx.env();
        let principal = env.principal();
        if principal.kind() == PrincipalKind::System
            && principal.actor().is_none()
            && principal.elevation().is_full()
        {
            return Ok(());
        }
    }
    if !prepare_access_audit(tx).await? {
        return Ok(());
    }
    tx.audit_auth(event)
}

#[derive(Clone, Copy)]
pub(crate) enum Side {
    Users,
    Groups,
}
pub(crate) type Memberships = BTreeSet<(i64, i64)>;

async fn direct(tx: &mut Transaction, side: Side, ids: &[i64]) -> Result<Memberships> {
    if ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let sql = match side {
        Side::Users => "SELECT uid,gid FROM res_groups_users_rel WHERE uid = ANY($1::int8[])",
        Side::Groups => "SELECT uid,gid FROM res_groups_users_rel WHERE gid = ANY($1::int8[])",
    };
    pairs(tx.query(sql, &[&ids]).await?)
}

fn pairs(rows: Vec<erp_sdk::Row>) -> Result<Memberships> {
    rows.iter()
        .map(|r| {
            let parse = |n| {
                r.try_get::<_, i64>(n)
                    .map_err(|e| Error::db(format!("group membership: {e}")))
            };
            Ok((parse(0)?, parse(1)?))
        })
        .collect()
}

async fn effective(
    tx: &mut Transaction,
    groups: &[i64],
    users: Option<&[i64]>,
) -> Result<Memberships> {
    if groups.is_empty() {
        return Ok(BTreeSet::new());
    }
    pairs(
        tx.query(
            "WITH RECURSIVE holders(gid, root) AS (
            SELECT id,id FROM res_groups WHERE id = ANY($1::int8[])
            UNION
            SELECT i.gid, h.root FROM res_groups_implied_rel i JOIN holders h ON h.gid = i.hid
         ) SELECT DISTINCT r.uid,h.root FROM holders h JOIN res_groups_users_rel r ON r.gid = h.gid
         WHERE $2::int8[] IS NULL OR r.uid = ANY($2)",
            &[&groups, &users],
        )
        .await?,
    )
}

/// Group-id and steward-id pairs. Missing identities may exist during an installation, but
/// switching on protection requires a steward for every declared identity.
pub(crate) async fn group_mapping(tx: &mut Transaction) -> Result<BTreeMap<i64, i64>> {
    let declared: Vec<_> = tx.registry().governance().groups().collect();
    if declared.is_empty() {
        return Ok(BTreeMap::new());
    }
    let (groups, stewards): (Vec<_>, Vec<_>) = declared.into_iter().unzip();
    let rows = tx.query(
        "SELECT x.g, g.res_id, s.res_id FROM unnest($1::text[], $2::text[]) AS x(g,s)
         LEFT JOIN ir_model_data g ON g.module=split_part(x.g, '.',1) AND g.name=split_part(x.g,'.',2) AND g.model='res.groups'
         LEFT JOIN ir_model_data s ON s.module=split_part(x.s,'.',1) AND s.name=split_part(x.s,'.',2) AND s.model='res.groups'",
        &[&groups,&stewards],
    ).await?;
    let mut mapping = BTreeMap::new();
    for row in rows {
        let group: Option<i64> = row.try_get(1).map_err(|e| Error::db(e.to_string()))?;
        let steward: Option<i64> = row.try_get(2).map_err(|e| Error::db(e.to_string()))?;
        let (Some(group), Some(steward)) = (group, steward) else {
            return Err(Error::validation(
                "A governed group or its steward is missing. Repair the installed security data before changing membership.",
            ));
        };
        mapping.insert(group, steward);
    }
    Ok(mapping)
}

/// Membership before an ORM edit. Steward authority is captured before any change to the graph.
pub(crate) struct Edit {
    side: Side,
    direct: Memberships,
    governed: Memberships,
    stewards: BTreeMap<i64, i64>,
    permitted: BTreeSet<i64>,
    roles: Vec<crate::governance_vault::VaultRoles>,
    effective_groups: Vec<i64>,
}
impl Edit {
    pub(crate) async fn begin(
        tx: &mut Transaction,
        env: &erp_sdk::Env,
        side: Side,
        ids: &[i64],
    ) -> Result<Self> {
        let enabled = erp_sdk::lock_access_protection(tx).await?;
        let direct = direct(tx, side, ids).await?;
        let mut edit = Self {
            side,
            direct,
            governed: BTreeSet::new(),
            stewards: BTreeMap::new(),
            permitted: BTreeSet::new(),
            roles: crate::governance_vault::active(tx).await?,
            effective_groups: Vec::new(),
        };
        let principal = env.principal();
        // An actual System operation can install new governed groups before their ids exist.
        let authorize =
            enabled && !(principal.kind() == PrincipalKind::System && principal.actor().is_none());
        if authorize {
            edit.stewards = group_mapping(tx).await?;
        }
        let mut groups: BTreeSet<_> = edit.stewards.keys().copied().collect();
        for role in &edit.roles {
            groups.extend([role.member, role.steward]);
        }
        edit.effective_groups = groups.into_iter().collect();
        edit.governed = effective(
            tx,
            &edit.effective_groups,
            match side {
                Side::Users => Some(ids),
                Side::Groups => None,
            },
        )
        .await?;
        if !authorize {
            return Ok(edit);
        }
        let mut actors = vec![principal.subject().get()];
        if let Some(Actor::Impersonator(original)) = principal.actor() {
            actors.push(original.subject().get());
        }
        let stewards: Vec<_> = edit.stewards.values().copied().collect();
        let held = effective(tx, &stewards, Some(&actors)).await?;
        edit.permitted = edit
            .stewards
            .keys()
            .copied()
            .filter(|g| {
                actors
                    .iter()
                    .all(|a| held.contains(&(*a, edit.stewards[g])))
            })
            .collect();
        Ok(edit)
    }
    pub(crate) async fn finish(self, tx: &mut Transaction, ids: &[i64]) -> Result<()> {
        let result = self.check_and_audit(tx, ids).await;
        if let Err(ref error) = result {
            // Refuse a commit even if addon code catches the error outside an ORM savepoint.
            tx.poison(error);
        }
        result
    }
    async fn check_and_audit(self, tx: &mut Transaction, ids: &[i64]) -> Result<()> {
        let after = direct(tx, self.side, ids).await?;
        if !self.effective_groups.is_empty() {
            let now = effective(
                tx,
                &self.effective_groups,
                match self.side {
                    Side::Users => Some(ids),
                    Side::Groups => None,
                },
            )
            .await?;
            for &(_, g) in self.governed.symmetric_difference(&now) {
                if self.stewards.contains_key(&g) && !self.permitted.contains(&g) {
                    return Err(Error::access(
                        "Only a steward may change membership of this protected group.",
                    ));
                }
            }
            crate::governance_vault::revoke(tx, &self.roles, &self.governed, &now).await?;
            // An implication-only change has no direct membership row to audit.
            for &(user, group) in self.governed.symmetric_difference(&now) {
                if self.stewards.contains_key(&group)
                    && self.direct.contains(&(user, group)) == after.contains(&(user, group))
                {
                    audit_change(
                        tx,
                        AuthEvent::MembershipChanged {
                            user,
                            group,
                            granted: now.contains(&(user, group)),
                        },
                    )
                    .await?;
                }
            }
        }
        for &(user, group) in self.direct.symmetric_difference(&after) {
            audit_change(
                tx,
                AuthEvent::MembershipChanged {
                    user,
                    group,
                    granted: after.contains(&(user, group)),
                },
            )
            .await?;
        }
        Ok(())
    }
}
