// SPDX-License-Identifier: MIT OR Apache-2.0
#[path = "../../../testdata/native_view_layouts.rs"]
#[allow(dead_code, reason = "shared fixture also supports complete XML files")]
mod native_view_layouts;

#[test]
fn recurring_and_issued_period_views_render() -> Result<(), Box<dyn std::error::Error>> {
    let registry = erp_sdk::RegistryBuilder::new([
        &erp_addon_base::ADDON,
        &erp_addon_web::ADDON,
        &erp_addon_uom::ADDON,
        &erp_addon_product::ADDON,
        &erp_addon_analytic::ADDON,
        &erp_addon_account::ADDON,
    ])
    .require_sql_objects([&erp_addon_account::reconcile::history_guard::MANIFEST])
    .build()?;
    native_view_layouts::check(
        registry,
        &[(
            "account",
            "views/account_recurring_views.xml",
            include_str!("../../../addons/account/views/account_recurring_views.xml"),
        )],
        9,
    )
}

/// The service period on invoice lines, the Deferrals button and the company's deferral policy.
#[test]
fn deferral_fields_render_on_the_invoice_and_company_forms()
-> Result<(), Box<dyn std::error::Error>> {
    let registry = erp_sdk::RegistryBuilder::new([
        &erp_addon_base::ADDON,
        &erp_addon_web::ADDON,
        &erp_addon_uom::ADDON,
        &erp_addon_product::ADDON,
        &erp_addon_analytic::ADDON,
        &erp_addon_account::ADDON,
    ])
    .require_sql_objects([&erp_addon_account::reconcile::history_guard::MANIFEST])
    .build()?;
    let views = [
        "account.view_invoice_line_list",
        "account.view_invoice_line_form",
        "account.view_invoice_form",
        "account.company_accounting_form",
    ];
    native_view_layouts::check_matching(
        registry,
        &[
            (
                "base",
                "data/bootstrap_groups.xml",
                include_str!("../../../addons/base/data/bootstrap_groups.xml"),
            ),
            (
                "account",
                "security/account_security.xml",
                include_str!("../../../addons/account/security/account_security.xml"),
            ),
            (
                "account",
                "views/account_invoice_views.xml",
                include_str!("../../../addons/account/views/account_invoice_views.xml"),
            ),
            (
                "account",
                "views/res_company_views.xml",
                include_str!("../../../addons/account/views/res_company_views.xml"),
            ),
        ],
        views.len(),
        |name| views.contains(&name),
    )
}
