// SPDX-License-Identifier: MIT OR Apache-2.0
//! The native addons the `erp` binary links: one list for the serving node, the lifecycle
//! commands and the identity receipts (`names.rs`, read by `build.rs`).
use erp_registry::AddonDescriptor;

mod names;
pub use names::{DECLARED_ONLY, LINKED, NOT_LINKED};

/// Return the native composition, including report-provider contributions shipped by the host.
pub fn descriptors() -> crate::error::Result<&'static [&'static AddonDescriptor]> {
    erp_manufacturing_report_provider::verify_registration()
        .map_err(|err| crate::error::CliError::Execution(err.to_string()))?;
    Ok(DESCRIPTORS)
}

/// The descriptors of [`LINKED`], in the same order. Every native composition site passes
/// these and [`SQL_MANIFESTS`] to the module-system builder.
pub static DESCRIPTORS: &[&AddonDescriptor] =
    include!(concat!(env!("OUT_DIR"), "/linked_addon_descriptors.rs"));

/// Expected SQL registrations of native addons; independent of the linked declarations.
pub static SQL_MANIFESTS: &[&erp_registry::SqlObjectManifest] = &[
    &erp_addon_account::reconcile::history_guard::MANIFEST,
    &erp_addon_stock::schema_guards::MANIFEST,
    &erp_addon_helpdesk::BRIDGE_SQL,
    &erp_addon_helpdesk_project::SQL_MANIFEST,
    &erp_addon_helpdesk_sale::SQL_MANIFEST,
    &erp_addon_helpdesk_stock::SQL_MANIFEST,
    &erp_addon_helpdesk_account::SQL_MANIFEST,
    &erp_addon_stock_account::history_guards::MANIFEST,
    &erp_addon_valuation::MANIFEST,
    &erp_addon_account_reporting::schema::MANIFEST,
];

/// Expected lifecycle guards for native addons linked by this host.
pub static UNINSTALL_MANIFESTS: &[&erp_modules::sql_uninstall::SqlUninstallGuardManifest] = &[
    &erp_addon_account::reconcile::history_guard::UNINSTALL,
    &erp_addon_valuation::lifecycle::MANIFEST,
];
