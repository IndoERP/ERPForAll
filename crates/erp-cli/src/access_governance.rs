// SPDX-License-Identifier: MIT OR Apache-2.0
//! Owner-side governance state and the membership review shown before activation.
use std::collections::BTreeSet;

use erp_fields::{Error, Result};
use erp_orm::{Transaction, audit::AuthEvent};
use erp_registry::governance::GOVERNANCE;

fn decode(error: tokio_postgres::Error) -> Error {
    Error::db(format!("access protection report: {error}"))
}

pub(crate) async fn run(tx: &mut Transaction, change: Option<bool>) -> Result<String> {
    tx.require_system_full("access protection report")?;
    let exists: bool = tx
        .query(
            "SELECT to_regclass('ir_access_protection') IS NOT NULL",
            &[],
        )
        .await?[0]
        .try_get(0)
        .map_err(decode)?;
    if !exists {
        if change.is_some() {
            return Err(Error::validation(
                "Upgrade base before changing access protection.",
            ));
        }
        return Ok("Access protection: off (base upgrade pending)\n".to_owned());
    }
    let enabled = if change.is_some() {
        erp_orm::lock_access_protection(tx).await?
    } else {
        tx.query(
            "SELECT EXISTS (SELECT FROM ir_access_protection WHERE id=1 AND enabled)",
            &[],
        )
        .await?[0]
            .try_get(0)
            .map_err(decode)?
    };
    let mut report = String::new();
    // A standalone base database can have no module catalog and no installed declarations.
    let catalog: bool = tx
        .query("SELECT to_regclass('ir_module_module') IS NOT NULL", &[])
        .await?[0]
        .try_get(0)
        .map_err(decode)?;
    let mut installed = BTreeSet::new();
    if catalog {
        for row in tx.query("SELECT name FROM ir_module_module WHERE state IN ('installed','to upgrade','to remove')", &[]).await? {
            installed.insert(row.try_get::<_,String>(0).map_err(decode)?);
        }
    }
    let mut governed_models = BTreeSet::new();
    let mut groups: Vec<_> = Vec::new();
    for d in GOVERNANCE.iter().filter(|d| installed.contains(d.addon)) {
        groups.extend_from_slice(d.groups);
        if d.models {
            governed_models.extend(
                erp_registry::MODEL_DECLS
                    .iter()
                    .filter(|model| model.addon == d.addon && !model.inherit.contains(&model.name))
                    .map(|model| model.name),
            );
        }
    }
    groups.sort_unstable();
    let mut invalid = Vec::new();
    for (g, s) in groups.iter().copied() {
        let row = &tx.query(
            "WITH RECURSIVE roots AS (
               SELECT d.module || '.' || d.name AS xid, g.id FROM ir_model_data d JOIN res_groups g ON d.res_id=g.id
               WHERE d.model='res.groups' AND (d.module || '.' || d.name)=ANY($1::text[])
             ), holders(xid,id) AS (
               SELECT xid,id FROM roots UNION
               SELECT h.xid,i.gid FROM holders h JOIN res_groups_implied_rel i ON i.hid=h.id
             ), members AS (
               SELECT DISTINCT h.xid,u.id,u.active FROM holders h JOIN res_groups_users_rel r ON r.gid=h.id
               JOIN res_users u ON u.id=r.uid
             ) SELECT EXISTS(SELECT FROM roots WHERE xid=$2),
                 EXISTS(SELECT FROM members WHERE xid=$3 AND active),
                 ARRAY(SELECT id FROM members WHERE xid=$2 ORDER BY id),
                 ARRAY(SELECT g.id FROM members g JOIN members a ON a.id=g.id AND a.xid='base.group_system'
                       WHERE g.xid=$2 ORDER BY g.id)",
            &[&vec![g,s,"base.group_system"],&g,&s],
        ).await?[0];
        let present: bool = row.try_get(0).map_err(decode)?;
        let active_steward: bool = row.try_get(1).map_err(decode)?;
        let members: Vec<i64> = row.try_get(2).map_err(decode)?;
        let admins: Vec<i64> = row.try_get(3).map_err(decode)?;
        report.push_str(&format!("  {g}: users {members:?}, also administrators {admins:?}, steward {s} (active: {active_steward})\n"));
        if !present || !active_steward {
            invalid.push(g);
        }
    }
    if !governed_models.is_empty() {
        let names: Vec<_> = governed_models.into_iter().collect();
        for row in tx.query(
            "SELECT 'unshipped access rule', m.model, a.id FROM ir_access a JOIN ir_model m ON m.id=a.model_id
             WHERE m.model=ANY($1::text[]) AND NOT EXISTS (
               SELECT FROM ir_model_data d WHERE d.model='ir.access' AND d.res_id=a.id)
             UNION SELECT 'server action', m.model, a.id FROM ir_act_server a JOIN ir_model m ON m.id IN (a.model_id,a.binding_model_id,a.crud_model_id)
             WHERE m.model=ANY($1::text[]) ORDER BY 1,2,3", &[&names]
        ).await? {
            report.push_str(&format!( "  {}: {} #{}\n", row.try_get::<_,String>(0).map_err(decode)?,row.try_get::<_,String>(1).map_err(decode)?,row.try_get::<_,i64>(2).map_err(decode)?));
        }
    }
    if change == Some(true) && (groups.is_empty() || !invalid.is_empty()) {
        return Err(Error::validation(format!(
            "Activation requires installed governed groups and an active steward for each. Missing: {invalid:?}\n{report}"
        )));
    }
    if let Some(value) = change
        && value != enabled
    {
        let identifiers: BTreeSet<_> = groups
            .iter()
            .flat_map(|(group, steward)| [*group, *steward])
            .collect();
        let names: Vec<_> = identifiers.into_iter().collect();
        let bindings = tx.query("SELECT module || '.' || name, res_id FROM ir_model_data WHERE model='res.groups' AND (module || '.' || name)=ANY($1::text[])", &[&names]).await?;
        for binding in bindings {
            let name: String = binding.try_get(0).map_err(decode)?;
            erp_data::model_data::protect_group_binding(
                tx,
                &name,
                binding.try_get(1).map_err(decode)?,
                value,
            )
            .await?;
        }
        tx.execute(
            "UPDATE ir_access_protection SET enabled=$1 WHERE id=1",
            &[&value],
        )
        .await?;
        tx.audit_auth(AuthEvent::ProtectionSwitched { enabled: value })?;
    }
    let status = if change.unwrap_or(enabled) {
        "on"
    } else {
        "off"
    };
    Ok(format!("Access protection: {status}\n{report}"))
}
