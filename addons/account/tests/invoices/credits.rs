// SPDX-License-Identifier: MIT OR Apache-2.0
//! Documents without a total.
use super::*;

async fn state(entry: &Records, tx: &mut Transaction) -> (Cell, Decimal) {
    (
        entry.cell(tx, "payment_state").await.unwrap(),
        decimal(entry, tx, "amount_residual").await,
    )
}

#[tokio::test]
async fn a_document_without_a_total_is_paid_once_it_is_posted() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Samples").await;
    tx.execute(
        "UPDATE res_company SET allow_posted_reset = true WHERE id = $1",
        &[&b.company],
    )
    .await
    .unwrap();
    tx.invalidate_model("res.company", None).await.unwrap();
    let documents = moves(&tx, b.company)
        .create(
            &mut tx,
            ["100", "0"]
                .map(|discount| {
                    let line = product_line("2", "100", discount, &[b.sale_tax]);
                    invoice("out_invoice", b.customer, vec![line])
                })
                .to_vec(),
        )
        .await
        .unwrap();
    let [free, normal] = documents.ids()[..] else {
        panic!("two invoices")
    };
    let free = documents.browse([free]).unwrap();
    let normal = documents.browse([normal]).unwrap();
    documents
        .call::<(), ()>(&mut tx, "action_post", ())
        .await
        .unwrap();
    assert_eq!(state(&free, &mut tx).await, (text("paid"), d("0")));
    assert_eq!(state(&normal, &mut tx).await, (text("not_paid"), d("230")));

    // a draft owes its later total again
    free.call::<(), ()>(&mut tx, "button_draft", ())
        .await
        .unwrap();
    assert_eq!(state(&free, &mut tx).await, (text("not_paid"), d("0")));
    free.call::<(), ()>(&mut tx, "action_post", ())
        .await
        .unwrap();
    assert_eq!(state(&free, &mut tx).await, (text("paid"), d("0")));

    // the upgrade corrects the documents that were posted before
    tx.execute(
        "UPDATE account_move SET payment_state = 'not_paid' WHERE id = ANY($1)",
        &[&documents.ids()],
    )
    .await
    .unwrap();
    erp_addon_account::moves::settle_zero_documents(
        &mut tx,
        &erp_sdk::migrations::SemverVersion::new(1, 50, 0),
    )
    .await
    .unwrap();
    tx.invalidate_model("account.move", None).await.unwrap();
    assert_eq!(state(&free, &mut tx).await, (text("paid"), d("0")));
    assert_eq!(state(&normal, &mut tx).await, (text("not_paid"), d("230")));
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}
