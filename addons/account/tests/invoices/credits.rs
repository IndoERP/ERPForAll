// SPDX-License-Identifier: MIT OR Apache-2.0
//! Several credit notes of one document, and documents without a total.
use super::*;

async fn state(entry: &Records, tx: &mut Transaction) -> (Cell, Decimal) {
    (
        entry.cell(tx, "payment_state").await.unwrap(),
        decimal(entry, tx, "amount_residual").await,
    )
}

/// The tax is rounded on every document, so the last credit note takes the rest of the original.
#[tokio::test]
async fn partial_credits_add_up_to_the_original_to_the_cent() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    posting_groups::seed(&mut tx, false).await;
    let b = books(&mut tx, "Credits").await;
    let other = account(&mut tx, b.company, "253000", "liability_current").await;
    let mut taxes = Vec::new();
    for (included, name) in [(false, "VAT 11%"), (true, "VAT 11% included")] {
        for use_ in ["sale", "purchase"] {
            let tax = tax_row(&mut tx, b.company, name, use_, "percent", "11", included).await;
            for document in ["invoice", "refund"] {
                let parts = [("60", b.sale_tax_account), ("40", other)];
                repartition(&mut tx, tax, b.company, document, &parts).await;
            }
            taxes.push(tax);
        }
    }
    let model = moves(&tx, b.company);
    for (kind, tax, [units, price, discount], credits) in [
        (
            "out_invoice",
            taxes[0],
            ["3", "12350", "5"],
            &[("1", "13023.08"), ("1", "13023.08"), ("1", "13023.07")][..],
        ),
        (
            "in_invoice",
            taxes[1],
            ["3", "12350", "5"],
            &[("1", "13023.08"), ("1", "13023.08"), ("1", "13023.07")][..],
        ),
        (
            "out_invoice",
            taxes[2],
            ["10", "10000", "0"],
            &[("5", "50000"), ("5", "50000")][..],
        ),
        (
            "in_invoice",
            taxes[3],
            ["10", "10000", "0"],
            &[("5", "50000"), ("5", "50000")][..],
        ),
    ] {
        let line = product_line(units, price, discount, &[tax]);
        let document = model
            .create(&mut tx, vec![invoice(kind, b.customer, vec![line])])
            .await
            .unwrap();
        document
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        let mut documents = document.ids();
        for (units, total) in credits {
            let action: Value = document.call(&mut tx, "action_reverse", ()).await.unwrap();
            let Value::Map(action) = action else {
                panic!("a credit note action")
            };
            let Some(Value::Int(credit)) = action.get("res_id") else {
                panic!("a credit note")
            };
            let credit = model.browse([*credit]).unwrap();
            credit
                .related(&mut tx, "invoice_line_ids")
                .await
                .unwrap()
                .write(
                    &mut tx,
                    RawVals::new().set_cell("quantity", Cell::Decimal(d(units))),
                )
                .await
                .unwrap();
            credit
                .call::<(), ()>(&mut tx, "action_post", ())
                .await
                .unwrap();
            assert_eq!(
                decimal(&credit, &mut tx, "amount_total").await,
                d(total),
                "{kind} {price}"
            );
            documents.extend(credit.ids());
        }
        let open = tx
            .query(
                "SELECT account_id FROM account_move_line WHERE move_id = ANY($1) \
                 GROUP BY account_id HAVING SUM(balance) <> 0",
                &[&documents],
            )
            .await
            .unwrap();
        assert!(open.is_empty(), "{kind} {price} leaves a rest: {open:?}");
        let more = tx
            .savepoint(async |tx| document.call::<(), Value>(tx, "action_reverse", ()).await)
            .await
            .unwrap_err();
        assert!(more.message().contains("No eligible lines"), "{more:?}");
    }
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_document_without_a_total_is_paid_once_it_is_posted() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    posting_groups::seed(&mut tx, false).await;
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
