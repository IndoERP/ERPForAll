use super::*;
#[test]
fn split_refunds_preserve_last_minor_unit() -> Result<()> {
    let inc = Increment::unit();
    let value = Decimal::from(100);
    let total = Decimal::from(3);
    let mut parts = Vec::new();
    for prior in 0..3 {
        parts.push(portion(
            value,
            total,
            Decimal::from(prior),
            Decimal::ONE,
            &inc,
        )?);
    }
    assert_eq!(
        parts,
        [Decimal::from(33), Decimal::from(34), Decimal::from(33)]
    );
    assert!(portion(value, total, total, Decimal::ONE, &inc).is_err());
    Ok(())
}
#[test]
fn duplicate_lines_and_negative_tenders_are_refused() {
    assert!(Cart::parse(r#"{"key":"a","lines":[{"key":"1","product_id":2,"qty":"1"},{"key":"1","product_id":3,"qty":"1"}],"payments":[]}"#).is_err());
    assert!(Cart::parse(r#"{"key":"a","lines":[{"key":"1","product_id":2,"qty":"1"}],"payments":[{"method_id":2,"amount":"-1"}]}"#).is_err());
}

#[test]
fn refuse_repeated_voucher_and_malformed_frozen_totals() {
    let base = erp_sdk::serde_json::json!({"key":"r","lines":[{"key":"l","qty":"1","product_id":1}],"payments":[]});
    let mut j = base.clone();
    let voucher = erp_sdk::serde_json::json!({"method_id":2,"amount":"100","voucher_id":10,"reservation":"r-10"});
    j["payments"] = erp_sdk::serde_json::json!([voucher, voucher]);
    assert!(Cart::parse(&j.to_string()).is_err());
    j = base;
    j["expected_total"] = erp_sdk::serde_json::json!(50);
    assert!(Cart::parse(&j.to_string()).is_err());
}

#[test]
fn voucher_reference_preserves_the_membership_reservation() -> Result<()> {
    let reservation = erp_sdk::serde_json::json!([{"method_id":2,"amount":"100","voucher_id":10,"reservation":"Bandung / lane 2"}]);
    validate_tenders(&reservation)?;
    let mut bad = reservation.clone();
    bad[0]["reservation"] = erp_sdk::serde_json::json!(100);
    assert!(validate_tenders(&bad).is_err());
    Ok(())
}
