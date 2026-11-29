// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use erp_sdk::views::DescriptionBuilder;
use erp_sdk::views::wire::{GanttScale, ViewIdentity, ViewNode, ViewType};

fn field(name: &str) -> Option<&'static FieldType> {
    match name {
        "began" | "finished" => Some(&FieldType::Datetime),
        "first_date" | "last_date" => Some(&FieldType::Date),
        "task" => Some(&FieldType::Char { size: None }),
        "details" => Some(&FieldType::Text),
        _ => None,
    }
}

#[test]
fn interval_models_can_publish_typed_gantt_views() -> Result<(), Box<dyn std::error::Error>> {
    let view = Gantt::parse(
        [
            ("date_start", "began"),
            ("date_stop", "finished"),
            ("default_group_by", "task"),
            ("label_field", "details"),
            ("color", "task"),
            ("string", "Milestones"),
        ],
        field,
    )?;
    let decl = declaration()?;
    let budget = DescriptionBudget::new();
    let payload = DescriptionBuilder::new(decl.schema(), &budget)
        .build(|v| view.write("construction.project", v))?;
    let id = ViewIdentity::Generated {};
    let view = payload
        .builtin_view(id, ViewType::Gantt, "web.gantt", &budget)?
        .into_parts()
        .0;
    let [
        ViewNode::Gantt {
            date_start,
            date_stop,
            group_by: Some(group),
            label_field: Some(label),
            color: Some(color),
            default_scale: GanttScale::Week,
            expand_groups: false,
            create: true,
            ..
        },
    ] = view.nodes.as_slice()
    else {
        panic!("expected a single writable week timeline");
    };
    assert_eq!(date_start.name, "began");
    assert_eq!(date_stop.name, "finished");
    assert_eq!(group.name, "task");
    assert_eq!(label.name, "details");
    assert_eq!(color.model, "construction.project");
    assert!(
        Gantt::parse(
            [
                ("date_start", "first_date"),
                ("date_stop", "last_date"),
                ("default_scale", "month")
            ],
            field
        )
        .is_ok()
    );
    Ok(())
}

#[test]
fn a_resource_timeline_can_include_empty_lanes_and_disable_creation() -> ViewResult<()> {
    let relation = FieldType::Many2one {
        comodel: "planning.resource".into(),
        ondelete: erp_sdk::OnDelete::Restrict,
    };
    let view = Gantt::parse(
        [
            ("date_start", "began"),
            ("date_stop", "finished"),
            ("default_group_by", "resource_id"),
            ("expand_groups", "1"),
            ("create", "False"),
        ],
        |name| match name {
            "resource_id" => Some(&relation),
            _ => field(name),
        },
    )?;
    assert!(view.expand);
    assert!(!view.create);
    Ok(())
}

#[test]
fn rejects_mixed_or_missing_fields_and_unsupported_controls() {
    for extra in [
        ("label_field", "began"),
        ("color", "missing"),
        ("default_group_by", "details"),
        ("expand_groups", "1"),
        ("expand_groups", "context"),
        ("create", "context"),
        ("default_scale", "year"),
        ("on_click", "custom"),
    ] {
        assert!(
            Gantt::parse(
                [("date_start", "began"), ("date_stop", "finished"), extra],
                field
            )
            .is_err()
        );
    }
    for dates in [
        [("date_start", "began"), ("date_stop", "began")],
        [("date_start", "began"), ("date_stop", "last_date")],
        [("date_start", "missing"), ("date_stop", "finished")],
        [("date_start", "task"), ("date_stop", "details")],
    ] {
        assert!(Gantt::parse(dates, field).is_err());
    }
}
