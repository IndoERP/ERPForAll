// SPDX-License-Identifier: MIT OR Apache-2.0
//! Load the same XML and native layouts that the installer and back office use. No database.
use erp_data::{DataOperation, FieldValue, parse_xml_str};
use erp_sdk::{AddonDescriptor, RegistryBuilder};
use erp_views::{OwnerBoundViewTypes, ViewCatalogue, ViewDescriptor};
use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

const CONTACTS: AddonDescriptor = AddonDescriptor {
    name: "contacts",
    depends: &["base", "web"],
    exact_only: false,
};

#[test]
fn retail_backoffice_and_demo_compose() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Arc::new(
        RegistryBuilder::new([
            &erp_addon_base::ADDON,
            &erp_addon_web::ADDON,
            &CONTACTS,
            &erp_addon_mail::ADDON,
            &erp_addon_uom::ADDON,
            &erp_addon_product::ADDON,
            &erp_addon_analytic::ADDON,
            &erp_addon_account::ADDON,
            &erp_addon_reporting::ADDON,
            &erp_addon_barcodes::ADDON,
            &erp_addon_barcodes_gs1_nomenclature::ADDON,
            &erp_addon_stock::ADDON,
            &erp_addon_web_gantt::ADDON,
            &erp_addon_hr::ADDON,
            &erp_addon_membership::ADDON,
            &erp_addon_promotion::ADDON,
            &erp_addon_point_of_sale::ADDON,
            &erp_addon_pos_restaurant::ADDON,
        ])
        .require_sql_objects([
            &erp_addon_account::reconcile::history_guard::MANIFEST,
            &erp_addon_stock::schema_guards::MANIFEST,
        ])
        .build()?,
    );
    // The catalog reads delegated variant fields and snapshots supplier / pricelist data via the ORM.
    for (name, fields) in [
        (
            "product.product",
            &[
                "active",
                "product_tmpl_id",
                "display_name",
                "taxes_id",
                "is_storable",
                "barcode",
                "uom_id",
            ][..],
        ),
        (
            "product.supplierinfo",
            &["product_tmpl_id", "product_id", "partner_id", "company_id"][..],
        ),
        (
            "product.pricelist.item",
            &["min_quantity", "base_pricelist_id", "pricelist_id"][..],
        ),
    ] {
        let model = registry
            .model(name)
            .ok_or_else(|| format!("Missing catalog model {name}"))?;
        for field in fields {
            assert!(
                model.field(field).is_some(),
                "Missing catalog field {name}.{field}"
            );
        }
    }
    let renderers =
        OwnerBoundViewTypes::bind(registry.clone(), &erp_addon_web::view_type_contributions())?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons");
    let mut layouts = 0;
    let mut view_ids = BTreeMap::new();
    let mut views = Vec::new();
    let mut errors = Vec::new();
    for addon in [
        "product",
        "stock",
        "membership",
        "promotion",
        "point_of_sale",
        "pos_restaurant",
    ] {
        for area in ["views", "security", "demo"] {
            let dir = root.join(addon).join(area);
            if !dir.exists() {
                continue;
            }
            for entry in fs::read_dir(dir)? {
                let path = entry?.path();
                if matches!(addon, "product" | "stock")
                    && !matches!(
                        path.file_name().and_then(|name| name.to_str()),
                        Some(
                            "product_template_views.xml"
                                | "product_bundle_views.xml"
                                | "bundle_availability.xml"
                                | "bundle_views.xml"
                        )
                    )
                {
                    continue;
                }
                if path.extension().and_then(|ext| ext.to_str()) != Some("xml") {
                    continue;
                }
                for op in parse_xml_str(
                    &fs::read_to_string(&path)?,
                    &path.display().to_string(),
                    addon,
                    false,
                )? {
                    let DataOperation::Record(row) = op else {
                        continue;
                    };
                    let model = registry.model(row.model()).ok_or_else(|| {
                        format!("Unknown model {} in {}", row.model(), path.display())
                    })?;
                    for f in row.fields() {
                        if model.field(f.name()).is_none() {
                            return Err(format!(
                                "Unknown {}.{} in {}",
                                model.name,
                                f.name(),
                                path.display()
                            )
                            .into());
                        }
                    }
                    if row.model() != "ir.ui.view" {
                        continue;
                    }
                    let xid = row.id().ok_or("Missing view id")?.complete_name(addon);
                    let field = |key| row.field(key).map(|f| f.value());
                    let (Some(FieldValue::Xml(arch)), Some(FieldValue::Text(model))) =
                        (field("arch"), field("model"))
                    else {
                        return Err(format!("Missing arch on {xid}").into());
                    };
                    let parent = match field("inherit_id") {
                        Some(FieldValue::Ref(xid)) => Some(xid.complete_name(addon)),
                        None => None,
                        _ => return Err(format!("Unknown parent for {xid}").into()),
                    };
                    let id = i64::try_from(views.len() + 1)?;
                    view_ids.insert(xid.clone(), id);
                    views.push((id, xid, model.clone(), arch.clone(), parent));
                }
            }
        }
    }
    let mut descriptors = Vec::new();
    for (id, xid, model, arch, parent) in &views {
        let mut descriptor = ViewDescriptor::new(*id, xid, model, arch);
        if let Some(p) = parent {
            descriptor = descriptor.extension_of(
                *view_ids
                    .get(p)
                    .ok_or_else(|| format!("Unknown view {p} inherited by {xid}"))?,
            );
        }
        descriptors.push(descriptor);
    }
    let catalogue = ViewCatalogue::new(descriptors)?;
    for (id, xid, model, _, parent) in &views {
        if parent.is_some() {
            continue;
        }
        let mut layout = catalogue.combine(*id)?;
        // get_view takes the feature guards out before lowering; the layout check sees the same.
        let _feature_guards = layout.take_feature_attributes();
        let kind = layout.arch().root().tag();
        let (_, decl) = renderers
            .declarations()
            .find(|(_, decl)| decl.key() == kind)
            .ok_or_else(|| format!("No renderer for {kind}"))?;
        let model = registry
            .model(model)
            .ok_or_else(|| format!("Missing model for {xid}"))?;
        if let Err(e) =
            erp_addon_web::metadata_test_support::test_native_layout(layout.arch(), model, decl)
        {
            errors.push(format!("{xid}: {e}"));
        }
        layouts += 1;
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    assert!(
        layouts > 40,
        "Expected the complete POS, restaurant, promotion and membership back office"
    );
    Ok(())
}
