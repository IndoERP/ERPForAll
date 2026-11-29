// SPDX-License-Identifier: MIT OR Apache-2.0
//! Desktop reconnect, operator scope and a worker interrupted between independent receipts.
#![allow(clippy::unwrap_used, clippy::panic, reason = "integration assertions")]
mod support;
use erp_fields::{Cell, Value};
use erp_orm::{Operation, Records, Transaction, UserId};
use erp_sdk::Domain;
use erp_sdk::jobs::{StepArgs, StepOutcome};
use serde_json::{Value as J, json};

fn session(tx: &Transaction, company: i64, id: i64) -> Records {
    tx.env()
        .with_company(company)
        .unwrap()
        .records("pos.session")
        .unwrap()
        .browse([id])
        .unwrap()
}
fn body(v: Value) -> J {
    let Value::Json(v) = v else {
        panic!("expected JSON")
    };
    (*v).clone()
}
async fn enqueue(s: &Records, tx: &mut Transaction, key: &str, page: &J) -> erp_fields::Result<J> {
    s.call::<_, Value>(tx, "enqueue_replay_v1", (key.to_string(), page.to_string()))
        .await
        .map(body)
}
async fn status(s: &Records, tx: &mut Transaction, key: &str) -> J {
    body(
        s.call::<_, Value>(tx, "replay_status_v1", (key.to_string(),))
            .await
            .unwrap(),
    )
}
async fn step(s: &Records, tx: &mut Transaction, id: i64) -> StepOutcome {
    s.call(
        tx,
        "_replay_cash_step",
        (StepArgs {
            payload: json!({"batch_id":id}),
            progress: None,
            attempt: 1,
        },),
    )
    .await
    .unwrap()
}

#[test]
fn durable_page_orders_cash_receipts_once_and_leaves_other_shifts_private() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(scenario())
        })
        .unwrap()
        .join()
        .unwrap();
}
async fn scenario() {
    let (db, orm) = support::demo().await;
    let cfg = support::xid(&db, "point_of_sale", "demo_register").await;
    let company = support::xid(&db, "membership", "demo_operator").await;
    let other_company = support::xid(&db, "membership", "demo_participant").await;
    let cashier = UserId::new(support::xid(&db, "point_of_sale", "demo_cashier").await).unwrap();
    let other_cashier =
        UserId::new(support::xid(&db, "point_of_sale", "demo_cashier_partner").await).unwrap();
    let cash = support::xid(&db, "point_of_sale", "demo_cash").await;
    let product = support::xid(&db, "point_of_sale", "demo_service").await;
    let shift = support::shift(&orm, cfg).await;
    let mut tx = orm.begin(cashier).await.unwrap();
    let s = session(&tx, company, shift);
    let catalog = body(
        s.call::<(), Value>(&mut tx, "catalog_v1", ())
            .await
            .unwrap(),
    );
    let mut cart = json!({"key":"branch-0001","lines":[{"key":"1","product_id":product,"qty":"2"}],"payments":[]});
    let quote = body(
        s.call::<_, Value>(&mut tx, "quote_v1", (cart.to_string(),))
            .await
            .unwrap(),
    );
    cart["catalog_id"] = catalog["catalog_id"].clone();
    cart["expected_total"] = quote["total"].clone();
    cart["payments"] = json!([{"method_id":cash,"amount":quote["total"]}]);
    let mut invalid = cart.clone();
    invalid["key"] = json!("branch-0002");
    invalid["expected_total"] = json!("1.23");
    let page = json!([cart, invalid]);
    let accepted = enqueue(&s, &mut tx, "page-001", &page).await.unwrap();
    assert_eq!(accepted["state"], "ready");
    assert_eq!(accepted["outcomes"], json!([]));
    assert_eq!(
        enqueue(&s, &mut tx, "page-001", &page).await.unwrap(),
        accepted
    );
    assert_eq!(
        enqueue(&s, &mut tx, "page-002", &json!([cart]))
            .await
            .unwrap()["state"],
        "busy"
    );
    let changed = tx
        .savepoint(async |tx| enqueue(&s, tx, "page-001", &json!([invalid])).await)
        .await
        .unwrap_err();
    assert_eq!(changed.kind(), erp_fields::ErrorKind::Conflict);
    let close = tx
        .savepoint(async |tx| {
            s.call::<_, ()>(tx, "close_v1", ("0".to_string(), String::new()))
                .await
        })
        .await
        .unwrap_err();
    assert!(close.message().contains("pending offline receipt batch"));
    assert!(
        !s.env()
            .records("pos.replay.batch")
            .unwrap()
            .has_access(&mut tx, Operation::Read)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();

    let db_client = db.client().await.unwrap();
    let bid: i64 = db_client
        .query_one(
            "SELECT id FROM pos_replay_batch WHERE session_id=$1 AND key='page-001'",
            &[&shift],
        )
        .await
        .unwrap()
        .get(0);
    let mut other = orm.begin(other_cashier).await.unwrap();
    assert!(
        session(&other, other_company, shift)
            .call::<_, Value>(&mut other, "replay_status_v1", ("page-001".to_string(),))
            .await
            .is_err()
    );
    other.rollback().await.unwrap();

    let mut lost = orm.begin(cashier).await.unwrap();
    let s = session(&lost, company, shift);
    assert!(!step(&s, &mut lost, bid).await.finished);
    lost.rollback().await.unwrap(); // a worker loses its DB transaction before publishing an ACK

    let mut first = orm.begin(cashier).await.unwrap();
    let s = session(&first, company, shift);
    assert_eq!(
        status(&s, &mut first, "page-001").await["outcomes"],
        json!([])
    );
    assert!(!step(&s, &mut first, bid).await.finished);
    let partial = status(&s, &mut first, "page-001").await;
    assert_eq!(partial["outcomes"][0]["state"], "paid");
    first.commit().await.unwrap();

    let mut next = orm.begin(cashier).await.unwrap();
    let s = session(&next, company, shift);
    assert!(step(&s, &mut next, bid).await.finished);
    let finished = enqueue(&s, &mut next, "page-001", &page).await.unwrap();
    assert_eq!(finished["state"], "complete");
    assert_eq!(finished["outcomes"][0], partial["outcomes"][0]);
    assert_eq!(finished["outcomes"][1]["state"], "rejected");
    assert_eq!(step(&s, &mut next, bid).await.processed, 0);
    assert_eq!(
        enqueue(&s, &mut next, "page-002", &json!([cart]))
            .await
            .unwrap()["state"],
        "ready"
    );
    let r = s
        .env()
        .records("pos.order")
        .unwrap()
        .search(
            &mut next,
            &(Domain::field("session_id").unwrap().eq(shift)
                & Domain::field("key").unwrap().eq("branch-0001")),
        )
        .await
        .unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r.related(&mut next, "payment_ids").await.unwrap().len(), 1);
    assert_eq!(
        s.cell(&mut next, "sales").await.unwrap(),
        Cell::Decimal(quote["total"].as_str().unwrap().parse().unwrap())
    );
    next.commit().await.unwrap();

    // A lost acknowledgment can reappear in a later page after an operator retires a tender.
    // The accepted receipt still returns its committed order and never adds a second payment.
    db_client
        .execute(
            "UPDATE pos_payment_method SET active=false WHERE id=$1",
            &[&cash],
        )
        .await
        .unwrap();
    let second_id = db_client
        .query_one(
            "SELECT id FROM pos_replay_batch WHERE session_id=$1 AND key='page-002'",
            &[&shift],
        )
        .await
        .unwrap()
        .get::<_, i64>(0);
    let mut replay = orm.begin(cashier).await.unwrap();
    let s = session(&replay, company, shift);
    assert!(step(&s, &mut replay, second_id).await.finished);
    let repeated = status(&s, &mut replay, "page-002").await;
    assert_eq!(repeated["outcomes"], json!([partial["outcomes"][0]]));
    replay.commit().await.unwrap();
}
