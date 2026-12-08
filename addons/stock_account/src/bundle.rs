// SPDX-License-Identifier: MIT OR Apache-2.0
//! Standard-price bundle transfers conserve value when the financial writer is disabled.
use erp_addon_stock::bundle::BundleOrder;
use erp_sdk::Operation;
use erp_sdk::money::ExactRatio;
use erp_sdk::prelude::*;

#[extend(BundleOrder, addon = "stock_account")]
struct BundleValue {}

#[methods(BundleOrder, addon = "stock_account")]
impl BundleValue {
    #[method]
    async fn _posts_bundle_costs(
        _this: &RecordSet<BundleOrder>,
        _tx: &mut Transaction,
    ) -> Result<bool> {
        Ok(false)
    }

    #[method(override)]
    async fn _check_bundle_value(
        this: &RecordSet<BundleOrder>,
        tx: &mut Transaction,
        products: Vec<i64>,
        signed_quantities: Vec<Decimal>,
        sup: Super,
    ) -> Result<()> {
        let order = this.ensure_one()?.as_records();
        let env = order.env();
        let items = env.records("product.product")?.browse(products.clone())?;
        items.check_access(tx, Operation::Read).await?;
        if order
            .call::<(), bool>(tx, "_posts_bundle_costs", ())
            .await?
        {
            return sup.call(tx, order, (products, signed_quantities)).await;
        }
        let templates = items.related(tx, "product_tmpl_id").await?;
        for method in templates.cells(tx, "cost_method").await? {
            if method != Cell::Str("standard".into()) {
                return Err(Error::user(
                    "Publish an inventory posting book to assemble bundles with moving-average or layered costs.",
                ));
            }
        }
        let costs: Vec<Decimal> = items.call(tx, "_get_standard_price", ()).await?;
        if items.ids() != products || costs.len() != signed_quantities.len() {
            return Err(Error::invariant(
                "The bundle cost result does not match its products.",
            ));
        }
        check_value(&costs, &signed_quantities)?;
        sup.call(tx, order, (products, signed_quantities)).await
    }
}

fn check_value(costs: &[Decimal], quantities: &[Decimal]) -> Result<()> {
    let mut net = ExactRatio::zero();
    for (price, quantity) in costs.iter().zip(quantities) {
        if *price < Decimal::ZERO {
            return Err(Error::validation(
                "Stock costs must be nonnegative for a bundle value transfer.",
            ));
        }
        net = net.checked_add(
            &ExactRatio::from_decimal(*price)?
                .checked_mul(&ExactRatio::from_decimal(*quantity)?)?,
        )?;
    }
    if !net.is_zero() {
        return Err(Error::user(
            "Set the finished SKU's standard cost to the sum of its component costs per bundle before posting.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_cost_equals_net_component_cost_including_fractional_units() -> Result<()> {
        let qty = [Decimal::new(-5, 1), Decimal::from(-2), Decimal::ONE];
        assert!(
            check_value(
                &[Decimal::from(9), Decimal::from(5), Decimal::from(14)],
                &qty
            )
            .is_err()
        );
        check_value(
            &[Decimal::from(9), Decimal::from(5), Decimal::new(145, 1)],
            &qty,
        )
    }
}
