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

async fn write(tx: &mut Transaction, record: &Records, vals: RawVals) -> erp_fields::Result<()> {
    let record = record.clone();
    tx.savepoint(async move |tx| record.write(tx, vals).await)
        .await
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

#[test]
fn a_tax_in_use_keeps_its_calculation_and_is_not_deleted() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let account = tax_account(&f, &mut tx, "ISPUSE").await;
        for (sale, item) in [(true, f.desk), (false, f.service)] {
            let tax = vat(&mut tx, f.company, sale, account).await;
            let lines = [(item, 1, 1000, Some(tax))];
            let order = order_of(&f, &mut tx, sale, RawVals::new(), &lines).await;
            let tax = tax_record(&f, &tx, tax);
            let rate =
                |value: i64| RawVals::new().set_cell("amount", Cell::Decimal(Decimal::from(value)));
            // an order alone: a new rate is possible, a deletion is not
            write(&mut tx, &tax, rate(11)).await.unwrap();
            write(&mut tx, &tax, rate(10)).await.unwrap();
            let unlink = async |tx: &mut Transaction, tax: &Records| {
                let tax = tax.clone();
                tx.savepoint(async move |tx| tax.unlink(tx).await).await
            };
            let used = "A tax that is in use cannot be deleted: archive it instead.";
            assert_eq!(
                unlink(&mut tx, &tax).await.unwrap_err().message(),
                used,
                "sale: {sale}"
            );

            let document = regular(&f, &mut tx, &order, sale, None).await.unwrap();
            post(&mut tx, &document).await;
            // the same total on two accounts would split the credit note differently
            let share = |percent: i64| {
                RawVals::new().set_cell("factor_percent", Cell::Decimal(Decimal::from(percent)))
            };
            let mut shares = Vec::new();
            let lines = tax.related(&mut tx, "repartition_line_ids").await.unwrap();
            for line in lines.iter() {
                if line.cell(&mut tx, "repartition_type").await.unwrap() == text("tax") {
                    let document = line.cell(&mut tx, "document_type").await.unwrap();
                    shares.push(Command::update(id(line.ids()[0]), share(60)));
                    shares.push(Command::create(
                        share(40)
                            .set_cell("document_type", document)
                            .set_cell("repartition_type", text("tax"))
                            .set_cell("sequence", Cell::Int(9)),
                    ));
                }
            }
            for change in [
                RawVals::new().set_commands("repartition_line_ids", shares),
                rate(12),
                RawVals::new().set_cell("amount_type", text("division")),
                RawVals::new().set_cell("price_include_override", text("tax_included")),
                RawVals::new().set_cell("include_base_amount", Cell::Bool(true)),
                RawVals::new().set_cell("is_base_affected", Cell::Bool(false)),
            ] {
                let error = write(&mut tx, &tax, change).await.unwrap_err();
                assert_eq!(error.kind(), ErrorKind::Validation);
                assert!(
                    error.message().contains("Posted entries use the tax"),
                    "{error}"
                );
            }
            // the company default counts for a tax without a choice of its own
            let company = env_of(&tx, f.company)
                .records("res.company")
                .unwrap()
                .browse([f.company])
                .unwrap();
            let included =
                || RawVals::new().set_cell("account_price_include", text("tax_included"));
            let error = write(&mut tx, &company, included()).await.unwrap_err();
            assert!(
                error.message().contains("Price Include Override"),
                "{error}"
            );
            // what calculates the same may be written
            let same = rate(10)
                .set_cell("invoice_label", text("VAT"))
                .set_cell("sequence", Cell::Int(5))
                .set_cell("price_include_override", text("tax_excluded"));
            write(&mut tx, &tax, same).await.unwrap();
            write(&mut tx, &company, included()).await.unwrap();
            let excluded = RawVals::new().set_cell("account_price_include", text("tax_excluded"));
            write(&mut tx, &company, excluded).await.unwrap();

            let action = wizard(&mut tx, &document, "cancel").await.unwrap();
            let credit = opened(&env_of(&tx, f.company), action, "account.move");
            amount(&mut tx, &credit, "amount_total", 1100).await;

            // a tax of zero makes no tax item, and its document still needs it
            let zero = tax.copy(&mut tx, None).await.unwrap();
            write(&mut tx, &zero, rate(0)).await.unwrap();
            let free = [(item, 1, 1000, Some(zero.ids()[0]))];
            let order = order_of(&f, &mut tx, sale, RawVals::new(), &free).await;
            let document = regular(&f, &mut tx, &order, sale, None).await.unwrap();
            post(&mut tx, &document).await;
            amount(&mut tx, &document, "amount_total", 1000).await;
            assert_eq!(unlink(&mut tx, &zero).await.unwrap_err().message(), used);

            // the order of the taxes counts once one of them raises the base of the next
            let unused = tax.copy(&mut tx, None).await.unwrap();
            let compound = RawVals::new().set_cell("include_base_amount", Cell::Bool(true));
            write(&mut tx, &unused, compound).await.unwrap();
            let later = RawVals::new().set_cell("sequence", Cell::Int(6));
            let error = write(&mut tx, &tax, later).await.unwrap_err();
            assert!(
                error.message().contains("Posted entries use the tax"),
                "{error}"
            );
            unlink(&mut tx, &unused).await.unwrap();
        }
        // the database refuses it too, for a document that is saved at the same moment
        let links = tx
            .query(
                "SELECT conrelid::regclass::text FROM pg_constraint
                 WHERE contype='f' AND confrelid='account_tax'::regclass AND confdeltype='r'
                   AND conrelid::regclass::text IN ('account_move_line_account_tax_rel',
                       'account_tax_sale_order_line_rel', 'account_tax_purchase_order_line_rel')",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(links.len(), 3);
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}
