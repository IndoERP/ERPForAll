// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use erp_fields::Value;
use erp_orm::{Operation, UserId};

async fn portal_user(tx: &mut Transaction, world: &World, login: &str) -> i64 {
    let group = xmlid(tx, "base", "group_portal").await;
    tx.env()
        .records("res.users")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str(login.into()))
                    .set_cell("login", Cell::Str(login.into()))
                    .set_cell("partner_id", Cell::Id(world.customer))
                    .set_cell("company_id", Cell::Id(world.company))
                    .set_commands("company_ids", [Command::set([id(world.company)])])
                    .set_commands("group_ids", [Command::set([id(group)])]),
            ],
        )
        .await
        .unwrap()
        .int()
        .unwrap()
}

#[test]
fn portal_customer_reviews_and_signs_only_their_sent_quotation_once() {
    run(async {
        let (db, installed) = cloned_sale().await;
        let mut setup = erp_testkit::begin_audited_fixture(&installed, SUPERUSER_ID)
            .await
            .unwrap();
        admin(&mut setup).await;
        let buyer = world(&mut setup).await;
        let other = world(&mut setup).await;
        let uid = portal_user(&mut setup, &buyer, "Demo Buyer").await;
        let draft = new_order(&mut setup, &buyer).await;
        let unrelated = new_order(&mut setup, &other).await;
        let quote = order(
            &mut setup,
            &buyer,
            RawVals::new().set_cell("require_signature", Cell::Bool(true)),
        )
        .await;
        let service = lines::product(&mut setup, "Consultation", "service", "order").await;
        lines::product_line(&mut setup, &quote, service, 1).await;
        let seller = user(&mut setup, "seller", "group_sale_manager").await;
        let qid = quote.int().unwrap();
        let action = xmlid(&mut setup, "sale", "portal_quotations_action").await;
        act(&mut setup, &quote, "action_quotation_sent")
            .await
            .unwrap();
        act(&mut setup, &unrelated, "action_quotation_sent")
            .await
            .unwrap();
        setup.commit().await.unwrap();
        drop(setup);

        let orm = policy_orm(&db, &installed).await;
        let mut sending = orm.begin(UserId::new(seller).unwrap()).await.unwrap();
        let quote = sending
            .env()
            .with_company(buyer.company)
            .unwrap()
            .records("sale.order")
            .unwrap()
            .browse([qid])
            .unwrap();
        let composer: Value = quote
            .call(&mut sending, "action_prepare_quotation_email", ())
            .await
            .unwrap();
        let Value::Json(composer) = composer else {
            panic!("expected quotation composer")
        };
        let wizard = sending
            .env()
            .records("sale.quotation.send")
            .unwrap()
            .browse([composer["res_id"].as_i64().unwrap()])
            .unwrap();
        assert!(text(&mut sending, &wizard, "body").await.contains(&format!(
            "https://erp.example.test/erp/action-{action}?cids={}&active_id={qid}",
            buyer.company
        )));
        sending.commit().await.unwrap();
        drop(sending);

        let mut tx = orm.begin(UserId::new(uid).unwrap()).await.unwrap();
        let orders = tx
            .env()
            .with_company(buyer.company)
            .unwrap()
            .records("sale.order")
            .unwrap();
        assert!(
            orders
                .browse([qid])
                .unwrap()
                .check_access(&mut tx, Operation::Write)
                .await
                .is_err()
        );
        let Value::Json(index) = orders
            .call::<_, Value>(&mut tx, "portal_quotations", (0i64,))
            .await
            .unwrap()
        else {
            panic!("expected list")
        };
        assert_eq!(index["items"].as_array().unwrap().len(), 1);
        assert_eq!(index["items"][0]["id"], qid);
        for hidden in [draft.int().unwrap(), unrelated.int().unwrap()] {
            assert!(
                orders
                    .call::<_, Value>(&mut tx, "portal_quotation", (hidden,))
                    .await
                    .is_err()
            );
            assert!(
                orders
                    .call::<_, ()>(
                        &mut tx,
                        "portal_accept_quotation",
                        (hidden, String::new(), true)
                    )
                    .await
                    .is_err()
            );
        }
        let Value::Json(detail) = orders
            .call::<_, Value>(&mut tx, "portal_quotation", (qid,))
            .await
            .unwrap()
        else {
            panic!("expected quote")
        };
        assert_eq!(detail["lines"].as_array().unwrap().len(), 1);
        let revision = detail["revision"].as_str().unwrap().to_owned();
        assert!(
            orders
                .call::<_, ()>(
                    &mut tx,
                    "portal_accept_quotation",
                    (qid, revision.clone(), false)
                )
                .await
                .is_err()
        );
        assert!(
            orders
                .call::<_, ()>(
                    &mut tx,
                    "portal_accept_quotation",
                    (qid, "changed".to_owned(), true)
                )
                .await
                .is_err()
        );
        orders
            .call::<_, ()>(
                &mut tx,
                "portal_accept_quotation",
                (qid, revision.clone(), true),
            )
            .await
            .unwrap();
        let Value::Json(signed) = orders
            .call::<_, Value>(&mut tx, "portal_quotation", (qid,))
            .await
            .unwrap()
        else {
            panic!("expected accepted quote")
        };
        assert_eq!(signed["state"], "sale");
        assert_eq!(signed["signed_by"], "Demo Buyer");
        assert!(signed["signed_on"].is_string());
        tx.commit().await.unwrap();
        drop(tx);
        let mut again = orm.begin(UserId::new(uid).unwrap()).await.unwrap();
        again
            .env()
            .with_company(buyer.company)
            .unwrap()
            .records("sale.order")
            .unwrap()
            .call::<_, ()>(&mut again, "portal_accept_quotation", (qid, revision, true))
            .await
            .unwrap();
        again.commit().await.unwrap();
        drop(again);
        let mut staff = orm.begin(SUPERUSER_ID).await.unwrap();
        let record = staff
            .env()
            .records("sale.order")
            .unwrap()
            .browse([qid])
            .unwrap();
        assert_eq!(text(&mut staff, &record, "signed_by").await, "Demo Buyer");
        assert_eq!(text(&mut staff, &record, "state").await, "sale");
        let signed_on: Option<String> = staff
            .query(
                "SELECT to_jsonb(signed_on)#>>'{}' FROM sale_order WHERE id=$1",
                &[&qid],
            )
            .await
            .unwrap()[0]
            .get(0);
        assert_eq!(signed_on.as_deref(), signed["signed_on"].as_str());
    });
}
