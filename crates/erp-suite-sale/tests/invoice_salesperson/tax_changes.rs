// SPDX-License-Identifier: MIT OR Apache-2.0
//! A tax that orders, drafts and posted entries already use, when somebody archives, changes or
//! deletes it.

use super::advance_rates::tax_account;
use super::advances::*;
use super::credit_limits::wizard;
use super::*;

async fn post(tx: &mut Transaction, document: &Records) {
    document
        .call::<(), ()>(tx, "action_post", ())
        .await
        .unwrap();
}

fn tax_record(f: &Fixture, tx: &Transaction, tax: i64) -> Records {
    env_of(tx, f.company)
        .records("account.tax")
        .unwrap()
        .browse([tax])
        .unwrap()
}

/// The tax items of a document, added up without their sign.
async fn booked_tax(tx: &mut Transaction, document: &Records) -> Decimal {
    tx.flush().await.unwrap();
    tx.query(
        "SELECT COALESCE(ABS(SUM(balance)),0) FROM account_move_line
         WHERE move_id=$1 AND display_type='tax'",
        &[&document.ids()[0]],
    )
    .await
    .unwrap()[0]
        .get::<_, Decimal>(0)
        .normalize()
}

#[test]
fn an_archived_tax_stays_on_orders_drafts_and_credit_notes() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let account = tax_account(&f, &mut tx, "ISPARC").await;
        for (sale, item) in [(true, f.desk), (false, f.service)] {
            let tax = vat(&mut tx, f.company, sale, account).await;
            let mut orders = Vec::new();
            for _ in 0..4 {
                let lines = [(item, 1, 1000, Some(tax))];
                orders.push(order_of(&f, &mut tx, sale, RawVals::new(), &lines).await);
            }
            let mut documents = Vec::new();
            for order in &orders[..3] {
                documents.push(regular(&f, &mut tx, order, sale, None).await.unwrap());
            }
            post(&mut tx, &documents[0]).await;
            post(&mut tx, &documents[1]).await;

            tax_record(&f, &tx, tax)
                .write(
                    &mut tx,
                    RawVals::new().set_cell("active", Cell::Bool(false)),
                )
                .await
                .unwrap();

            // the draft, a partial and a full credit note, and the document of an open order
            post(&mut tx, &documents[2]).await;
            for (document, method) in [(0, "refund"), (1, "cancel")] {
                let action = wizard(&mut tx, &documents[document], method).await.unwrap();
                let credit = opened(&env_of(&tx, f.company), action, "account.move");
                if method == "refund" {
                    post(&mut tx, &credit).await;
                }
                documents.push(credit);
            }
            amount(&mut tx, &orders[3], "amount_total", 1100).await;
            let late = regular(&f, &mut tx, &orders[3], sale, None).await.unwrap();
            post(&mut tx, &late).await;
            documents.push(late);
            for document in &documents {
                amount(&mut tx, document, "amount_total", 1100).await;
                assert_eq!(booked_tax(&mut tx, document).await, dec("100"));
            }
        }
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}
