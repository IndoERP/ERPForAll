// SPDX-License-Identifier: MIT OR Apache-2.0
//! The purchase-stock bridge extends the same native search and landing view used by Purchase.
use erp_data::{DataOperation, FieldValue, parse_xml_str};
use erp_views::{CombinedView, ViewCatalogue, ViewDescriptor};
use std::error::Error;

const PURCHASE: &str = include_str!("../../../addons/purchase/views/purchase_views.xml");
const RECEIPTS: &str =
    include_str!("../../../addons/purchase_stock/views/purchase_order_views.xml");

fn layout(primary: &str, extension: Option<&str>) -> Result<CombinedView, Box<dyn Error>> {
    let mut views = Vec::new();
    for (xml, name, id) in [(PURCHASE, Some(primary), 1), (RECEIPTS, extension, 2)] {
        let Some(name) = name else { continue };
        let record = parse_xml_str(xml, "views.xml", "fixture", false)?
            .into_iter()
            .find_map(|op| match op {
                DataOperation::Record(r) if r.id().is_some_and(|x| x.name() == name) => Some(r),
                _ => None,
            })
            .ok_or_else(|| format!("Missing XML view {name}"))?;
        let field = |key| record.field(key).map(|f| f.value());
        let (Some(FieldValue::Xml(arch)), Some(FieldValue::Text(model))) =
            (field("arch"), field("model"))
        else {
            return Err(format!("Missing model or arch for {name}").into());
        };
        let mut descriptor = ViewDescriptor::new(id, name, model, arch);
        if id == 2 {
            assert!(
                matches!(field("inherit_id"), Some(FieldValue::Ref(parent)) if parent.name() == primary)
            );
            descriptor = descriptor.extension_of(1);
        }
        views.push(descriptor);
    }
    Ok(ViewCatalogue::new(views)?.combine(1)?)
}

#[test]
fn purchase_follow_up_and_its_drilldowns_compose_with_or_without_receipts()
-> Result<(), Box<dyn Error>> {
    for receipts in [false, true] {
        let overview = layout(
            "purchase_overview_list",
            receipts.then_some("purchase_overview_receipt"),
        )?;
        let search = layout(
            "purchase_order_search",
            receipts.then_some("purchase_follow_up_search_receipt"),
        )?;
        let root = search.arch().root();
        let counts = overview
            .arch()
            .root()
            .children()
            .find(|n| n.tag() == "dashboard")
            .ok_or("Missing Purchase dashboard")?;
        for tile in counts.children() {
            let filter = tile.attr("filter").ok_or("Missing dashboard drilldown")?;
            assert!(
                root.children()
                    .any(|n| n.tag() == "filter" && n.attr("name") == Some(filter)),
                "missing drilldown for {filter}"
            );
        }
        assert_eq!(
            counts
                .children()
                .any(|n| n.attr("name") == Some("awaiting_receipt")),
            receipts
        );
        let follow_up = root
            .children()
            .find(|n| n.attr("name") == Some("needs_follow_up"))
            .ok_or("Missing initial filter")?;
        assert_eq!(
            follow_up
                .attr("domain")
                .ok_or("Missing follow-up domain")?
                .contains("order_line.awaiting_receipt"),
            receipts
        );
    }
    Ok(())
}
