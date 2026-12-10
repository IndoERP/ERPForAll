// SPDX-License-Identifier: MIT OR Apache-2.0
//! Check administrator-authored actions against the installed governance declarations before
//! entering the ORM, including relational paths and nested search domains.
use erp_sdk::{Domain, Error, Registry, Result};

pub(crate) fn guarded(tx: &erp_sdk::Transaction) -> bool {
    tx.policy().protection_enabled()
        || tx
            .registry()
            .vaults()
            .any(|v| tx.policy().vault_epoch(v.name).is_some())
}

pub(in crate::server_action) fn model(registry: &Registry, name: &str) -> Result<()> {
    if registry.governance().is_model(name) {
        return Err(Error::access(format!(
            "A server action cannot operate on the protected model {name}."
        )));
    }
    Ok(())
}

pub(in crate::server_action) fn field_path<'a>(
    registry: &'a Registry,
    start: &'a str,
    path: &str,
) -> Result<Option<&'a str>> {
    let mut at = Some(start);
    for part in path.split('.') {
        let Some(current) = at else { break };
        model(registry, current)?;
        if registry.governance().is_field(current, part)
            || registry
                .model(current)
                .and_then(|m| m.field(part))
                .is_some_and(|f| f.vault.is_some())
        {
            return Err(Error::access(format!(
                "A server action cannot use the protected field {current}.{part}."
            )));
        }
        at = registry
            .model(current)
            .and_then(|m| m.field(part))
            .and_then(|f| f.ty.comodel());
    }
    if let Some(target) = at {
        model(registry, target)?;
    }
    Ok(at)
}

pub(super) fn search(registry: &Registry, name: &str, domain: &Domain) -> Result<()> {
    model(registry, name)?;
    for node in domain.iter_conditions() {
        let condition = node
            .as_condition()
            .ok_or_else(|| Error::programming("Domain iterator returned a non-condition."))?;
        let target = field_path(registry, name, condition.field_expr())?;
        if let (Some(target), erp_sdk::domain::Value::Domain(inner)) = (target, condition.value()) {
            search(registry, target, inner)?;
        }
    }
    Ok(())
}

/// A script that runs in a steward's session cannot turn that authority into a new access
/// grant or replace a protected account's credential.
pub(in crate::server_action) fn writable(registry: &Registry, name: &str) -> Result<()> {
    model(registry, name)?;
    if matches!(
        name,
        "ir.access"
            | "ir.field.access"
            | "ir.model.fields"
            | "ir.model.data"
            | "ir.capability"
            | "ir.access.protection"
            | "res.groups"
            | "res.users"
            | "res.users.apikeys"
    ) {
        return Err(Error::access(format!(
            "A server action cannot change {name} while access protection is enabled."
        )));
    }
    Ok(())
}
