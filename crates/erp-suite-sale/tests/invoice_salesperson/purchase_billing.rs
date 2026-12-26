// SPDX-License-Identifier: MIT OR Apache-2.0
//! A payable clerk can bill a readable purchase without changing the order.
use super::*;

#[test]
fn an_accounting_user_bills_a_readable_purchase_without_purchase_write_access() {
    run(async {
        let f = setup().await;
        let mut seed = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let order_id = confirmed_purchase(&f, &mut seed, RawVals::new()).await.int().unwrap();
        seed.commit().await.unwrap();
        drop(seed);
        let orm = policy_orm(&f.db, &f.installed).await;
        let mut tx = orm.begin(UserId::new(f.clerk).unwrap()).await.unwrap();
        let env = tx.env().with_company(f.company).unwrap();
        let order = env.records("purchase.order").unwrap().browse([order_id]).unwrap();
        let edit = RawVals::new().set_cell("partner_ref", text("Revised"));
        assert!(tx.savepoint(async |tx| order.write(tx, edit).await).await.is_err());
        order.call::<_, Value>(&mut tx, "action_register_deposit", ()).await.unwrap();
        let action: Value = order.call(&mut tx, "action_create_vendor_bill", ()).await.unwrap();
        let bill = opened(&env, action, "account.move");
        assert_eq!(bill.cell(&mut tx, "amount_total").await.unwrap(), Cell::Decimal(120.into()));
        for method in ["action_create_vendor_bill", "action_bill_remaining"] {
            let action: Value = order.call(&mut tx, method, ()).await.unwrap();
            assert_eq!(opened(&env, action, "account.move").ids(), bill.ids());
        }
        assert_eq!(order.cell(&mut tx, "partner_ref").await.unwrap(), Cell::Null);
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}
