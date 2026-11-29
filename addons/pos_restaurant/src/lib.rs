// SPDX-License-Identifier: MIT OR Apache-2.0
//! Restaurant operations on a single retail receipt.
erp_sdk::addon!(
    name = "pos_restaurant",
    exact_only = true,
    depends = ["base", "point_of_sale"]
);

mod bills;
mod checkout;
mod configuration;
mod kitchen;
mod models;
mod service;
mod terminal;
