// SPDX-License-Identifier: MIT OR Apache-2.0
//! Grouped timelines over stored dates or datetimes. Access to every field is checked by the host.

use erp_sdk::FieldType;
use erp_sdk::prelude::*;
use erp_sdk::views::{
    CheckedViewInput, DescriptionBudget, DescriptionValue, DescriptionValueBuilder,
    MetadataFieldSet, ViewError, ViewResult, ViewTypeContribution, ViewTypeDecl, gantt_schema,
};

erp_sdk::addon!(
    name = "web_gantt",
    exact_only = true,
    depends = ["base", "web"]
);
erp_sdk::model_ref!(pub View = "ir.ui.view");
erp_sdk::model_ref!(pub ActionView = "ir.actions.act_window.view");

#[extend(View, addon = "web_gantt")]
pub struct GanttViewType {
    #[field(selection, selection_add = [("gantt", "Gantt")], ondelete = [("gantt", "cascade")])]
    pub r#type: Option<Arc<str>>,
}

#[extend(ActionView, addon = "web_gantt")]
pub struct GanttActionViewType {
    #[field(selection, selection_add = [("gantt", "Gantt")], ondelete = [("gantt", "cascade")])]
    pub view_mode: Option<Arc<str>>,
}

fn invalid(message: impl Into<String>) -> ViewError {
    ViewError::InvalidDescription(message.into())
}

fn boolean(attribute: &str, value: &str) -> ViewResult<bool> {
    match value {
        "1" | "true" | "True" => Ok(true),
        "0" | "false" | "False" => Ok(false),
        _ => Err(invalid(format!(
            "Gantt {attribute} must be a literal boolean."
        ))),
    }
}

struct Gantt<'a> {
    start: &'a str,
    stop: &'a str,
    group_by: Option<&'a str>,
    label_field: Option<&'a str>,
    color: Option<&'a str>,
    label: Option<&'a str>,
    scale: &'a str,
    expand: bool,
    create: bool,
}

impl<'a> Gantt<'a> {
    fn parse<'b>(
        attributes: impl IntoIterator<Item = (&'a str, &'a str)>,
        field_type: impl Fn(&str) -> Option<&'b FieldType>,
    ) -> ViewResult<Self> {
        let mut start = None;
        let mut stop = None;
        let mut group_by = None;
        let mut label_field = None;
        let mut color = None;
        let mut label = None;
        let mut scale = "week";
        let mut expand = false;
        let mut create = true;
        for (key, value) in attributes {
            match key {
                "date_start" => start = Some(value),
                "date_stop" => stop = Some(value),
                "default_group_by" => group_by = Some(value),
                "label_field" => label_field = Some(value),
                "color" => color = Some(value),
                "string" => label = Some(value),
                "default_scale" if matches!(value, "day" | "week" | "month") => scale = value,
                "default_scale" => {
                    return Err(invalid("Gantt default_scale must be day, week or month."));
                }
                "create" => create = boolean(key, value)?,
                "expand_groups" => expand = boolean(key, value)?,
                _ => return Err(invalid(format!("Unsupported Gantt attribute '{key}'."))),
            }
        }
        let start = start.ok_or_else(|| invalid("Gantt requires date_start."))?;
        let stop = stop.ok_or_else(|| invalid("Gantt requires date_stop."))?;
        if start == stop
            || !matches!(
                field_type(start),
                Some(FieldType::Date | FieldType::Datetime)
            )
            || field_type(start) != field_type(stop)
        {
            return Err(invalid(
                "Gantt date_start and date_stop require distinct stored fields of the same date or datetime type.",
            ));
        }
        for (key, field) in [("default_group_by", group_by), ("color", color)] {
            if let Some(name) = field
                && !matches!(
                    field_type(name),
                    Some(
                        FieldType::Many2one { .. }
                            | FieldType::Selection { .. }
                            | FieldType::Char { .. }
                    )
                )
            {
                return Err(invalid(format!(
                    "Gantt {key} '{name}' must be a stored many2one, selection or char field."
                )));
            }
        }
        if let Some(name) = label_field
            && !matches!(
                field_type(name),
                Some(FieldType::Char { .. } | FieldType::Text)
            )
        {
            return Err(invalid(format!(
                "Gantt label_field '{name}' must be a stored text or char field."
            )));
        }
        if expand
            && !matches!(
                group_by.and_then(&field_type),
                Some(FieldType::Many2one { .. })
            )
        {
            return Err(invalid(
                "Gantt group expansion requires a stored many2one grouping field.",
            ));
        }
        Ok(Self {
            start,
            stop,
            group_by,
            label_field,
            color,
            label,
            scale,
            expand,
            create,
        })
    }

    fn write(
        &self,
        model: &str,
        output: DescriptionValueBuilder<'_>,
    ) -> ViewResult<DescriptionValue> {
        output.object(|object| {
            object.set("root", |v| v.integer(0))?;
            object.set("nodes", |values| {
                values.array(1, |_, v| {
                    v.variant("gantt", |v| {
                        v.object(|node| {
                            for (slot, field) in [
                                ("date_start", Some(self.start)),
                                ("date_stop", Some(self.stop)),
                                ("group_by", self.group_by),
                                ("label_field", self.label_field),
                                ("color", self.color),
                            ] {
                                if let Some(field) = field {
                                    node.set(slot, |v| v.field_handle(model, field))?;
                                }
                            }
                            if let Some(label) = self.label {
                                node.set("label", |v| v.text(label))?;
                            }
                            node.set("default_scale", |v| v.text(self.scale))?;
                            node.set("create", |v| v.boolean(self.create))?;
                            node.set("expand_groups", |v| v.boolean(self.expand))
                        })
                    })
                })
            })
        })
    }
}

fn gantt<'a>(input: &'a CheckedViewInput<'_>) -> ViewResult<Gantt<'a>> {
    let root = input
        .root()
        .ok_or_else(|| invalid("Gantt root unavailable."))?;
    if root.tag() != "gantt" || root.children().next().is_some() || !root.text().trim().is_empty() {
        return Err(invalid(
            "Gantt requires a single <gantt> root without text or children.",
        ));
    }
    Gantt::parse(root.attributes(), |name| {
        input
            .field_spec(name)
            .filter(|spec| spec.has_column())
            .map(|spec| &spec.ty)
    })
}

fn validate(input: &CheckedViewInput<'_>, budget: &DescriptionBudget) -> ViewResult<()> {
    budget.check()?;
    gantt(input).map(drop)
}

fn build(
    input: &CheckedViewInput<'_>,
    output: DescriptionValueBuilder<'_>,
) -> ViewResult<DescriptionValue> {
    gantt(input)?.write(input.root_model(), output)
}

fn declaration() -> ViewResult<ViewTypeDecl> {
    ViewTypeDecl::builder("web_gantt", "gantt")
        .wire_major(1)
        .renderer("web.gantt")
        .schema(&gantt_schema()?)
        .validator(validate)
        .builder(build)
        .metadata_fields(MetadataFieldSet::builder().arch_references().finish()?)
        .methods(&[])
        .finish()
}

/// Activate the timeline provider when this addon is installed in the target database.
pub fn view_type_contributions() -> [ViewTypeContribution; 1] {
    [ViewTypeContribution::new(&ADDON, &[declaration])]
}

#[cfg(test)]
mod tests;
