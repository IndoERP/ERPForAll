// SPDX-License-Identifier: MIT OR Apache-2.0
//! Parse the shipped menus with the same schema checks used by module upgrades.

#[test]
fn purchase_request_menu_uses_installable_data_xml() -> Result<(), erp_data::ParseError> {
    let file = "views/purchase_views.xml";
    let xml = include_str!("../../../addons/purchase/views/purchase_views.xml");
    erp_data::parse_xml_str(xml, file, "purchase", false)?;
    Ok(())
}
