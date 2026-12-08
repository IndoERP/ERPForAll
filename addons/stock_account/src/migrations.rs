// SPDX-License-Identifier: MIT OR Apache-2.0
//! Upgrade steps of the addon.
use erp_sdk::migrations::SemverVersion;
use erp_sdk::{Result, Transaction};

/// The valuation source table drew its ids from a sequence of its own, which did not go with
/// the table the upgrade dropped. `RESTRICT`: anything still drawing from it stops the upgrade.
#[erp_sdk::migration(addon = "stock_account", version = "1.11", stage = post)]
async fn drop_valuation_source_sequence(tx: &mut Transaction, _from: &SemverVersion) -> Result<()> {
    tx.execute("DROP SEQUENCE IF EXISTS stk_value_source_seq RESTRICT", &[])
        .await?;
    Ok(())
}
