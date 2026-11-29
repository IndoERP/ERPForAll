// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installed portal and its JSON-2 methods under real customer and agent policies.
#![allow(clippy::unwrap_used, reason = "disposable database fixtures")]

mod common;
use erp_fields::{Cell, ErrorKind, RecId, Value, ValueMap};
use erp_orm::{
    BeginOptions, Command, Operation, OperationIdentity, Orm, RawVals, SUPERUSER_ID, Transaction,
    UserId,
    rpc::{BindError, Exposure, RpcArgs},
};
use serde_json::Value as Json;

async fn create(tx: &mut Transaction, model: &str, values: RawVals) -> i64 {
    tx.env()
        .records(model)
        .unwrap()
        .create(tx, vec![values])
        .await
        .unwrap()
        .int()
        .unwrap()
}

async fn xid(tx: &mut Transaction, module: &str, name: &str) -> i64 {
    tx.query(
        "SELECT res_id::bigint FROM ir_model_data WHERE module=$1 AND name=$2",
        &[&module, &name],
    )
    .await
    .unwrap()[0]
        .get(0)
}

async fn user(tx: &mut Transaction, login: &str, company: i64, org: i64, group: i64) -> (i64, i64) {
    let contact = create(
        tx,
        "res.partner",
        RawVals::new()
            .set_cell("name", Cell::Str(login.into()))
            .set_cell("parent_id", Cell::Id(org))
            .set_cell("company_id", Cell::Id(company)),
    )
    .await;
    let uid = create(
        tx,
        "res.users",
        RawVals::new()
            .set_cell("login", Cell::Str(login.into()))
            .set_cell("partner_id", Cell::Id(contact))
            .set_cell("name", Cell::Str(login.into()))
            .set_cell("company_id", Cell::Id(company))
            .set_commands(
                "company_ids",
                [Command::Set(vec![RecId::from_real(company).unwrap()])],
            )
            .set_commands(
                "group_ids",
                [Command::Set(vec![RecId::from_real(group).unwrap()])],
            ),
    )
    .await;
    (uid, contact)
}

async fn call(
    tx: &mut Transaction,
    method: &str,
    args: &[(&str, Value)],
) -> erp_fields::Result<Json> {
    let model = tx.env().records("helpdesk.ticket")?;
    let Some(Exposure::Exposed(exposed)) = tx.exposure().get(model.model_id(), method).cloned()
    else {
        return Err(erp_fields::Error::invariant(format!(
            "Missing RPC {method}"
        )));
    };
    let vals = ValueMap::from_iter(args.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
    let out = match exposed.call(tx, model, RpcArgs::new(vals)).await {
        Ok(v) => v,
        Err(BindError::Call(err)) => return Err(err),
        Err(e) => {
            return Err(erp_fields::Error::invariant(format!(
                "{method} RPC arguments: {e}"
            )));
        }
    };
    match out {
        Value::Bytes(raw) => Ok(Json::String(erp_fields::base64::encode(&raw))),
        other => erp_fields::convert::value_to_json(&other),
    }
}

async fn start(orm: &Orm, uid: i64) -> Transaction {
    orm.begin_opts(
        BeginOptions::new(UserId::new(uid).unwrap())
            .operation_identity(OperationIdentity::generate().unwrap()),
    )
    .await
    .unwrap()
}

#[test]
fn reporter_can_reply_and_download_while_pic_can_monitor_until_revoked() {
    common::run(|| async {
        let (db, installed) = common::installed(&["helpdesk"], false).await;
        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let company = xid(&mut tx, "base", "main_company").await;
        let team = xid(&mut tx, "helpdesk", "team_support").await;
        let group = xid(&mut tx, "base", "group_portal").await;
        let agent_group = xid(&mut tx, "helpdesk", "group_helpdesk_agent").await;
        let org = create(
            &mut tx,
            "res.partner",
            RawVals::new().set_cell("name", Cell::Str("Customer AC".into())),
        )
        .await;
        common::ensure_admin(&mut tx, company).await;
        let (reporter, reporter_contact) =
            user(&mut tx, "customer-reporter", company, org, group).await;
        let other_org = create(
            &mut tx,
            "res.partner",
            RawVals::new().set_cell("name", Cell::Str("Other customer organization".into())),
        )
        .await;
        let (other_pic, other_pic_contact) =
            user(&mut tx, "other-supervisor", company, other_org, group).await;
        create(
            &mut tx,
            "helpdesk.portal.grant",
            RawVals::new()
                .set_cell("contact_id", Cell::Id(other_pic_contact))
                .set_cell("organization_id", Cell::Id(other_org))
                .set_cell("company_id", Cell::Id(company)),
        )
        .await;
        let (pic, contact) = user(&mut tx, "customer-supervisor", company, org, group).await;
        let (other, _) = user(&mut tx, "customer-peer", company, org, group).await;
        let (agent, _) = user(&mut tx, "support-agent", company, org, agent_group).await;
        let grant = create(
            &mut tx,
            "helpdesk.portal.grant",
            RawVals::new()
                .set_cell("contact_id", Cell::Id(contact))
                .set_cell("organization_id", Cell::Id(org))
                .set_cell("company_id", Cell::Id(company)),
        )
        .await;
        tx.commit().await.unwrap();
        drop(tx);

        let orm = common::policy_orm(&db, &installed).await;
        let mut tx = start(&orm, reporter).await;
        let index = call(&mut tx, "portal_index", &[("before_id", 0.into())])
            .await
            .unwrap();
        assert!(
            index["teams"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == team)
        );
        let detail = call(
            &mut tx,
            "portal_create",
            &[
                ("team_id", team.into()),
                ("subject", "Damaged delivery".into()),
                ("body", "Broken latch".into()),
            ],
        )
        .await
        .unwrap();
        let ticket = detail["id"].as_i64().unwrap();
        assert_eq!(detail["owner"], "Customer Support");
        assert!(detail["next_update_at"].is_string());
        let ticket_arg = ("ticket_id", Value::Int(ticket));
        let reply = call(
            &mut tx,
            "portal_reply",
            &[
                ticket_arg.clone(),
                ("body", "See attached photo".into()),
                ("filename", "evidence.txt".into()),
                ("content", "AAH/".into()),
            ],
        )
        .await
        .unwrap();
        let file = reply["events"][0]["files"][0]["id"].as_i64().unwrap();
        assert_eq!(
            call(
                &mut tx,
                "portal_file",
                &[ticket_arg.clone(), ("file_id", file.into())]
            )
            .await
            .unwrap(),
            "AAH/"
        );
        assert!(
            !tx.env()
                .records("helpdesk.ticket")
                .unwrap()
                .has_access(&mut tx, Operation::Read)
                .await
                .unwrap()
        );
        assert!(
            !tx.env()
                .records("helpdesk.public.file")
                .unwrap()
                .has_access(&mut tx, Operation::Read)
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        drop(tx);

        let mut tx = start(&orm, agent).await;
        let hidden = "Private diagnosis for the service team.";
        let request = erp_addon_mail::PostRequest::new(erp_addon_mail::Body::Text(hidden.into()));
        let record = tx
            .env()
            .records("helpdesk.ticket")
            .unwrap()
            .browse([ticket])
            .unwrap();
        let _: erp_addon_mail::Posted = record
            .call(&mut tx, "message_post", (request,))
            .await
            .unwrap();
        let update = call(
            &mut tx,
            "agent_reply",
            &[
                ticket_arg.clone(),
                ("body", "Replacement requested".into()),
                ("filename", "".into()),
                ("content", "".into()),
            ],
        )
        .await
        .unwrap();
        assert_eq!(update["events"][0]["kind"], "agent");
        let promised = erp_fields::DateTime::from_micros(
            erp_fields::DateTime::now().micros() + 7 * 86_400_000_000,
        )
        .to_string();
        let promise = call(
            &mut tx,
            "agent_promise",
            &[
                ticket_arg.clone(),
                ("at", Value::str(&promised)),
                ("next_action", "Inspect the replacement".into()),
                ("reason", "New inspection appointment".into()),
            ],
        )
        .await
        .unwrap();
        assert_eq!(promise["next_action"], "Inspect the replacement");
        assert_eq!(promise["next_update_at"], promised);
        assert_eq!(promise["events"][0]["kind"], "promise");
        assert!(
            promise["events"][0]["body"]
                .as_str()
                .unwrap()
                .contains("New inspection appointment")
        );
        tx.commit().await.unwrap();
        drop(tx);

        let mut tx = start(&orm, pic).await;
        let detail = call(&mut tx, "portal_detail", std::slice::from_ref(&ticket_arg))
            .await
            .unwrap();
        assert_eq!(detail["can_reply"], false);
        assert!(!detail.to_string().contains(hidden));
        assert_eq!(
            call(
                &mut tx,
                "portal_file",
                &[ticket_arg.clone(), ("file_id", file.into())]
            )
            .await
            .unwrap(),
            "AAH/"
        );
        assert_eq!(
            call(
                &mut tx,
                "portal_reply",
                &[
                    ticket_arg.clone(),
                    ("body", "PIC".into()),
                    ("filename", "".into()),
                    ("content", "".into())
                ]
            )
            .await
            .unwrap_err()
            .kind(),
            ErrorKind::Access
        );
        tx.rollback().await.unwrap();
        drop(tx);

        let mut tx = start(&orm, other).await;
        assert_eq!(
            call(&mut tx, "portal_detail", std::slice::from_ref(&ticket_arg))
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::Access
        );
        tx.rollback().await.unwrap();
        drop(tx);
        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        tx.env()
            .records("res.partner")
            .unwrap()
            .browse([reporter_contact])
            .unwrap()
            .write(
                &mut tx,
                RawVals::new().set_cell("parent_id", Cell::Id(other_org)),
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();
        drop(tx);
        let mut tx = start(&orm, other_pic).await;
        assert_eq!(
            call(&mut tx, "portal_detail", std::slice::from_ref(&ticket_arg))
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::Access
        );
        tx.rollback().await.unwrap();
        drop(tx);

        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        tx.env()
            .records("helpdesk.portal.grant")
            .unwrap()
            .browse([grant])
            .unwrap()
            .unlink(&mut tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        drop(tx);
        let mut tx = start(&orm, pic).await;
        assert_eq!(
            call(
                &mut tx,
                "portal_file",
                &[ticket_arg, ("file_id", file.into())]
            )
            .await
            .unwrap_err()
            .kind(),
            ErrorKind::Access
        );
    });
}
