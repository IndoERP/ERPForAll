// SPDX-License-Identifier: MIT OR Apache-2.0
//! Company-specific accounting for approved payroll runs.
erp_sdk::addon!(
    name = "hr_payroll_account",
    depends = ["base", "account", "hr_payroll"]
);

use erp_sdk::prelude::*;
use std::collections::BTreeMap;
mod guards;
mod models;
mod posting;
use models::*;

fn book(
    balances: &mut BTreeMap<i64, Decimal>,
    debit: i64,
    credit: i64,
    amount: Decimal,
) -> Result<()> {
    if debit == credit {
        return Err(Error::validation(
            "Payroll debit and credit accounts must be different.",
        ));
    }
    for (id, value) in [(debit, amount), (credit, -amount)] {
        let balance = balances.entry(id).or_default();
        *balance = balance.checked_add(value).ok_or_else(|| {
            Error::validation("Payroll journal total exceeds the supported precision.")
        })?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests;

#[erp_sdk::__private::linkme::distributed_slice(erp_sdk::access::GOVERNANCE)]
#[linkme(crate = erp_sdk::__private::linkme)]
static ACCESS_PROTECTION: erp_sdk::access::GovernanceDecl = erp_sdk::access::GovernanceDecl {
    addon: "hr_payroll_account",
    groups: &[(
        "hr_payroll_account.group_payroll_finance",
        "hr_payroll.group_payroll_manager",
    )],
    models: true,
};
