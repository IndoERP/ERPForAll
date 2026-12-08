// SPDX-License-Identifier: MIT OR Apache-2.0
//! A bundle transfer at standard cost moves no value: what the components are worth goes into
//! the finished product.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

mod common;

use erp_sdk::prelude::*;

#[tokio::test]
async fn a_standard_cost_bundle_must_conserve_value() {
    let h = common::harness().await;
    let mut tx = h.begin().await.unwrap();
    common::seed(&mut tx).await;
    tx.batch(
        "UPDATE product_category SET property_cost_method = jsonb_build_object('101','standard'::text) WHERE id = 101;
         UPDATE product_template SET categ_id = 101 WHERE id IN (101,102);
         UPDATE product_product SET standard_price = jsonb_build_object('101', (CASE id WHEN 101 THEN 8 ELSE 16 END)::text)
         WHERE id IN (101,102);",
    ).await.unwrap();
    let env = tx.env().with_company(101).unwrap();
    let model = env.records("stock.bundle.order").unwrap();
    let draft = tx
        .new_record(
            &model,
            RawVals::new().set_cell("company_id", Cell::Id(101)),
            None,
            None,
        )
        .await
        .unwrap();
    // two components at 8 make one finished product at 16
    draft
        .call::<_, ()>(
            &mut tx,
            "_check_bundle_value",
            (vec![101_i64, 102], vec![Decimal::from(-2), Decimal::ONE]),
        )
        .await
        .unwrap();
    // three do not
    let error = draft
        .call::<_, ()>(
            &mut tx,
            "_check_bundle_value",
            (vec![101_i64, 102], vec![Decimal::from(-3), Decimal::ONE]),
        )
        .await
        .expect_err("value would appear from nowhere");
    assert!(error.to_string().contains("standard cost"), "{error}");
}
