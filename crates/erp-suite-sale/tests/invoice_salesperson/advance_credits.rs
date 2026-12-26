// SPDX-License-Identifier: MIT OR Apache-2.0
//! Partial credits and corrections of advances and of the documents that deduct them, and the
//! rounding that is left when an advance is used up. Each case runs for sales and purchases.

use super::advance_rates::tax_account;
use super::advances::*;
use super::credit_limits::wizard;
use super::*;

async fn post(tx: &mut Transaction, document: &Records) -> erp_fields::Result<()> {
    let document = document.clone();
    tx.savepoint(async move |tx| document.call::<(), ()>(tx, "action_post", ()).await)
        .await
}

async fn credit(f: &Fixture, tx: &mut Transaction, document: &Records, method: &str) -> Records {
    let action = wizard(tx, document, method).await.unwrap();
    opened(&env_of(tx, f.company), action, "account.move")
}

async fn shows(tx: &mut Transaction, record: &Records, field: &str, expected: &str) {
    let Cell::Decimal(value) = record.cell(tx, field).await.unwrap() else {
        panic!("{field} is no amount")
    };
    assert_eq!(value.normalize(), dec(expected), "{field}");
}

async fn posted_balance(f: &Fixture, tx: &mut Transaction, account: i64) -> Decimal {
    tx.query(
        "SELECT COALESCE(SUM(balance),0) FROM account_move_line
         WHERE account_id=$1 AND company_id=$2 AND parent_state='posted'",
        &[&account, &f.company],
    )
    .await
    .unwrap()[0]
        .get::<_, Decimal>(0)
        .normalize()
}

/// The untaxed parts of two deductions add up to a cent more than the advance has.
#[test]
fn the_last_deduction_leaves_nothing_on_the_advance_account() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let account = tax_account(&f, &mut tx, "ADVRD").await;
        let tax = vat(&mut tx, f.company, true, account).await;
        env_of(&tx, f.company)
            .records("account.tax")
            .unwrap()
            .browse([tax])
            .unwrap()
            .write(
                &mut tx,
                RawVals::new().set_cell("amount", Cell::Decimal(dec("11"))),
            )
            .await
            .unwrap();
        let unit = xmlid(&mut tx, "uom", "product_uom_unit").await;
        let item = create(
            &mut tx,
            f.company,
            "product.product",
            RawVals::new()
                .set_cell("name", text("Delivered work"))
                .set_cell("type", text("service"))
                .set_cell("invoice_policy", text("delivery"))
                .set_cell("uom_id", Cell::Id(unit)),
        )
        .await;
        let lines = [(item, 6, 1_904_487, Some(tax))];
        let order = order_of(&f, &mut tx, true, RawVals::new(), &lines).await;
        let deposit = draft_advance(&f, &mut tx, &order, true, "percentage", 25).await;
        shows(&mut tx, &deposit, "amount_total", "3170970.86").await;
        post(&mut tx, &deposit).await.unwrap();
        let lines = order.related(&mut tx, "order_line").await.unwrap();
        let line = lines.browse([lines.ids()[0]]).unwrap();
        let mut documents = Vec::new();
        for (delivered, due) in [("1", "1585485.43"), ("6", "7927427.13")] {
            let units = RawVals::new().set_cell("qty_delivered", Cell::Decimal(dec(delivered)));
            line.write(&mut tx, units).await.unwrap();
            let document = regular(&f, &mut tx, &order, true, None).await.unwrap();
            shows(&mut tx, &document, "amount_total", due).await;
            post(&mut tx, &document).await.unwrap();
            documents.push(document);
        }
        shows(&mut tx, &order, "advance_open", "0").await;
        let advances = advance_account(&mut tx, f.company, true).await;
        assert_eq!(posted_balance(&f, &mut tx, advances).await, Decimal::ZERO);

        // both invoices credited in full put the whole advance back
        for document in &documents {
            let note = credit(&f, &mut tx, document, "refund").await;
            post(&mut tx, &note).await.unwrap();
        }
        shows(&mut tx, &order, "advance_open", "3170970.86").await;
        assert_eq!(
            posted_balance(&f, &mut tx, advances).await,
            dec("-2856730.5")
        );
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}
