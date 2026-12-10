// SPDX-License-Identifier: MIT OR Apache-2.0
//! Protected domains declared by native addons. The declaration carries no key.

use crate::{AddonDescriptor, ModelSpec};
use erp_fields::{Error, Result};
use std::collections::BTreeMap;

/// Field domain, membership and stewardship as installed by its owning addon.
#[derive(Debug)]
pub struct VaultDecl {
    /// Qualified vault name; its module part names the declaring addon.
    pub name: &'static str,
    /// Group allowed to administer this vault.
    pub steward_group: &'static str,
    /// Group eligible to hold a member's copy of the key.
    pub member_group: &'static str,
    /// Shipped access grants suspended while this vault is active.
    pub suspended_rules: &'static [&'static str],
}

#[cfg(not(target_family = "wasm"))]
#[linkme::distributed_slice]
/// Vaults contributed by the addons linked into this binary.
pub static VAULTS: [VaultDecl];

pub(crate) fn compose(
    addons: &[&AddonDescriptor],
    models: &[ModelSpec],
) -> Result<BTreeMap<&'static str, &'static VaultDecl>> {
    #[cfg(not(target_family = "wasm"))]
    let declarations = &VAULTS[..];
    #[cfg(target_family = "wasm")]
    let declarations: &[VaultDecl] = &[];

    fn valid(name: &str) -> bool {
        name.len() <= 128
            && name.split_once('.').is_some_and(|(module, id)| {
                crate::ident::is_valid_pg_name(module) && crate::ident::is_valid_pg_name(id)
            })
    }
    let mut vaults = BTreeMap::new();
    for decl in declarations {
        let Some((addon, _)) = decl.name.split_once('.') else {
            return Err(Error::programming(
                "vault declaration must name addon.vault",
            ));
        };
        if !addons.iter().any(|a| a.name == addon) {
            continue;
        }
        if ![decl.name, decl.steward_group, decl.member_group]
            .into_iter()
            .all(valid)
        {
            return Err(Error::programming(format!(
                "invalid vault or group declaration for '{}'",
                decl.name
            )));
        }
        if vaults.insert(decl.name, decl).is_some() {
            return Err(Error::programming(format!(
                "duplicate vault declaration '{}'",
                decl.name
            )));
        }
    }
    for model in models {
        for field in &model.fields {
            if let Some(vault) = field.vault
                && !vaults.contains_key(vault)
            {
                return Err(Error::programming(format!(
                    "{}.{} names undeclared vault '{vault}'",
                    model.name, field.name
                )));
            }
        }
    }
    Ok(vaults)
}
