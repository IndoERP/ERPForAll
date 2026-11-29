// SPDX-License-Identifier: MIT OR Apache-2.0
//! Two already-started checkouts compete for the final unit, replay, and reverse a receipt.
#![allow(clippy::unwrap_used, clippy::panic, reason = "integration assertions")]
mod support;

use erp_fields::{Cell, Decimal, ErrorKind};
use erp_orm::{Orm, RawVals, SUPERUSER_ID, Transaction};
use erp_sdk::Domain;
use serde_json::{Value as Json, json};

#[test]
fn concurrent_terminals_cannot_consume_the_last_promotion_unit_twice() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(scenario());
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn award(orm: &Orm, company: i64, cart: &str, key: &str) -> Json {
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let raw = consume(&mut tx, company, cart, key).await.unwrap();
    tx.commit().await.unwrap();
    serde_json::from_str(&raw).unwrap()
}
async fn consume(
    tx: &mut Transaction,
    company: i64,
    cart: &str,
    key: &str,
) -> erp_fields::Result<String> {
    tx.env()
        .with_company(company)?
        .records("promotion.campaign")?
        .call(tx, "_consume_v1", (key.to_owned(), cart.to_owned()))
        .await
}
async fn scenario() {
    let (db, orm) = support::demo().await;
    let config = support::xid(&db, "point_of_sale", "demo_register").await;
    let product = support::xid(&db, "point_of_sale", "demo_service").await;
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let company = tx
        .env()
        .records("pos.config")
        .unwrap()
        .browse([config])
        .unwrap()
        .related(&mut tx, "company_id")
        .await
        .unwrap();
    let currency = company.related(&mut tx, "currency_id").await.unwrap();
    let company = company.int().unwrap();
    let Cell::Decimal(rounding) = currency.cell(&mut tx, "rounding").await.unwrap() else {
        panic!("exact currency increment")
    };
    let env = tx.env().with_company(company).unwrap();
    let campaigns = env.records("promotion.campaign").unwrap();
    let campaign = campaigns
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("Concurrent quota".into()))
                    .set_cell("store_codes", Cell::Str("QUOTA-TEST".into()))
                    .set_cell("company_id", Cell::Id(company)),
            ],
        )
        .await
        .unwrap()
        .int()
        .unwrap();
    let rule = env
        .records("promotion.rule")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("Last unit".into()))
                    .set_cell("campaign_id", Cell::Id(campaign))
                    .set_cell("kind", Cell::Str("percent".into()))
                    .set_cell("scope", Cell::Str("all".into()))
                    .set_cell("store_codes", Cell::Str("QUOTA-TEST".into()))
                    .set_cell("percent", Cell::Decimal(10.into()))
                    .set_cell("code", Cell::Str("QUOTA-TEST".into()))
                    .set_cell("sequence", Cell::Int(-500))
                    .set_cell("quantity_limit", Cell::Decimal(Decimal::ONE)),
            ],
        )
        .await
        .unwrap()
        .int()
        .unwrap();
    tx.commit().await.unwrap();

    let cart=json!({"company_id":company,"store_code":"QUOTA-TEST","currency_id":currency.int().unwrap(),"date":"2026-11-29","rounding":rounding.normalize().to_string(),"member":false,"offline":false,"code":"QUOTA-TEST","payments":[],"lines":[{"key":"line","product_id":product,"qty":"2","unit_price":"100000"}]}).to_string();
    let mut concurrent = orm.begin(SUPERUSER_ID).await.unwrap();
    let promotions = concurrent
        .env()
        .with_company(company)
        .unwrap()
        .records("promotion.campaign")
        .unwrap();
    let quote: String = promotions
        .call(&mut concurrent, "_quote_v1", (cart.clone(),))
        .await
        .unwrap();
    let applied = |q: &Json| {
        q["applications"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["rule_id"] == rule)
    };
    assert!(applied(&serde_json::from_str(&quote).unwrap()));
    let first = award(&orm, company, &cart, "quota-1").await;
    assert!(applied(&first));
    let second = match consume(&mut concurrent, company, &cart, "quota-2").await {
        Ok(raw) => {
            concurrent.commit().await.unwrap();
            serde_json::from_str(&raw).unwrap()
        }
        Err(error) => {
            assert!(
                matches!(
                    error.kind(),
                    ErrorKind::Concurrency | ErrorKind::Lock | ErrorKind::Conflict
                ) || error.sqlstate() == Some("40001"),
                "unexpected checkout error: {error}"
            );
            concurrent.rollback().await.unwrap();
            award(&orm, company, &cart, "quota-2").await
        }
    };
    assert!(!applied(&second));
    assert_eq!(first, award(&orm, company, &cart, "quota-1").await);
    let mut reverse = orm.begin(SUPERUSER_ID).await.unwrap();
    let service = reverse
        .env()
        .with_company(company)
        .unwrap()
        .records("promotion.campaign")
        .unwrap();
    for _ in 0..2 {
        let (): () = service
            .call(&mut reverse, "_reverse_v1", ("quota-1".to_owned(), company))
            .await
            .unwrap();
    }
    reverse.commit().await.unwrap();
    let after = award(&orm, company, &cart, "quota-3").await;
    assert!(applied(&after));

    // A manager changes the active offer. The redemption still identifies/explains its original price.
    let mut audit = orm.begin(SUPERUSER_ID).await.unwrap();
    let env = audit.env().with_company(company).unwrap();
    env.records("promotion.rule")
        .unwrap()
        .browse([rule])
        .unwrap()
        .write(
            &mut audit,
            RawVals::new().set_cell("percent", Cell::Decimal(25.into())),
        )
        .await
        .unwrap();
    let offer = env
        .records("promotion.rule")
        .unwrap()
        .browse([rule])
        .unwrap();
    let action = offer
        .call::<(), erp_fields::Value>(&mut audit, "action_products", ())
        .await
        .unwrap();
    let erp_fields::Value::Json(action) = action else {
        panic!("expected a native list action")
    };
    assert_eq!(action["res_model"], "product.product");
    assert_eq!(
        action["domain"],
        json!([
            "|",
            ["company_id", "=", false],
            ["company_id", "=", company]
        ])
    );
    let usage = env
        .records("promotion.usage")
        .unwrap()
        .search(
            &mut audit,
            &(Domain::field("receipt_key").unwrap().eq("quota-1")
                & Domain::field("rule_id").unwrap().eq(rule)),
        )
        .await
        .unwrap();
    assert_eq!(
        usage.cell(&mut audit, "pos_order_id").await.unwrap(),
        Cell::Null,
        "a standalone redemption has no POS receipt"
    );
    let frozen = usage.related(&mut audit, "definition_id").await.unwrap();
    let Cell::Str(payload) = frozen.cell(&mut audit, "document").await.unwrap() else {
        panic!("missing frozen definition")
    };
    let document: Json = serde_json::from_str(&payload).unwrap();
    assert_eq!(document["percent"], "10");
    assert_eq!(document["offer_stores"], json!(["QUOTA-TEST"]));
    let applied = first["applications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["rule_id"] == rule)
        .unwrap();
    assert_eq!(
        usage.cell(&mut audit, "version").await.unwrap(),
        Cell::Str(applied["version"].as_str().unwrap().into())
    );
    let Cell::Str(allocations) = usage.cell(&mut audit, "allocations").await.unwrap() else {
        panic!("missing receipt allocations")
    };
    assert_eq!(
        serde_json::from_str::<Json>(&allocations).unwrap(),
        applied["allocations"]
    );
    audit.rollback().await.unwrap();

    offline_gift(&db, &orm, config, product, company).await;
}

fn document(value: erp_fields::Value) -> Json {
    match value {
        erp_fields::Value::Json(row) => (*row).clone(),
        _ => panic!("expected a structured POS response"),
    }
}

async fn offline_gift(
    db: &erp_testkit::TestDb,
    orm: &Orm,
    config: i64,
    product: i64,
    company: i64,
) {
    let shift = support::shift(orm, config).await;
    let reward_id = support::xid(db, "membership", "demo_gift").await;
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let env = tx.env().with_company(company).unwrap();
    let gift = env
        .records("membership.reward")
        .unwrap()
        .browse([reward_id])
        .unwrap()
        .related(&mut tx, "product_id")
        .await
        .unwrap()
        .int()
        .unwrap();
    let campaign = env
        .records("promotion.campaign")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("Register gift".into()))
                    .set_cell("company_id", Cell::Id(company)),
            ],
        )
        .await
        .unwrap();
    let offer = env
        .records("promotion.rule")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("Bonus mug".into()))
                    .set_cell("campaign_id", Cell::Id(campaign.int().unwrap()))
                    .set_cell("kind", Cell::Str("buy".into()))
                    .set_cell("scope", Cell::Str("all".into()))
                    .set_cell("min_qty", Cell::Decimal(1.into()))
                    .set_cell("gift_qty", Cell::Decimal(1.into()))
                    .set_cell("gift_product_id", Cell::Id(gift))
                    .set_cell("code", Cell::Str("BONUS-MUG".into())),
            ],
        )
        .await
        .unwrap();
    let session = env.records("pos.session").unwrap().browse([shift]).unwrap();
    let catalog = document(session.call(&mut tx, "catalog_v1", ()).await.unwrap());
    assert!(
        !catalog["products"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["product_id"] == gift)
    );
    assert!(
        catalog["gift_products"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["product_id"] == gift)
    );
    let mut cart = json!({"key":"offline-gift","code":"BONUS-MUG","lines":[{"key":"item","product_id":product,"qty":"1"}],"payments":[]});
    let live = document(
        session
            .call(&mut tx, "quote_v1", (cart.to_string(),))
            .await
            .unwrap(),
    );
    offer
        .write(
            &mut tx,
            RawVals::new().set_cell("active", Cell::Bool(false)),
        )
        .await
        .unwrap();
    cart["expected_total"] = live["total"].clone();
    cart["catalog_id"] = catalog["catalog_id"].clone();
    let replay = document(
        session
            .call(&mut tx, "quote_v1", (cart.to_string(),))
            .await
            .unwrap(),
    );
    assert_eq!(live["total"], replay["total"]);
    assert!(
        replay["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["product_id"] == gift && p["is_gift"] == true)
    );
    cart["lines"][0]["product_id"] = json!(gift);
    assert!(
        session
            .call::<_, erp_fields::Value>(&mut tx, "quote_v1", (cart.to_string(),))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
}
