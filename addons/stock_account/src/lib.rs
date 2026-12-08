// SPDX-License-Identifier: MIT OR Apache-2.0
//! Addon `stock_account` for ERPForAll.
//!
//! The bridge between stock and accounting: the costing method choice, the Value column of the
//! Stock Report and the value check of bundle transfers. Inventory costs themselves are kept by
//! the optional `valuation` addon.

erp_sdk::addon!(
    name = "stock_account",
    exact_only = true,
    depends = ["base", "stock", "account", "reporting"]
);

pub mod history_guards;

mod bundle;
mod cost_policy;
mod migrations;
mod report_value;
