// SPDX-License-Identifier: MIT OR Apache-2.0
//! Employee payroll with exact arithmetic and company-scoped, auditable batches.
erp_sdk::addon!(
    name = "hr_payroll",
    depends = ["base", "web", "hr", "hr_leave"]
);
mod approval;
pub mod engine;
mod jobs;
mod migrations;
mod models;
mod rules;
mod workflow;
pub use jobs::job_kinds;
