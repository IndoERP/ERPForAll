// SPDX-License-Identifier: MIT OR Apache-2.0
//! Purchase actions on a fully installed procurement stack, including competing draft RFQs.
use super::{installed, run};
use erp_fields::{Cell, Decimal, ErrorKind};
use erp_orm::{Command, Env, RawVals, Records, SUPERUSER_ID, Transaction};
use erp_sdk::Value;

async fn quote(tx: &mut Transaction, env: &Env, request: &Records) -> (Records, Records) {
    let Value::Json(action) = request.call(tx, "action_create_rfq", ()).await.unwrap() else {
        panic!("expected a native PO form action")
    };
    let id = action["res_id"].as_i64().unwrap();
    let po = env.records("purchase.order").unwrap().browse([id]).unwrap();
    let line: i64 = tx
        .query(
            "SELECT id::int8 FROM purchase_order_line WHERE order_id=$1",
            &[&id],
        )
        .await
        .unwrap()[0]
        .get(0);
    (
        po,
        env.records("purchase.order.line")
            .unwrap()
            .browse([line])
            .unwrap(),
    )
}

#[test]
fn conversion_respects_approved_demand_and_restores_only_an_open_request() {
    run(async {
        let (_db, orm, _) = installed().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let company: i64 = tx.query("SELECT res_id::int8 FROM ir_model_data WHERE module='base' AND name='main_company'", &[]).await.unwrap()[0].get(0);
        let unit: i64 = tx.query("SELECT res_id::int8 FROM ir_model_data WHERE module='uom' AND name='product_uom_unit'", &[]).await.unwrap()[0].get(0);
        let env = tx.env().with_company(company).unwrap();
        let vendor = env
            .records("res.partner")
            .unwrap()
            .create(
                &mut tx,
                vec![RawVals::new().set_cell("name", Cell::Str("Request Vendor".into()))],
            )
            .await
            .unwrap();
        let product = env
            .records("product.product")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("name", Cell::Str("Requested service".into()))
                        .set_cell("type", Cell::Str("service".into()))
                        .set_cell("uom_id", Cell::Id(unit)),
                ],
            )
            .await
            .unwrap();
        let request = env
            .records("purchase.request")
            .unwrap()
            .create(
                &mut tx,
                vec![RawVals::new().set_cell("vendor_id", Cell::Id(vendor.ids()[0]))],
            )
            .await
            .unwrap();
        let source = env
            .records("purchase.request.line")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("request_id", Cell::Id(request.ids()[0]))
                        .set_cell("product_id", Cell::Id(product.ids()[0]))
                        .set_cell("price_unit", Cell::Decimal(Decimal::from(100)))
                        .set_cell("product_qty", Cell::Decimal(Decimal::from(10))),
                ],
            )
            .await
            .unwrap();
        let _: () = request.call(&mut tx, "action_submit", ()).await.unwrap();
        let buyer_group: i64 = tx.query("SELECT res_id::int8 FROM ir_model_data WHERE module='purchase' AND name='group_purchase_user'", &[]).await.unwrap()[0].get(0);
        let buyer = env
            .records("res.users")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("name", Cell::Str("Request Buyer".into()))
                        .set_cell("login", Cell::Str("request-buyer".into()))
                        .set_cell("company_id", Cell::Id(company))
                        .set_commands(
                            "company_ids",
                            [Command::set([
                                erp_fields::RecId::from_real(company).unwrap()
                            ])],
                        )
                        .set_commands(
                            "group_ids",
                            [Command::set([
                                erp_fields::RecId::from_real(buyer_group).unwrap()
                            ])],
                        ),
                ],
            )
            .await
            .unwrap();
        let as_buyer = env
            .with_user(buyer.ids()[0])
            .records("purchase.request")
            .unwrap()
            .browse(request.ids())
            .unwrap();
        let denied = as_buyer
            .call::<_, Value>(&mut tx, "action_approve", ())
            .await
            .unwrap_err();
        assert_eq!(denied.kind(), ErrorKind::Access);
        let _: Value = request.call(&mut tx, "action_approve", ()).await.unwrap();
        // A rejected ORM write poisons its transaction until rollback. Isolate the
        // attempted edit so the RFQs below run on the original approved demand.
        let denied = tx
            .savepoint(async |tx| {
                source
                    .write(
                        tx,
                        RawVals::new().set_cell("price_unit", Cell::Decimal(Decimal::ONE)),
                    )
                    .await
            })
            .await
            .unwrap_err();
        assert_eq!(denied.kind(), ErrorKind::Validation);
        assert_eq!(
            denied.message(),
            "The request must have status draft for this operation."
        );
        assert_eq!(
            source.cell(&mut tx, "price_unit").await.unwrap(),
            Cell::Decimal(Decimal::from(100))
        );
        let (first, line) = quote(&mut tx, &env, &request).await;
        let (competing, _) = quote(&mut tx, &env, &request).await;
        assert_eq!(
            line.cell(&mut tx, "request_line_id").await.unwrap(),
            Cell::Id(source.ids()[0])
        );
        line.write(
            &mut tx,
            RawVals::new().set_cell("product_qty", Cell::Decimal(Decimal::from(3))),
        )
        .await
        .unwrap();
        let _: () = first.call(&mut tx, "button_confirm", ()).await.unwrap();
        let err = competing
            .call::<_, ()>(&mut tx, "button_confirm", ())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Validation);
        assert!(
            err.to_string()
                .contains("exceed the approved purchase request"),
            "{err}"
        );
        let (_, outstanding) = quote(&mut tx, &env, &request).await;
        assert_eq!(
            outstanding.cell(&mut tx, "product_qty").await.unwrap(),
            Cell::Decimal(Decimal::from(7))
        );
        let _: () = first.call(&mut tx, "button_cancel", ()).await.unwrap();
        let (_, restored) = quote(&mut tx, &env, &request).await;
        assert_eq!(
            restored.cell(&mut tx, "product_qty").await.unwrap(),
            Cell::Decimal(Decimal::from(10))
        );
        let _: () = request.call(&mut tx, "action_close", ()).await.unwrap();
        let err = competing
            .call::<_, ()>(&mut tx, "button_confirm", ())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Validation);
        assert!(
            err.to_string().contains("approved, open purchase request"),
            "{err}"
        );
        assert_eq!(
            competing.cell(&mut tx, "state").await.unwrap(),
            Cell::Str("draft".into())
        );
    });
}
