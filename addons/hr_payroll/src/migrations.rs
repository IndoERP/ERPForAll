// SPDX-License-Identifier: MIT OR Apache-2.0
//! Upgrade steps of the payroll addon.
use erp_sdk::migrations::SemverVersion;
use erp_sdk::{Result, Transaction};

/// Before 1.2 every system administrator was a Payroll Manager through a shipped implication.
/// The group records are `noupdate`, so the data file cannot withdraw the link on an upgrade.
#[erp_sdk::migration(addon = "hr_payroll", version = "1.2", stage = post)]
async fn drop_administrator_implication(tx: &mut Transaction, _from: &SemverVersion) -> Result<()> {
    tx.execute(
        "DELETE FROM res_groups_implied_rel r USING ir_model_data s, ir_model_data m \
         WHERE s.module = 'base' AND s.name = 'group_system' AND s.model = 'res.groups' \
           AND m.module = 'hr_payroll' AND m.name = 'group_payroll_manager' \
           AND m.model = 'res.groups' AND r.gid = s.res_id AND r.hid = m.res_id",
        &[],
    )
    .await?;
    Ok(())
}
