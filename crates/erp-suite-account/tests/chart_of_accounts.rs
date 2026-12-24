// SPDX-License-Identifier: MIT OR Apache-2.0
//! The chart opens with headings derived from the existing account classifications.
#![allow(clippy::unwrap_used, clippy::panic, reason = "integration fixture")]

#[allow(dead_code, reason = "Only the common ledger fixture is used here.")]
mod history_fixture;
#[allow(dead_code, reason = "shared installation fixture")]
mod installed;

use erp_addon_web::metadata_test_support::{test_get_views, test_load_action_views};
use erp_orm::WebReadGroup;
use erp_sdk::{Cell, Domain, Operator, RawVals, SUPERUSER_ID, Value, serde_json::json};
use erp_views::wire::ViewNode;
use history_fixture::{create, ledger};
use installed::{account, big_stack, install, xml_id};

fn headings(result: Value, field: &str) -> Vec<(Value, Value)> {
    let Value::List(groups) = result.dict().unwrap().get("groups").unwrap() else {
        panic!("expected account groups");
    };
    groups
        .iter()
        .map(|group| {
            let row = group.dict().unwrap();
            (row.get(field).unwrap(), row.get("__count").unwrap())
        })
        .collect()
}

#[test]
fn chart_groups_accounts_by_category_then_type_without_parent_accounts() {
    big_stack(|| async {
        let (_db, orm) = install("account").await;
        let mut tx = erp_testkit::begin_audited_fixture(&orm, SUPERUSER_ID)
            .await
            .unwrap();
        let company = xml_id(&mut tx, "base", "main_company").await;
        let env = tx.env().with_company(company).unwrap();
        let action = xml_id(&mut tx, "account", "action_account_form").await;
        let search = xml_id(&mut tx, "account", "view_account_search").await;
        let chart = test_load_action_views(&env, &mut tx, action, 32 * 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(json!(chart.action.search_view_id), search);
        let context = json!(chart.action.context);
        let defaults = context["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|node| node["value"]["value"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            defaults,
            [
                "search_default_groupby_group",
                "1",
                "search_default_groupby_type",
                "1"
            ]
        );
        let views = test_get_views(
            &env,
            &mut tx,
            "account.account",
            vec![Value::list([Value::Int(search), Value::str("search")])],
            32 * 1024 * 1024,
        )
        .await
        .unwrap();
        assert!(views.views[0].nodes.iter().any(|node| matches!(node,
            ViewNode::SearchField { field, .. } if field.name == "code"
        )));
        for (filter, field) in [
            ("groupby_group", "internal_group"),
            ("groupby_type", "account_type"),
            ("groupby_parent", "parent_id"),
        ] {
            assert!(
                views.views[0].nodes.iter().any(|node| matches!(node,
                    ViewNode::SearchFilter { name, context: Some(ctx), .. }
                    if name == filter && json!(ctx)["nodes"][1]["value"]["value"] == field
                )),
                "missing grouping {filter}"
            );
        }

        for (code, kind) in [
            ("3000", "equity"),
            ("2000", "liability_current"),
            ("1200", "asset_current"),
            ("1100", "asset_cash"),
        ] {
            account(&mut tx, company, code, kind).await;
        }
        let accounts = env.records("account.account").unwrap();
        let groups = accounts
            .web_read_group(
                &mut tx,
                WebReadGroup::new(Domain::TRUE, ["internal_group", "account_type"]),
            )
            .await
            .unwrap();
        assert_eq!(
            headings(groups, "internal_group"),
            [
                (Value::str("asset"), Value::Int(2)),
                (Value::str("liability"), Value::Int(1)),
                (Value::str("equity"), Value::Int(1)),
            ]
        );
        let assets = Domain::condition("internal_group", Operator::Eq, "asset").unwrap();
        let types = accounts
            .web_read_group(&mut tx, WebReadGroup::new(assets, ["account_type"]))
            .await
            .unwrap();
        assert_eq!(
            headings(types, "account_type"),
            [
                (Value::str("asset_cash"), Value::Int(1)),
                (Value::str("asset_current"), Value::Int(1)),
            ]
        );
        tx.rollback().await.unwrap();
    });
}

#[test]
fn a_company_tree_shares_one_chart() {
    big_stack(company_tree_chart);
}

async fn company_tree_chart() {
    let (_h, mut tx, env, currency, root) = ledger().await;
    let company = |name: &str, parent: Option<i64>| {
        let vals = RawVals::new()
            .set_cell("name", Cell::Str(name.into()))
            .set_cell("currency_id", Cell::Id(currency));
        match parent {
            Some(parent) => vals.set_cell("parent_id", Cell::Id(parent)),
            None => vals,
        }
    };
    let companies = env.records("res.company").unwrap();
    let activate = "action_activate_chart_template";

    // a branch uses the accounts of its root company
    let branch = create(&mut tx, &env, "res.company", company("Branch", Some(root))).await;
    for id in [root, branch] {
        let company = companies.browse([id]).unwrap();
        company.call::<_, ()>(&mut tx, activate, ()).await.unwrap();
    }
    tx.flush().await.unwrap();
    let shared: bool = tx
        .query(
            "SELECT b.transfer_account_id = r.transfer_account_id AND NOT EXISTS ( \
                 SELECT 1 FROM account_account_res_company_rel WHERE res_company_id = b.id) \
             FROM res_company b JOIN res_company r ON r.id = b.parent_id WHERE b.id = $1",
            &[&branch],
        )
        .await
        .unwrap()[0]
        .get(0);
    assert!(shared);

    // a bank journal creates an account of its own company, with a code the tree does not use
    for (owner, code) in [(root, "102001"), (branch, "102002")] {
        let journal = create(
            &mut tx,
            &env.with_company(owner).unwrap(),
            "account.journal",
            RawVals::new()
                .set_cell("name", Cell::Str("Bank".into()))
                .set_cell("code", Cell::Str("BNK".into()))
                .set_cell("type", Cell::Str("bank".into())),
        )
        .await;
        tx.flush().await.unwrap();
        let rows = tx
            .query(
                "SELECT m.code::text, m.company_id::int8, r.res_company_id::int8 \
                 FROM account_journal j \
                 JOIN account_account_code m ON m.account_id = j.default_account_id \
                 JOIN account_account_res_company_rel r ON r.account_account_id = m.account_id \
                 WHERE j.id = $1",
                &[&journal],
            )
            .await
            .unwrap();
        let rows: Vec<(String, i64, i64)> = rows
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect();
        assert_eq!(rows, [(code.to_owned(), root, owner)]);
    }

    // an account of a branch alone never becomes a default account of its root company
    let other = create(&mut tx, &env, "res.company", company("Other", None)).await;
    let own = create(&mut tx, &env, "res.company", company("Own", Some(other))).await;
    let own = companies.browse([own]).unwrap();
    own.call::<_, ()>(&mut tx, activate, ()).await.unwrap();
    let other = companies.browse([other]).unwrap();
    let error = tx
        .savepoint(async |tx| other.call::<_, ()>(tx, activate, ()).await)
        .await
        .unwrap_err();
    assert!(
        error
            .message()
            .contains("Another account of this company tree already uses this code."),
        "{error:?}"
    );
    tx.rollback().await.unwrap();
}
