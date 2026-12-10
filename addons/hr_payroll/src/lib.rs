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

#[erp_sdk::__private::linkme::distributed_slice(erp_sdk::access::GOVERNANCE)]
#[linkme(crate = erp_sdk::__private::linkme)]
static ACCESS_PROTECTION: erp_sdk::access::GovernanceDecl = erp_sdk::access::GovernanceDecl {
    addon: "hr_payroll",
    groups: &[
        (
            "hr_payroll.group_payroll_user",
            "hr_payroll.group_payroll_manager",
        ),
        (
            "hr_payroll.group_payroll_manager",
            "hr_payroll.group_payroll_manager",
        ),
    ],
    models: true,
};

#[erp_sdk::__private::linkme::distributed_slice(erp_sdk::access::VAULTS)]
#[linkme(crate = erp_sdk::__private::linkme)]
static PAYROLL_VAULT: erp_sdk::access::VaultDecl = erp_sdk::access::VaultDecl {
    name: "hr_payroll.payroll",
    steward_group: "hr_payroll.group_payroll_manager",
    member_group: "hr.group_hr_compensation",
    suspended_rules: &["hr_payroll.slip_own", "hr_payroll.line_own"],
};
