// SPDX-License-Identifier: MIT OR Apache-2.0
//! Parse the shipped menus with the same schema checks used by module upgrades.

#[test]
fn attendance_menus_use_installable_data_xml() -> Result<(), erp_data::ParseError> {
    let file = "views/hr_menus.xml";
    let xml = include_str!("../../../addons/hr/views/hr_menus.xml");
    erp_data::parse_xml_str(xml, file, "hr", false)?;
    Ok(())
}

#[path = "../../../testdata/native_view_layouts.rs"]
mod native_view_layouts;

#[test]
fn attendance_views_render_with_the_native_contract() -> Result<(), Box<dyn std::error::Error>> {
    let registry = erp_sdk::RegistryBuilder::new([
        &erp_addon_base::ADDON,
        &erp_addon_web::ADDON,
        &erp_addon_web_gantt::ADDON,
        &erp_addon_mail::ADDON,
        &erp_addon_hr::ADDON,
    ])
    .build()?;
    native_view_layouts::check(
        registry,
        &[
            (
                "hr",
                "security/hr_security.xml",
                include_str!("../../../addons/hr/security/hr_security.xml"),
            ),
            (
                "hr",
                "views/hr_attendance_views.xml",
                include_str!("../../../addons/hr/views/hr_attendance_views.xml"),
            ),
        ],
        5,
    )
}
