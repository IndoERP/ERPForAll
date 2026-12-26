// SPDX-License-Identifier: MIT OR Apache-2.0
//! A payable clerk can bill a readable purchase without changing the order.
use super::*;

#[test]
fn an_accounting_user_bills_a_readable_purchase_without_purchase_write_access() {
    run(async {
        let f = setup().await;
        let mut seed = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let order_id = confirmed_purchase(&f, &mut seed, RawVals::new())
            .await
            .int()
            .unwrap();
        seed.commit().await.unwrap();
        drop(seed);
        let orm = policy_orm(&f.db, &f.installed).await;
        let mut tx = orm.begin(UserId::new(f.clerk).unwrap()).await.unwrap();
        let env = tx.env().with_company(f.company).unwrap();
        let order = env
            .records("purchase.order")
            .unwrap()
            .browse([order_id])
            .unwrap();
        let edit = RawVals::new().set_cell("partner_ref", text("Revised"));
        assert!(
            tx.savepoint(async |tx| order.write(tx, edit).await)
                .await
                .is_err()
        );
        order
            .call::<_, Value>(&mut tx, "action_register_deposit", ())
            .await
            .unwrap();
        let action: Value = order
            .call(&mut tx, "action_create_vendor_bill", ())
            .await
            .unwrap();
        let bill = opened(&env, action, "account.move");
        assert_eq!(
            bill.cell(&mut tx, "amount_total").await.unwrap(),
            Cell::Decimal(120.into())
        );
        for method in ["action_create_vendor_bill", "action_bill_remaining"] {
            let action: Value = order.call(&mut tx, method, ()).await.unwrap();
            assert_eq!(opened(&env, action, "account.move").ids(), bill.ids());
        }
        assert_eq!(
            order.cell(&mut tx, "partner_ref").await.unwrap(),
            Cell::Null
        );
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}

async fn order_picker(tx: &mut Transaction, bill: &Records, order: i64) -> Records {
    bill.env()
        .records("purchase.bill.order")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("bill_id", Cell::Id(bill.int().unwrap()))
                    .set_cell("order_id", Cell::Id(order)),
            ],
        )
        .await
        .unwrap()
}

#[test]
fn an_accounting_clerk_can_bill_two_orders_together_and_retry_without_duplicating_items() {
    run(async {
        let f = setup().await;
        let mut seed = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let first = confirmed_purchase(&f, &mut seed, RawVals::new())
            .await
            .int()
            .unwrap();
        let second = confirmed_purchase(&f, &mut seed, RawVals::new())
            .await
            .int()
            .unwrap();
        seed.commit().await.unwrap();
        drop(seed);
        let orm = policy_orm(&f.db, &f.installed).await;
        let mut tx = orm.begin(UserId::new(f.clerk).unwrap()).await.unwrap();
        let env = tx.env().with_company(f.company).unwrap();
        let date = erp_addon_base::company_calendar::business_date(&mut tx, f.company)
            .await
            .unwrap();
        // The same product on two POs and an existing line with its own sequence.
        let bill = env
            .records("account.move")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("move_type", text("in_invoice"))
                        .set_cell("partner_id", Cell::Id(f.vendor))
                        .set_cell("ref", text("Combined services"))
                        .set_cell("invoice_date", Cell::Date(date))
                        .set_commands(
                            "invoice_line_ids",
                            [Command::create(
                                RawVals::new()
                                    .set_cell("sequence", Cell::Int(91))
                                    .set_cell("name", text("Handling"))
                                    .set_cell("quantity", Cell::Decimal(Decimal::ONE))
                                    .set_cell("price_unit", Cell::Decimal(Decimal::from(10))),
                            )],
                        ),
                ],
            )
            .await
            .unwrap();
        bill.call::<_, Value>(&mut tx, "action_add_purchase_order", ())
            .await
            .unwrap();
        for order in [first, second] {
            let pick = order_picker(&mut tx, &bill, order).await;
            for _ in 0..2 {
                let result: Value = pick.call(&mut tx, "action_apply", ()).await.unwrap();
                assert_eq!(opened(&env, result, "account.move").ids(), bill.ids());
            }
            let source = env
                .records("purchase.order")
                .unwrap()
                .browse([order])
                .unwrap();
            assert_eq!(
                source.cell(&mut tx, "invoice_status").await.unwrap(),
                text("invoiced")
            );
            let action: Value = source
                .call(&mut tx, "action_create_vendor_bill", ())
                .await
                .unwrap();
            assert_eq!(opened(&env, action, "account.move").ids(), bill.ids());
        }
        assert_eq!(
            bill.cell(&mut tx, "purchase_order_count").await.unwrap(),
            Cell::Int(2)
        );
        assert_eq!(
            bill.cell(&mut tx, "amount_total").await.unwrap(),
            Cell::Decimal(250.into())
        );
        assert_eq!(
            bill.cell(&mut tx, "ref").await.unwrap(),
            text("Combined services")
        );
        let links = tx
            .query(
                "SELECT k.order_id, p.order_id, l.sequence::int8 FROM purchase_direct_bill_line k
             JOIN purchase_order_line p ON p.id=k.purchase_line_id
             JOIN account_move_line l ON l.id=k.bill_line_id AND l.move_id=k.bill_id
             WHERE k.bill_id=$1 ORDER BY l.sequence",
                &[&bill.int().unwrap()],
            )
            .await
            .unwrap();
        assert_eq!(links.len(), 2);
        for (row, (order, sequence)) in links.iter().zip([(first, 92_i64), (second, 93)]) {
            assert_eq!(row.get::<_, i64>(0), order);
            assert_eq!(row.get::<_, i64>(1), order);
            assert_eq!(row.get::<_, i64>(2), sequence);
        }
        let retry = order_picker(&mut tx, &bill, first).await;
        bill.call::<_, ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        assert!(
            tx.savepoint(async |tx| retry.call::<_, Value>(tx, "action_apply", ()).await)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}

#[test]
fn a_combined_vendor_bill_checks_terms_advances_and_its_other_orders_before_cancellation() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let (first, bill) = vendor_bill(&f, &mut tx, RawVals::new()).await;
        let term = xmlid(&mut tx, "account", "account_payment_term_30days").await;
        let later = confirmed_purchase(
            &f,
            &mut tx,
            RawVals::new().set_cell("payment_term_id", Cell::Id(term)),
        )
        .await;
        let advance = confirmed_purchase(&f, &mut tx, RawVals::new()).await;
        let deposit = advances::request(&mut tx, f.company, &advance, false, "fixed", 25).await;
        deposit
            .call::<_, Value>(&mut tx, "action_create_bill", ())
            .await
            .unwrap();
        for source in [&later, &advance] {
            let wrong = order_picker(&mut tx, &bill, source.int().unwrap()).await;
            assert!(
                tx.savepoint(async |tx| wrong.call::<_, Value>(tx, "action_apply", ()).await)
                    .await
                    .is_err()
            );
            assert_eq!(
                bill.cell(&mut tx, "amount_total").await.unwrap(),
                Cell::Decimal(120.into())
            );
        }
        let second = confirmed_purchase(&f, &mut tx, RawVals::new()).await;
        let wrong_vendor = env_of(&tx, f.company)
            .records("account.move")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("move_type", text("in_invoice"))
                        .set_cell("partner_id", Cell::Id(f.customer)),
                ],
            )
            .await
            .unwrap();
        let wrong = order_picker(&mut tx, &wrong_vendor, second.int().unwrap()).await;
        assert!(
            tx.savepoint(async |tx| wrong.call::<_, Value>(tx, "action_apply", ()).await)
                .await
                .is_err()
        );
        let right = order_picker(&mut tx, &bill, second.int().unwrap()).await;
        right
            .call::<_, Value>(&mut tx, "action_apply", ())
            .await
            .unwrap();
        assert_eq!(
            bill.cell(&mut tx, "amount_total").await.unwrap(),
            Cell::Decimal(240.into())
        );
        let blocked = tx
            .savepoint(async |tx| first.call::<_, ()>(tx, "button_cancel", ()).await)
            .await
            .unwrap_err();
        assert!(blocked.message().contains("shared bill"), "{blocked}");
        assert_eq!(bill.cell(&mut tx, "state").await.unwrap(), text("draft"));
        assert_eq!(
            first.cell(&mut tx, "state").await.unwrap(),
            text("purchase")
        );
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}
