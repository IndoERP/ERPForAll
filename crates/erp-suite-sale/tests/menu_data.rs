// SPDX-License-Identifier: MIT OR Apache-2.0
//! Parse the shipped menus with the same schema checks used by module upgrades.

#[test]
fn purchase_request_menu_uses_installable_data_xml() -> Result<(), erp_data::ParseError> {
    let file = "views/purchase_views.xml";
    let xml = include_str!("../../../addons/purchase/views/purchase_views.xml");
    erp_data::parse_xml_str(xml, file, "purchase", false)?;
    Ok(())
}

#[path = "../../../testdata/native_view_layouts.rs"]
mod native_view_layouts;

#[test]
fn purchase_request_and_budget_source_views_render_with_the_native_contract()
-> Result<(), Box<dyn std::error::Error>> {
    let registry = erp_sdk::RegistryBuilder::new([
        &erp_addon_base::ADDON,
        &erp_addon_web::ADDON,
        &erp_addon_reporting::ADDON,
        &erp_addon_uom::ADDON,
        &erp_addon_product::ADDON,
        &erp_addon_analytic::ADDON,
        &erp_addon_account::ADDON,
        &erp_addon_purchase::ADDON,
    ])
    .require_sql_objects([&erp_addon_account::reconcile::history_guard::MANIFEST])
    .build()?;
    native_view_layouts::check(
        registry,
        &[
            (
                "account",
                "security/account_security.xml",
                include_str!("../../../addons/account/security/account_security.xml"),
            ),
            (
                "purchase",
                "security/purchase_security.xml",
                include_str!("../../../addons/purchase/security/purchase_security.xml"),
            ),
            (
                "account",
                "views/account_budget_views.xml",
                include_str!("../../../addons/account/views/account_budget_views.xml"),
            ),
            (
                "purchase",
                "views/purchase_request_views.xml",
                include_str!("../../../addons/purchase/views/purchase_request_views.xml"),
            ),
        ],
        20,
    )
}

#[test]
fn purchasing_and_inventory_expose_one_menu_per_shared_action() -> Result<(), erp_data::ParseError>
{
    use erp_data::{DataOperation, MenuItemOp, parse_xml_str};

    fn matching(menu: &MenuItemOp, action: &str, result: &mut Vec<(String, bool)>) {
        if menu.action().is_some_and(|id| id.name() == action) {
            result.push((menu.id().name().to_owned(), menu.active().unwrap_or(true)));
        }
        for child in menu.children() {
            matching(child, action, result);
        }
    }

    for (addon, files, action, canonical, legacy) in [
        (
            "purchase",
            &[include_str!(
                "../../../addons/purchase/views/purchase_views.xml"
            )][..],
            "action_product_supplierinfo",
            "menu_purchase_supplierinfo",
            "menu_purchase_config_supplierinfo",
        ),
        (
            "stock",
            &[
                include_str!("../../../addons/stock/views/stock_menus_master.xml"),
                include_str!("../../../addons/stock/views/stock_orderpoint_views.xml"),
            ][..],
            "action_stock_orderpoint",
            "menu_stock_operations_replenishment",
            "menu_stock_orderpoint",
        ),
    ] {
        let mut menus = Vec::new();
        for xml in files {
            for op in parse_xml_str(xml, "menu.xml", addon, false)? {
                if let DataOperation::MenuItem(menu) = op {
                    matching(&menu, action, &mut menus);
                }
            }
        }
        menus.sort();
        let mut expected = [(canonical.to_owned(), true), (legacy.to_owned(), false)];
        expected.sort();
        assert_eq!(menus, expected, "{addon}.{action}");
    }
    Ok(())
}
