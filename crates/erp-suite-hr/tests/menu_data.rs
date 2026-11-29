// SPDX-License-Identifier: MIT OR Apache-2.0
//! Parse the shipped menus with the same schema checks used by module upgrades.

#[test]
fn attendance_menus_use_installable_data_xml() -> Result<(), erp_data::ParseError> {
    let file = "views/hr_menus.xml";
    let xml = include_str!("../../../addons/hr/views/hr_menus.xml");
    erp_data::parse_xml_str(xml, file, "hr", false)?;
    Ok(())
}
