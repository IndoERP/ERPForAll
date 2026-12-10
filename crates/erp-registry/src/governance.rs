// SPDX-License-Identifier: MIT OR Apache-2.0
//! Addon declarations for host-enabled access protection.
use std::collections::{BTreeMap, BTreeSet};

use crate::{AddonDescriptor, ModelSpec};

/// A native addon's governed groups (each with the group managing its members), and whether
/// the models it defines are governed. Extending an unrelated model does not govern it.
pub struct GovernanceDecl {
    /// Installing addon.
    pub addon: &'static str,
    /// Group external id and its steward group's external id.
    pub groups: &'static [(&'static str, &'static str)],
    /// Govern the models this addon defines.
    pub models: bool,
}

/// Native declarations linked into this binary. A registry selects its installed addons.
#[cfg(not(target_family = "wasm"))]
#[linkme::distributed_slice]
pub static GOVERNANCE: [GovernanceDecl];

/// Governance flags compiled when a registry is composed.
#[derive(Debug, Default)]
pub struct Governance {
    groups: BTreeMap<&'static str, &'static str>,
    models: BTreeSet<&'static str>,
    fields: BTreeMap<&'static str, BTreeSet<&'static str>>,
}

impl Governance {
    pub(crate) fn compose(addons: &[&AddonDescriptor], models: &[ModelSpec]) -> Self {
        #[cfg(not(target_family = "wasm"))]
        let declarations = &GOVERNANCE[..];
        #[cfg(target_family = "wasm")]
        let declarations: &[GovernanceDecl] = &[];
        let installed: BTreeSet<_> = addons.iter().map(|a| a.name).collect();
        let mut owners = BTreeSet::new();
        let mut result = Self::default();
        for d in declarations.iter().filter(|d| installed.contains(d.addon)) {
            result.groups.extend(d.groups.iter().copied());
            if d.models {
                owners.insert(d.addon);
            }
        }
        for model in models {
            if model.mro.iter().any(|d| {
                d.name == model.name && !d.inherit.contains(&d.name) && owners.contains(d.addon)
            }) {
                result.models.insert(model.name);
            }
            for f in &model.fields {
                if f.groups.is_some_and(|s| {
                    s.split(',')
                        .any(|g| result.groups.contains_key(g.trim().trim_start_matches('!')))
                }) {
                    result.fields.entry(model.name).or_default().insert(f.name);
                }
            }
        }
        result
    }

    /// Governed group and steward identities, in stable order.
    pub fn groups(&self) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
        self.groups
            .iter()
            .map(|(&group, &steward)| (group, steward))
    }
    /// Whether the model is declared governed.
    pub fn is_model(&self, model: &str) -> bool {
        self.models.contains(model)
    }
    /// Whether a field declares a restriction naming a governed group.
    pub fn is_field(&self, model: &str, field: &str) -> bool {
        self.fields
            .get(model)
            .is_some_and(|fields| fields.contains(field))
    }
}
