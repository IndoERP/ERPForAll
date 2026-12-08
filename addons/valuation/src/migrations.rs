// SPDX-License-Identifier: MIT OR Apache-2.0
//! Upgrade steps.
use erp_sdk::migrations::SemverVersion;
use erp_sdk::{Result, Transaction};

/// 1.7 takes no admission lock, so its wait is no longer a parameter: a stored value would be a
/// key nothing declares.
#[erp_sdk::migration(addon = "valuation", version = "1.7", stage = post)]
async fn forget_admission_lock_wait(tx: &mut Transaction, _from: &SemverVersion) -> Result<()> {
    tx.execute(
        "DELETE FROM ir_config_parameter WHERE key = 'valuation.admission_lock_timeout_ms'",
        &[],
    )
    .await?;
    Ok(())
}
