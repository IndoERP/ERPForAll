//! The Actions menu entry points of `ir.actions.server`: `erp_bound_actions` lists the server
//! actions bound to a model for the caller, `erp_run` runs one as the caller.
use super::*;

/// Call `erp_run` as `uid`; committed on success, rolled back otherwise.
async fn erp_run(
    orm: &Orm,
    uid: i64,
    action: i64,
    model: &str,
    ids: &[i64],
) -> erp_fields::Result<Value> {
    let mut tx = orm.begin(UserId::new(uid).unwrap()).await.unwrap();
    let records = tx.env().records("ir.actions.server").unwrap();
    let result = records
        .call::<(i64, String, Vec<i64>), Value>(
            &mut tx,
            "erp_run",
            (action, model.to_owned(), ids.to_vec()),
        )
        .await;
    if result.is_ok() {
        tx.commit().await.unwrap();
    } else {
        tx.rollback().await.unwrap();
    }
    result
}

/// The `(id, name)` pairs `erp_bound_actions` answers `uid` for `model`.
async fn bound(orm: &Orm, uid: i64, model: &str) -> Vec<(i64, String)> {
    let mut tx = orm.begin(UserId::new(uid).unwrap()).await.unwrap();
    let records = tx.env().records("ir.actions.server").unwrap();
    let answer = records
        .call::<(String,), Value>(&mut tx, "erp_bound_actions", (model.to_owned(),))
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let Value::List(entries) = answer else {
        panic!("not a list: {answer:?}")
    };
    entries
        .iter()
        .map(|entry| {
            let Value::Map(map) = entry else {
                panic!("not a map: {entry:?}")
            };
            let (Some(Value::Int(id)), Some(Value::Str(name))) = (map.get("id"), map.get("name"))
            else {
                panic!("no id or name: {map:?}")
            };
            (*id, name.to_string())
        })
        .collect()
}

#[tokio::test]
async fn erp_run_runs_the_script_as_the_caller_and_answers_its_action() {
    let h = harness().await;
    let client = connect(&h).await;
    let seeded = seed(&client).await;
    let orm = policy_orm(&h).await;
    let first = record(&h, "x.partner", vals(&[("name", s("First"))])).await;
    let second = record(&h, "x.partner", vals(&[("name", s("Second"))])).await;
    let code = r#"
        for _, r in ipairs(records) do
            env.write("x.partner", {r.id}, {city = "Run city"})
        end
        action = {type = "ir.actions.act_url", url = "/ran/" .. #records}
    "#;
    let id = action(
        &h,
        "Run",
        seeded.partner_model,
        "code",
        vals(&[("code", s(code))]),
    )
    .await;
    let next = erp_run(&orm, seeded.demo, id, "x.partner", &[first, second])
        .await
        .unwrap();
    let Value::Json(next) = next else {
        panic!("not JSON: {next:?}")
    };
    assert_eq!(
        *next,
        json!({"type": "ir.actions.act_url", "url": "/ran/2"})
    );
    for partner in [first, second] {
        assert_eq!(
            read(&h, "x.partner", partner, "city").await,
            Value::str("Run city")
        );
    }
    let writer: i64 = client
        .query_one(
            "SELECT write_uid::int8 FROM x_partner WHERE id=$1",
            &[&first],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(writer, seeded.demo);
}

#[tokio::test]
async fn erp_run_answers_false_without_an_action_and_refuses_what_the_run_refuses() {
    let h = harness().await;
    let client = connect(&h).await;
    let seeded = seed(&client).await;
    let orm = policy_orm(&h).await;
    let partner = record(&h, "x.partner", vals(&[("name", s("Open"))])).await;
    let locked = record(&h, "x.partner", vals(&[("name", s("Locked"))])).await;
    let code = r#"env.write("x.partner", {record.id}, {city = "Quiet city"})"#;
    let id = action(
        &h,
        "Quiet",
        seeded.partner_model,
        "code",
        vals(&[("code", s(code))]),
    )
    .await;
    assert_eq!(
        erp_run(&orm, seeded.demo, id, "x.partner", &[partner])
            .await
            .unwrap(),
        Value::False
    );
    assert_eq!(
        read(&h, "x.partner", partner, "city").await,
        Value::str("Quiet city")
    );

    // an id that is not a database id never reaches the run
    let error = erp_run(&orm, seeded.demo, id, "x.partner", &[0])
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Validation, "{error:?}");
    assert_eq!(error.message(), "0 is not a record id");

    // the action is on another model than the records
    let error = erp_run(&orm, seeded.demo, id, "res.groups", &[seeded.group_runner])
        .await
        .unwrap_err();
    assert!(
        matches!(typed(&error), ServerActionError::ModelMismatch { .. }),
        "{error:?}"
    );

    // the caller may not write the record: nothing runs
    let error = erp_run(&orm, seeded.demo, id, "x.partner", &[locked])
        .await
        .unwrap_err();
    assert!(
        matches!(typed(&error), ServerActionError::AccessDenied { .. }),
        "{error:?}"
    );
    assert_eq!(read(&h, "x.partner", locked, "city").await, Value::False);
}

#[tokio::test]
async fn erp_bound_actions_lists_the_bound_server_actions_the_caller_may_see() {
    let h = harness().await;
    let client = connect(&h).await;
    let seeded = seed(&client).await;
    let orm = policy_orm(&h).await;
    let bind = || vals(&[("binding_model_id", Cell::Id(seeded.partner_model))]);
    let everyone = action(&h, "For everyone", seeded.partner_model, "code", bind()).await;
    let runners = action(
        &h,
        "For runners",
        seeded.partner_model,
        "code",
        bind().set_commands("group_ids", [Command::link(rid(seeded.group_runner))]),
    )
    .await;
    // not bound: it is run from elsewhere (a schedule, a parent action), never offered
    action(&h, "Unbound", seeded.partner_model, "code", vals(&[])).await;

    assert_eq!(
        bound(&orm, seeded.demo, "x.partner").await,
        [(everyone, "For everyone".to_owned())]
    );
    assert_eq!(
        bound(&orm, seeded.runner, "x.partner").await,
        [
            (everyone, "For everyone".to_owned()),
            (runners, "For runners".to_owned())
        ]
    );
    assert!(bound(&orm, seeded.demo, "x.country").await.is_empty());
}

async fn change_binding(
    orm: &Orm,
    uid: i64,
    id: i64,
    method: &'static str,
) -> erp_fields::Result<Value> {
    let mut tx = orm.begin(UserId::new(uid).unwrap()).await.unwrap();
    let action = tx
        .env()
        .records("ir.actions.server")
        .unwrap()
        .browse([id])
        .unwrap();
    let result = action.call::<(), Value>(&mut tx, method, ()).await;
    if result.is_ok() {
        tx.commit().await.unwrap();
    } else {
        tx.rollback().await.unwrap();
    }
    result
}

#[tokio::test]
async fn contextual_action_buttons_bind_the_own_model_and_unbind_without_deleting() {
    let h = harness().await;
    let client = connect(&h).await;
    let seeded = seed(&client).await;
    let orm = policy_orm(&h).await;
    let id = action(&h, "Contextual", seeded.partner_model, "code", vals(&[])).await;

    assert!(bound(&orm, seeded.demo, "x.partner").await.is_empty());
    let denied = change_binding(&orm, seeded.demo, id, "create_action")
        .await
        .unwrap_err();
    assert_eq!(denied.kind(), ErrorKind::Access);
    assert!(bound(&orm, seeded.demo, "x.partner").await.is_empty());

    for _ in 0..2 {
        assert_eq!(
            change_binding(&orm, seeded.admin, id, "create_action")
                .await
                .unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            bound(&orm, seeded.demo, "x.partner").await,
            [(id, "Contextual".to_owned())]
        );
        assert!(bound(&orm, seeded.demo, "x.country").await.is_empty());
    }

    let denied = change_binding(&orm, seeded.demo, id, "unlink_action")
        .await
        .unwrap_err();
    assert_eq!(denied.kind(), ErrorKind::Access);
    assert_eq!(
        bound(&orm, seeded.demo, "x.partner").await,
        [(id, "Contextual".to_owned())]
    );
    assert_eq!(
        change_binding(&orm, seeded.admin, id, "unlink_action")
            .await
            .unwrap(),
        Value::Bool(true)
    );
    assert!(bound(&orm, seeded.demo, "x.partner").await.is_empty());
    assert_eq!(
        read(&h, "ir.actions.server", id, "name").await,
        Value::str("Contextual")
    );

    let scheduled = action(
        &h,
        "Scheduled",
        seeded.partner_model,
        "code",
        vals(&[("usage", s("ir_cron"))]),
    )
    .await;
    let refused = change_binding(&orm, seeded.admin, scheduled, "create_action")
        .await
        .unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Validation);
    assert!(bound(&orm, seeded.demo, "x.partner").await.is_empty());

    // a binding configured directly for another model is not moved by the button
    let elsewhere = action(
        &h,
        "Elsewhere",
        seeded.partner_model,
        "code",
        vals(&[("binding_model_id", Cell::Id(seeded.country_model))]),
    )
    .await;
    let refused = change_binding(&orm, seeded.admin, elsewhere, "create_action")
        .await
        .unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Validation);
    assert_eq!(
        bound(&orm, seeded.demo, "x.country").await,
        [(elsewhere, "Elsewhere".to_owned())]
    );
    assert!(bound(&orm, seeded.demo, "x.partner").await.is_empty());
}
