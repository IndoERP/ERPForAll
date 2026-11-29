// SPDX-License-Identifier: MIT OR Apache-2.0
//! A campaign line is the price rule. Both simulations and receipt posting evaluate it directly.
erp_sdk::addon!(
    name = "promotion",
    exact_only = true,
    depends = ["base", "web", "product"]
);
mod engine;
mod models;
mod service;
mod simulation;
