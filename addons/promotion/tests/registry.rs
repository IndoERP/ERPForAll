// SPDX-License-Identifier: MIT OR Apache-2.0
//! The simulator and pricing provider must also compose when Sales and POS are absent.
#[test]
fn compose_the_standalone_pricing_backend() -> erp_sdk::Result<()> {
    let registry = erp_sdk::RegistryBuilder::new([
        &erp_addon_base::ADDON,
        &erp_addon_uom::ADDON,
        &erp_addon_product::ADDON,
        &erp_addon_web::ADDON,
        &erp_addon_promotion::ADDON,
    ])
    .build()?;
    for name in [
        "promotion.campaign",
        "promotion.rule",
        "promotion.definition",
        "promotion.usage",
        "promotion.simulation",
        "promotion.simulation.item",
        "promotion.simulation.tender",
    ] {
        assert!(registry.model(name).is_some(), "missing {name}");
    }
    assert!(registry.model("loyalty.program").is_none());
    Ok(())
}
