// SPDX-License-Identifier: MIT OR Apache-2.0
//! Check shipped shift views, menus and bookmark targets through the XML readers, without a DB.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]

use erp_data::{DataOperation, FieldValue, GroupCommand, RecordOp, XmlId, parse_xml_str};
use erp_views::{ViewCatalogue, ViewDescriptor};

const VIEWS: &str = include_str!("../../../addons/hr/views/hr_shift_views.xml");
const MENUS: &str = include_str!("../../../addons/hr/views/hr_menus.xml");

fn record<'a>(operations: &'a [DataOperation], id: &str) -> &'a RecordOp {
    operations
        .iter()
        .find_map(|op| match op {
            DataOperation::Record(row) if row.id().is_some_and(|x| x.name() == id) => Some(row),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing record {id}"))
}

fn shift_view(operations: &[DataOperation], id: &str) -> erp_views::CombinedView {
    let view = record(operations, id);
    assert_eq!(view.model(), "ir.ui.view");
    assert_eq!(
        view.field("model").unwrap().value(),
        &FieldValue::Text("hr.employee.shift".into())
    );
    let FieldValue::Xml(xml) = view.field("arch").unwrap().value() else {
        panic!("expected XML view architecture for {id}")
    };
    ViewCatalogue::new(vec![ViewDescriptor::new(1, id, "hr.employee.shift", xml)])
        .unwrap()
        .combine(1)
        .unwrap()
}

#[test]
fn gantt_groups_shift_intervals_by_employee() {
    let views = parse_xml_str(VIEWS, "hr_shift_views.xml", "hr", false).unwrap();
    let combined = shift_view(&views, "shift_gantt");
    let node = combined.arch().root();
    assert_eq!(node.tag(), "gantt");
    for (name, value) in [
        ("date_start", "start_at"),
        ("date_stop", "end_at"),
        ("default_group_by", "employee_id"),
    ] {
        assert_eq!(node.attr(name), Some(value), "{name}");
    }
}

#[test]
fn calendar_is_first_and_consumes_shift_bounds_and_employee_filter() {
    let views = parse_xml_str(VIEWS, "hr_shift_views.xml", "hr", false).unwrap();
    let action = record(&views, "shift_window");
    assert_eq!(action.model(), "ir.actions.act_window");
    assert_eq!(
        action.field("res_model").unwrap().value(),
        &FieldValue::Text("hr.employee.shift".into())
    );
    assert_eq!(
        action.field("view_mode").unwrap().value(),
        &FieldValue::Text("calendar,gantt,list,form".into())
    );
    assert!(
        matches!(action.field("search_view_id").unwrap().value(), FieldValue::Ref(x) if x.name() == "shift_search")
    );
    for (mode, position) in [("calendar", "1"), ("gantt", "2")] {
        let binding = record(&views, &format!("shift_window_{mode}"));
        assert_eq!(binding.model(), "ir.actions.act_window.view");
        assert!(
            matches!(binding.field("act_window_id").unwrap().value(), FieldValue::Ref(x) if x.name() == "shift_window")
        );
        assert!(
            matches!(binding.field("view_id").unwrap().value(), FieldValue::Ref(x) if x.name() == format!("shift_{mode}"))
        );
        assert_eq!(
            binding.field("view_mode").unwrap().value(),
            &FieldValue::Text(mode.into())
        );
        assert!(
            matches!(binding.field("sequence").unwrap().value(), FieldValue::Eval{expr,..} if expr.as_str() == position)
        );
    }

    let combined = shift_view(&views, "shift_calendar");
    let node = combined.arch().root();
    assert_eq!(node.tag(), "calendar");
    for (name, value) in [
        ("date_start", "start_at"),
        ("date_stop", "end_at"),
        ("color", "employee_id"),
        ("mode", "week"),
    ] {
        assert_eq!(node.attr(name), Some(value), "{name}");
    }
    assert!(node.children().any(|field| field.tag() == "field"
        && field.attr("name") == Some("employee_id")
        && matches!(field.attr("filters"), Some("1" | "true"))));
}

#[test]
fn original_schedule_menu_opens_the_native_window_and_preserves_the_legacy_action() {
    let ops = parse_xml_str(MENUS, "hr_menus.xml", "hr", false).unwrap();
    let menu = ops
        .iter()
        .find_map(|op| match op {
            DataOperation::MenuItem(row) if row.id().name() == "shift_roster_menu" => Some(row),
            _ => None,
        })
        .expect("old menu external ID must survive upgrades");
    assert_eq!(menu.parent().map(XmlId::name), Some("hr_menu_root"));
    assert_eq!(menu.action().map(XmlId::name), Some("shift_window"));
    assert_ne!(menu.active(), Some(false));
    assert!(
        matches!(menu.groups(), [GroupCommand::Link(id)] if id.to_string() == "base.group_user")
    );
    let schedule_entries = ops
        .iter()
        .filter(|op| {
            let DataOperation::MenuItem(row) = op else {
                return false;
            };
            row.active() != Some(false)
                && matches!(
                    row.action().map(XmlId::name),
                    Some("shift_window" | "shift_roster_action")
                )
        })
        .count();
    assert_eq!(
        schedule_entries, 1,
        "there is one visible schedule destination"
    );
    let views = parse_xml_str(VIEWS, "hr_shift_views.xml", "hr", false).unwrap();
    let legacy = record(&views, "shift_roster_action");
    assert_eq!(legacy.model(), "ir.actions.client");
    assert_eq!(
        legacy.field("tag").unwrap().value(),
        &FieldValue::Text("hr.shift_roster".into())
    );
}
