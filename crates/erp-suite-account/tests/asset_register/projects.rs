// SPDX-License-Identifier: MIT OR Apache-2.0
//! Projects under construction: which cost they collect, and how it leaves them.
use super::*;

/// The status, the cost and the open cost of a project.
async fn cost(tx: &mut Transaction, project: &Records) -> (String, Decimal, Decimal) {
    tx.invalidate_model("account.asset", None).await.unwrap();
    (
        string(project, tx, "state").await,
        decimal(project, tx, "cip_accumulated_amount").await,
        decimal(project, tx, "cip_unsettled_amount").await,
    )
}

fn model(tx: &Transaction, company: i64, name: &str) -> Records {
    tx.env()
        .with_company(company)
        .unwrap()
        .records(name)
        .unwrap()
}

/// A confirmed project whose cost goes to a new asset of `class`.
async fn project(
    tx: &mut Transaction,
    company: i64,
    l: &Ledger,
    name: &str,
    class: i64,
) -> (Records, Records) {
    let project = model(tx, company, "account.asset")
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", text(name))
                    .set_cell("asset_type", text("cip"))
                    .set_cell("acquisition_date", Cell::Date(d(2024, 1, 1)))
                    .set_cell("journal_id", Cell::Id(l.journal))
                    .set_cell("account_asset_id", Cell::Id(l.cip))
                    .set_cell("company_id", Cell::Id(company)),
            ],
        )
        .await
        .unwrap();
    project
        .call::<(), ()>(tx, "action_validate", ())
        .await
        .unwrap();
    let rule = model(tx, company, "account.asset.settlement.rule")
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("asset_id", Cell::Id(project.int().unwrap()))
                    .set_cell("name", text(name))
                    .set_cell("receiver_type", text("new_asset"))
                    .set_cell("target_category_id", Cell::Id(class)),
            ],
        )
        .await
        .unwrap();
    (project, rule)
}

/// A draft settlement of everything open.
async fn settlement(tx: &mut Transaction, company: i64, project: &Records, date: Date) -> Records {
    model(tx, company, "account.asset.settlement")
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", text("Capitalization"))
                    .set_cell("cip_asset_id", Cell::Id(project.int().unwrap()))
                    .set_cell("settlement_date", Cell::Date(date)),
            ],
        )
        .await
        .unwrap()
}

async fn settled(tx: &mut Transaction, company: i64, project: &Records, date: Date) -> Records {
    let settlement = settlement(tx, company, project, date).await;
    settlement
        .call::<(), ()>(tx, "action_post_settlement", ())
        .await
        .unwrap();
    settlement
}

/// The asset that a settlement of `project` created.
async fn created(tx: &mut Transaction, company: i64, project: &Records) -> Records {
    let id: i64 = tx
        .query(
            "SELECT id::int8 FROM account_asset WHERE source_cip_id = $1",
            &[&project.int().unwrap()],
        )
        .await
        .unwrap()[0]
        .get(0);
    model(tx, company, "account.asset").browse([id]).unwrap()
}

#[test]
fn a_settled_project_takes_the_costs_and_credits_that_come_later() {
    big_stack(later_costs);
}

async fn later_costs() {
    let fx = installed().await;
    let company = fx.company;
    let mut tx = fx.orm.begin(SUPERUSER_ID).await.unwrap();
    let l = ledger_accounts(&mut tx, company).await;
    let building = category(&mut tx, company, &l, "CLS-BLDG", "normal").await;
    let (hall, rule) = project(&mut tx, company, &l, "New hall", building).await;
    let hall_id = hall.int().unwrap();
    let book = async |tx: &mut Transaction, date: Date, value: &str| {
        let back = (-num(value)).to_string();
        let items = [(l.cip, value), (l.bank, back.as_str())];
        entry(tx, company, l.journal, date, &items, Some(hall_id), true).await
    };
    let is =
        |state: &str, collected: &str, open: &str| (state.to_owned(), num(collected), num(open));
    book(&mut tx, d(2024, 3, 10), "100").await;
    settled(&mut tx, company, &hall, d(2024, 4, 1)).await;
    let asset = created(&mut tx, company, &hall).await;
    assert_eq!(cost(&mut tx, &hall).await, is("settled", "100", "0"));

    // a late bill opens the project again, and taking it back settles the project again
    let late = book(&mut tx, d(2024, 5, 10), "20").await;
    assert_eq!(cost(&mut tx, &hall).await, is("cip", "120", "20"));
    late.call::<(), ()>(&mut tx, "button_draft", ())
        .await
        .unwrap();
    assert_eq!(cost(&mut tx, &hall).await, is("settled", "100", "0"));
    late.call::<(), ()>(&mut tx, "action_post", ())
        .await
        .unwrap();

    // from now on the project settles into the asset it created
    rule.write(
        &mut tx,
        RawVals::new()
            .set_cell("receiver_type", text("existing_asset"))
            .set_cell("target_asset_id", Cell::Id(asset.int().unwrap())),
    )
    .await
    .unwrap();
    let second = settlement(&mut tx, company, &hall, d(2024, 5, 31)).await;
    tx.commit().await.unwrap();
    drop(tx);

    // a cost that is posted while somebody settles is not left out: the settlement runs again
    let mut one = fx.orm.begin(SUPERUSER_ID).await.unwrap();
    let mut two = fx.orm.begin(SUPERUSER_ID).await.unwrap();
    two.query("SELECT 1 FROM account_asset", &[]).await.unwrap();
    book(&mut one, d(2024, 5, 20), "5").await;
    one.commit().await.unwrap();
    drop(one);
    let second_id = second.int().unwrap();
    let again = |tx: &Transaction| {
        model(tx, company, "account.asset.settlement")
            .browse([second_id])
            .unwrap()
    };
    let refused = again(&two)
        .call::<(), ()>(&mut two, "action_post_settlement", ())
        .await
        .unwrap_err();
    assert_eq!(refused.sqlstate(), Some("40001"), "{refused}");
    two.rollback().await.unwrap();
    drop(two);

    let mut tx = fx.orm.begin(SUPERUSER_ID).await.unwrap();
    let again = again(&tx);
    let hall = model(&tx, company, "account.asset")
        .browse([hall_id])
        .unwrap();
    let asset = model(&tx, company, "account.asset")
        .browse([asset.int().unwrap()])
        .unwrap();
    again
        .call::<(), ()>(&mut tx, "action_post_settlement", ())
        .await
        .unwrap();
    assert_eq!(cost(&mut tx, &hall).await, is("settled", "125", "0"));
    // value of the asset, its board, the fixed assets of the ledger and the account of the project
    let books = async |tx: &mut Transaction| {
        let board = installments(tx, asset.int().unwrap()).await;
        (
            decimal(&asset, tx, "original_value").await,
            board.iter().map(|line| line.1).sum::<Decimal>(),
            balance_of(tx, l.fixed).await,
            balance_of(tx, l.cip).await,
        )
    };
    let both = |value: &str, open: &str| (num(value), num(value), num(value), num(open));
    assert_eq!(books(&mut tx).await, both("125", "0"));

    // a credit lowers the asset; it is settled in full and never makes a new asset
    book(&mut tx, d(2024, 6, 10), "-45").await;
    assert_eq!(cost(&mut tx, &hall).await, is("cip", "80", "-45"));
    assert_eq!(decimal(&hall, &mut tx, "value_residual").await, num("-45"));
    let credit = settlement(&mut tx, company, &hall, d(2024, 6, 30)).await;
    let rule = model(&tx, company, "account.asset.settlement.rule")
        .browse([rule.int().unwrap()])
        .unwrap();
    for (record, field, value, expected) in [
        (
            &credit,
            "settlement_mode",
            "partial",
            "Full Final Settlement",
        ),
        (
            &rule,
            "receiver_type",
            "new_asset",
            "cannot create a new asset",
        ),
    ] {
        let error = tx
            .savepoint(async |tx| {
                record
                    .write(tx, RawVals::new().set_cell(field, text(value)))
                    .await?;
                credit
                    .call::<(), ()>(tx, "action_post_settlement", ())
                    .await
            })
            .await
            .unwrap_err();
        assert!(error.message().contains(expected), "{error}");
    }
    credit
        .call::<(), ()>(&mut tx, "action_post_settlement", ())
        .await
        .unwrap();
    assert_eq!(cost(&mut tx, &hall).await, is("settled", "80", "0"));
    assert_eq!(books(&mut tx).await, both("80", "0"));
    credit
        .call::<(), ()>(&mut tx, "action_reverse_settlement", ())
        .await
        .unwrap();
    assert_eq!(cost(&mut tx, &hall).await, is("cip", "80", "-45"));
    assert_eq!(books(&mut tx).await, both("125", "-45"));

    // more than the asset has left is refused
    book(&mut tx, d(2024, 6, 11), "-90").await;
    let credit = settlement(&mut tx, company, &hall, d(2024, 6, 30)).await;
    let error = tx
        .savepoint(async |tx| {
            credit
                .call::<(), ()>(tx, "action_post_settlement", ())
                .await
        })
        .await
        .unwrap_err();
    assert!(error.message().contains("left to depreciate"), "{error}");
    tx.rollback().await.unwrap();
}
