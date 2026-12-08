// SPDX-License-Identifier: MIT OR Apache-2.0
#[path = "../../../testdata/native_view_layouts.rs"]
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
        5,
    )
}
