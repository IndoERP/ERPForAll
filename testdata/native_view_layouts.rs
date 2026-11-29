// SPDX-License-Identifier: MIT OR Apache-2.0
//! Exercise shipped XML with the installer, view inheritance, and native web renderer, offline.
use erp_data::{DataOperation, FieldValue, parse_xml_str};
use erp_sdk::Registry;
use erp_views::{OwnerBoundViewTypes, ViewCatalogue, ViewDescriptor};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    sync::Arc,
};

pub fn check(
    registry: Registry,
    sources: &[(&str, &str, &str)],
    expected_views: usize,
) -> Result<(), Box<dyn Error>> {
    let registry = Arc::new(registry);
    let renderers = OwnerBoundViewTypes::bind(
        Arc::clone(&registry),
        &erp_addon_web::view_type_contributions(),
    )?;
    let mut ids = BTreeMap::new();
    let mut views = Vec::new();
    let mut roots = Vec::new();
    let mut groups = BTreeSet::new();
    for &(addon, path, xml) in sources {
        for operation in parse_xml_str(xml, path, addon, false)? {
            let DataOperation::Record(record) = operation else {
                continue;
            };
            if record.model() == "res.groups" {
                groups.insert(
                    record
                        .id()
                        .ok_or("Missing group XML ID")?
                        .complete_name(addon),
                );
            }
            if record.model() != "ir.ui.view" {
                continue;
            }
            let xid = record.id().ok_or("Missing view XML ID")?;
            let name = xid.complete_name(addon);
            let field = |key| record.field(key).map(|f| f.value());
            let (Some(FieldValue::Xml(arch)), Some(FieldValue::Text(model))) =
                (field("arch"), field("model"))
            else {
                return Err(format!("Missing arch or model on {name}").into());
            };
            let id = i64::try_from(views.len())? + 1;
            let mut view = ViewDescriptor::new(id, &name, model, arch);
            if let Some(FieldValue::Ref(parent)) = field("inherit_id") {
                let parent = parent.complete_name(addon);
                view = view.extension_of(
                    *ids.get(&parent)
                        .ok_or_else(|| format!("Missing parent {parent} of {name}"))?,
                );
            } else {
                roots.push((id, name.clone(), model.clone()));
            }
            ids.insert(name, id);
            views.push(view);
        }
    }

    assert_eq!(views.len(), expected_views, "Expected all shipped views");
    let catalogue = ViewCatalogue::new(views)?;
    let mut applied = BTreeSet::new();
    let mut errors = Vec::new();
    for (id, name, model) in roots {
        let combined = catalogue.combine(id).map_err(|e| format!("{name}: {e}"))?;
        applied.extend(combined.applied_view_ids().iter().copied());
        let arch = combined.arch();
        for group in erp_views::validate::group_refs(arch)? {
            if !groups.contains(group) {
                return Err(format!("{name} references unknown group {group}").into());
            }
        }
        let kind = arch.root().tag();
        let spec = registry
            .model(&model)
            .ok_or_else(|| format!("Missing model {model}"))?;
        let (_, decl) = renderers
            .declarations()
            .find(|(_, decl)| decl.key() == kind)
            .ok_or_else(|| format!("Missing renderer for {kind}"))?;
        for dashboard in arch.root().children().filter(|n| n.tag() == "dashboard") {
            erp_views::validate_dashboard(dashboard, spec).map_err(|e| format!("{name}: {e}"))?;
        }
        if let Err(e) = erp_addon_web::metadata_test_support::test_native_layout(arch, spec, decl) {
            errors.push(format!("{name}: {e}"));
        }
    }
    assert_eq!(applied.len(), expected_views, "Unapplied inherited view");
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}
