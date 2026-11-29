// SPDX-License-Identifier: MIT OR Apache-2.0
//! Freeze the same tax definitions and allocation factors used by an invoice so a recorded
//! sale can be replayed without looking up today's rates or posting accounts.
use super::sync::{Repartition, distribute, load_taxes};
use crate::tax::AccountTax;
use crate::tax::compute::{self, AmountType, BaseLine, TaxDef, TaxKind};
use erp_sdk::money::Increment;
use erp_sdk::prelude::*;
use erp_sdk::serde_json::{Value as J, json};

fn corrupt() -> Error {
    Error::validation("Invalid version of the stored tax snapshot.")
}
fn num(v: &J) -> Result<Decimal> {
    v.as_str().and_then(|x| x.parse().ok()).ok_or_else(corrupt)
}
fn int(v: &J) -> Result<i64> {
    v.as_i64().ok_or_else(corrupt)
}
fn flag(v: &J) -> Result<bool> {
    v.as_bool().ok_or_else(corrupt)
}

#[methods(AccountTax, addon = "account")]
impl AccountTax {
    #[method]
    async fn _snapshot_sale_taxes_v1(
        this: &RecordSet<AccountTax>,
        tx: &mut Transaction,
    ) -> Result<String> {
        this.as_records()
            .check_access(tx, erp_sdk::Operation::Read)
            .await?;
        let (defs, reps) = load_taxes(
            tx,
            this.env(),
            &this.as_records().ids().into_iter().collect(),
        )
        .await?;
        let mut data = Vec::new();
        for (id, (t, _)) in defs {
            let kind = match t.kind {
                TaxKind::Simple(AmountType::Percent) => "percent",
                TaxKind::Simple(AmountType::Fixed) => "fixed",
                TaxKind::Simple(AmountType::Division) => "division",
                TaxKind::Group(_) => {
                    return Err(Error::validation("Nested tax snapshots are unsupported."));
                }
            };
            let parts: Vec<_> = reps
                .iter()
                .filter(|r| r.tax == id && !r.refund)
                .map(|r| json!([r.id, r.factor.to_string(), r.account]))
                .collect();
            if parts.is_empty() {
                return Err(Error::validation(
                    "Set the sales tax distribution before using this tax.",
                ));
            }
            data.push(json!({"id":id,"seq":t.sequence,"kind":kind,"rate":t.amount.to_string(),"included":t.price_include,"affects":t.include_base_amount,"affected":t.is_base_affected,"parts":parts}));
        }
        Ok(J::Array(data).to_string())
    }

    #[method]
    async fn _amount_from_sale_snapshot_v1(
        _this: &RecordSet<AccountTax>,
        _tx: &mut Transaction,
        snapshot: String,
        unit: Decimal,
        qty: Decimal,
        increment: Decimal,
    ) -> Result<String> {
        evaluate(&snapshot, unit, qty, increment)
    }
}

fn evaluate(snapshot: &str, unit: Decimal, qty: Decimal, increment: Decimal) -> Result<String> {
    let data: J = erp_sdk::serde_json::from_str(snapshot).map_err(|_| corrupt())?;
    let mut defs = Vec::new();
    let mut parts = Vec::new();
    for t in data.as_array().ok_or_else(corrupt)? {
        let id = int(&t["id"])?;
        defs.push(TaxDef {
            id,
            sequence: i32::try_from(int(&t["seq"])?).map_err(|_| corrupt())?,
            kind: TaxKind::Simple(AmountType::parse(t["kind"].as_str().ok_or_else(corrupt)?)?),
            amount: num(&t["rate"])?,
            price_include: flag(&t["included"])?,
            include_base_amount: flag(&t["affects"])?,
            is_base_affected: flag(&t["affected"])?,
        });
        for r in t["parts"].as_array().ok_or_else(corrupt)? {
            parts.push(Repartition {
                id: int(&r[0])?,
                tax: id,
                refund: false,
                factor: num(&r[1])?,
                account: if r[2].is_null() {
                    None
                } else {
                    Some(int(&r[2])?)
                },
                sequence: 0,
            });
        }
    }
    let inc = Increment::new(increment)?;
    let result = compute::compute(&BaseLine {
        price_unit: unit,
        quantity: qty,
        discount: Decimal::ZERO,
        taxes: &defs,
        increment: &inc,
    })?;
    let mut tax = Decimal::ZERO;
    let mut entries = Vec::new();
    for t in result.taxes {
        for (r, v) in distribute(t.amount, parts.iter().filter(|r| r.tax == t.tax_id), &inc)? {
            tax = tax.checked_add(v).ok_or_else(corrupt)?;
            entries.push(json!({"tax_id":t.tax_id,"account_id":r.account,"amount":v.to_string()}));
        }
    }
    Ok(json!({"net":result.total_excluded.to_string(),"tax":tax.to_string(),"total":result.total_excluded.checked_add(tax).ok_or_else(corrupt)?.to_string(),"entries":entries}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_inclusive_tax_preserves_the_posting_distribution() -> Result<()> {
        let stored = json!([{"id":3,"seq":10,"kind":"percent","rate":"10","included":true,"affects":false,
            "affected":true,"parts":[[7,"50",11],[8,"50",12]]}]);
        let data = evaluate(
            &stored.to_string(),
            Decimal::from(110),
            Decimal::ONE,
            Decimal::ONE,
        )?;
        let quoted: J = erp_sdk::serde_json::from_str(&data).map_err(|_| corrupt())?;
        assert_eq!(num(&quoted["net"])?, Decimal::from(100));
        assert_eq!(num(&quoted["total"])?, Decimal::from(110));
        assert_eq!(quoted["entries"][0]["account_id"], 11);
        assert_eq!(num(&quoted["entries"][1]["amount"])?, Decimal::from(5));
        assert!(evaluate("{}", Decimal::ONE, Decimal::ONE, Decimal::ONE).is_err());
        Ok(())
    }
}
