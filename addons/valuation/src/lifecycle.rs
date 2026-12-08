// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keep the addon installed while posted inventory history must be retained.
use erp_sdk::sql_uninstall::{SqlGuardRead, SqlUninstallGuard, SqlUninstallGuardManifest};
use erp_sdk::{BoxFuture, Result};

/// Guard inventory checked by module lifecycle.
pub static MANIFEST: SqlUninstallGuardManifest =
    SqlUninstallGuardManifest::new("valuation", &["inventory_accounting_history"]);

const FINANCIAL_EVIDENCE: &[&str] = &[
    "stock.cost.distribution",
    "stock.cost.bill.clearing",
    "stock.cost.publication",
    "stock.cost.allowance",
];
#[erp_sdk::sql_uninstall::linkme::distributed_slice(erp_sdk::sql_uninstall::SQL_UNINSTALL_GUARDS)]
#[linkme(crate = erp_sdk::sql_uninstall::linkme)]
static FINANCIAL_HISTORY: SqlUninstallGuard = SqlUninstallGuard::new(
    "valuation",
    "inventory_accounting_history",
    FINANCIAL_EVIDENCE,
    "inventory_accounting_history",
    "Posted inventory and purchase clearing history must be retained for audit.",
    financial_history,
);
fn financial_history<'a>(read: &'a mut SqlGuardRead<'_>) -> BoxFuture<'a, Result<u64>> {
    Box::pin(async move {
        for model in FINANCIAL_EVIDENCE {
            let count = read.count_all(model).await?;
            if count > 0 {
                return Ok(count);
            }
        }
        Ok(0)
    })
}
