// SPDX-License-Identifier: MIT OR Apache-2.0
//! Network-scoped member balances and receipt-backed benefits.
erp_sdk::addon!(
    name = "membership",
    exact_only = true,
    depends = ["base", "web", "contacts", "stock", "account"]
);
mod expiry;
pub use expiry::job_kinds;
mod ledger;
mod models;
mod policy;
mod rewards;
mod settlement;
mod setup;
mod vouchers;
