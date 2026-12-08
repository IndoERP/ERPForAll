// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, reason = "integration fixture")]
use erp_sdk::{Command, ErrorKind, prelude::*};
mod history_fixture;
use history_fixture::{create, d, dec, external};

fn original(name: &str, debit: &str, credit: &str, amount: &str) -> Value {
    issued(name, debit, credit, [amount; 3])
}
/// `amounts`: company currency, the debit item's currency, the credit item's currency.
fn issued(name: &str, debit: &str, credit: &str, amounts: [&str; 3]) -> Value {
    Value::Map(Arc::new(
        [
            ("reference", Value::str(format!("historic.{name}"))),
            ("debit_ref", Value::str(format!("historic.{debit}"))),
            ("credit_ref", Value::str(format!("historic.{credit}"))),
            ("max_date", Value::str("2020-02-02")),
            ("amount", Value::str(amounts[0])),
            ("debit_amount_currency", Value::str(amounts[1])),
            ("credit_amount_currency", Value::str(amounts[2])),
            ("full_reference", Value::False),
            ("source_digest", Value::str("a".repeat(64))),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    ))
}
async fn apply(tx: &mut Transaction, env: &Env, input: Vec<Value>) -> Result<Vec<i64>> {
    env.records("account.partial.reconcile")?
        .call(tx, "action_restore_open_allocations", (input,))
        .await
}

#[tokio::test]
async fn exact_original_amount_survives_repeat_rollback_and_subsequent_unmatch() {
    let (h, mut tx, env, cur, company) = history_fixture::ledger().await;
    let account = |code: &str, group: &str| {
        RawVals::new()
            .set_cell("name", Cell::Str(code.into()))
            .set_cell("code", Cell::Str(code.into()))
            .set_cell("account_type", Cell::Str(group.into()))
    };
    let control = create(
        &mut tx,
        &env,
        "account.account",
        account("110", "asset_current").set_cell("reconcile", Cell::Bool(true)),
    )
    .await;
    let contra = create(&mut tx, &env, "account.account", account("610", "expense")).await;
    let journal = create(
        &mut tx,
        &env,
        "account.journal",
        RawVals::new()
            .set_cell("name", Cell::Str("Issued".into()))
            .set_cell("code", Cell::Str("ISS".into()))
            .set_cell("type", Cell::Str("general".into())),
    )
    .await;
    let mut items = Vec::new();
    for (name, amount) in [
        ("debit", "90"),
        ("credit", "-100"),
        ("debit2", "10"),
        ("another", "50"),
        ("offset", "-50"),
    ] {
        let base = dec(amount);
        let leg = |account, amt| {
            Command::create(
                RawVals::new()
                    .set_cell("name", Cell::Str(name.into()))
                    .set_cell("account_id", Cell::Id(account))
                    .set_cell("balance", Cell::Decimal(amt))
                    .set_cell("amount_currency", Cell::Decimal(amt))
                    .set_cell("currency_id", Cell::Id(cur)),
            )
        };
        let entry = env
            .records("account.move")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("move_type", Cell::Str("entry".into()))
                        .set_cell("journal_id", Cell::Id(journal))
                        .set_cell("date", Cell::Date(d(2020, 2, 2)))
                        .set_commands("line_ids", vec![leg(control, base), leg(contra, -base)]),
                ],
            )
            .await
            .unwrap();
        entry
            .call::<_, ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        let id: i64 = tx
            .query(
                "SELECT id FROM account_move_line WHERE move_id=$1 AND account_id=$2",
                &[&entry.ids()[0], &control],
            )
            .await
            .unwrap()[0]
            .get(0);
        items.push(id);
        external(&mut tx, "account.move.line", name, id).await;
    }
    let proof = original("small", "debit", "credit", "60");
    assert_eq!(
        apply(&mut tx, &env.with_user(90211), vec![proof.clone()])
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Access
    );
    assert!(
        apply(
            &mut tx,
            &env,
            vec![proof.clone(), original("bad", "another", "credit", "50")]
        )
        .await
        .is_err()
    );
    assert!(
        apply(
            &mut tx,
            &env,
            vec![original("wrong_sign", "credit", "debit", "1")]
        )
        .await
        .is_err()
    );
    assert!(
        apply(
            &mut tx,
            &env,
            vec![original("rounding", "debit", "credit", "0.001")]
        )
        .await
        .is_err()
    );
    assert_eq!(
        tx.query("SELECT count(*) FROM account_partial_reconcile", &[])
            .await
            .unwrap()[0]
            .get::<_, i64>(0),
        0
    );
    tx.commit().await.unwrap();
    drop(tx);
    let mut stale = h.begin().await.unwrap();
    stale
        .query("SELECT count(*) FROM account_partial_reconcile", &[])
        .await
        .unwrap();
    let mut tx = h.begin().await.unwrap();
    let env = tx.env().with_company(company).unwrap();
    let matched = apply(&mut tx, &env, vec![proof.clone()]).await.unwrap();
    assert_eq!(
        matched,
        apply(&mut tx, &env, vec![proof.clone()]).await.unwrap()
    );
    assert!(
        apply(
            &mut tx,
            &env,
            vec![original("small", "debit", "credit", "59")]
        )
        .await
        .is_err()
    );
    assert!(
        apply(
            &mut tx,
            &env,
            vec![original("other_ref", "debit", "credit", "60")]
        )
        .await
        .is_err()
    );
    assert_eq!(
        tx.query(
            "SELECT amount_residual FROM account_open_item WHERE line_id=$1",
            &[&items[0]]
        )
        .await
        .unwrap()[0]
            .get::<_, Decimal>(0),
        dec("30")
    );
    assert_eq!(
        tx.query(
            "SELECT amount_residual FROM account_open_item WHERE line_id=$1",
            &[&items[1]]
        )
        .await
        .unwrap()[0]
            .get::<_, Decimal>(0),
        dec("-40")
    );
    let named = original("no_full", "another", "offset", "50");
    let full = apply(&mut tx, &env, vec![named.clone()]).await.unwrap();
    assert_eq!(
        tx.query("SELECT count(*) FROM account_full_reconcile", &[])
            .await
            .unwrap()[0]
            .get::<_, i64>(0),
        0
    );
    assert_eq!(
        tx.query("SELECT count(*) FROM account_move", &[])
            .await
            .unwrap()[0]
            .get::<_, i64>(0),
        5
    );
    tx.commit().await.unwrap();
    drop(tx);
    let ra = stale.env().with_company(company).unwrap();
    assert!(apply(&mut stale, &ra, vec![proof.clone()]).await.is_err());
    stale.rollback().await.unwrap();
    drop(stale);
    let mut tx = h.begin().await.unwrap();
    let env = tx.env().with_company(company).unwrap();
    assert_eq!(apply(&mut tx, &env, vec![proof]).await.unwrap(), matched);
    assert_eq!(
        apply(&mut tx, &env, vec![named.clone()]).await.unwrap(),
        full
    );
    env.records("account.partial.reconcile")
        .unwrap()
        .browse(full)
        .unwrap()
        .unlink(&mut tx)
        .await
        .unwrap();
    assert!(
        apply(&mut tx, &env, vec![named]).await.is_err(),
        "a subsequently removed original cannot be silently recreated"
    );
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_foreign_match_can_be_removed_only_with_both_company_currency_facts() {
    let (h, mut tx, env, company_currency, _) = history_fixture::ledger().await;
    let account = create(
        &mut tx,
        &env,
        "account.account",
        RawVals::new()
            .set_cell("name", Cell::Str("Control".into()))
            .set_cell("code", Cell::Str("211".into()))
            .set_cell("account_type", Cell::Str("asset_current".into()))
            .set_cell("reconcile", Cell::Bool(true)),
    )
    .await;
    let foreign = create(
        &mut tx,
        &env,
        "res.currency",
        RawVals::new()
            .set_cell("name", Cell::Str("EUR".into()))
            .set_cell("symbol", Cell::Str("€".into()))
            .set_cell("rounding", Cell::Decimal(dec("0.01"))),
    )
    .await;
    let journal = create(
        &mut tx,
        &env,
        "account.journal",
        RawVals::new()
            .set_cell("name", Cell::Str("FX".into()))
            .set_cell("code", Cell::Str("FX".into()))
            .set_cell("type", Cell::Str("general".into())),
    )
    .await;
    let contra = create(
        &mut tx,
        &env,
        "account.account",
        RawVals::new()
            .set_cell("name", Cell::Str("Expense".into()))
            .set_cell("code", Cell::Str("610".into()))
            .set_cell("account_type", Cell::Str("expense".into())),
    )
    .await;
    let leg = |account, balance, fx, currency| {
        Command::create(
            RawVals::new()
                .set_cell("name", Cell::Str("Settlement item".into()))
                .set_cell("account_id", Cell::Id(account))
                .set_cell("balance", Cell::Decimal(balance))
                .set_cell("amount_currency", Cell::Decimal(fx))
                .set_cell("currency_id", Cell::Id(currency)),
        )
    };
    let mut endpoints = Vec::new();
    for (currency, booked, amount) in [(foreign, "100", "80"), (company_currency, "-100", "-100")] {
        let balance = dec(booked);
        let entry = env
            .records("account.move")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("journal_id", Cell::Id(journal))
                        .set_cell("date", Cell::Date(d(2020, 2, 1)))
                        .set_commands(
                            "line_ids",
                            vec![
                                leg(account, balance, dec(amount), currency),
                                leg(contra, -balance, -balance, company_currency),
                            ],
                        ),
                ],
            )
            .await
            .unwrap();
        entry
            .call::<_, ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        let line = tx
            .query(
                "SELECT id FROM account_move_line WHERE move_id=$1 AND account_id=$2",
                &[&entry.ids()[0], &account],
            )
            .await
            .unwrap()[0]
            .get::<_, i64>(0);
        endpoints.push(line);
    }
    let lines = env
        .records("account.move.line")
        .unwrap()
        .browse(endpoints.clone())
        .unwrap();
    lines.call::<_, ()>(&mut tx, "reconcile", ()).await.unwrap();
    let partial: i64 = tx
        .query(
            "SELECT id FROM account_partial_reconcile WHERE debit_move_id=$1",
            &[&endpoints[0]],
        )
        .await
        .unwrap()[0]
        .get(0);
    let denied = tx
        .savepoint(async |tx| {
            tx.execute(
                "DELETE FROM account_partial_reconcile WHERE id=$1",
                &[&partial],
            )
            .await
        })
        .await
        .unwrap_err();
    assert!(denied.message().contains("dated company-currency facts"));
    env.records("account.partial.reconcile")
        .unwrap()
        .browse([partial])
        .unwrap()
        .unlink(&mut tx)
        .await
        .unwrap();
    let facts = tx
        .query(
            "SELECT line_id,currency_id,matched_delta,matched_on FROM account_reconcile_removal
         WHERE original_partial_id=$1 ORDER BY line_id",
            &[&partial],
        )
        .await
        .unwrap();
    assert_eq!(facts.len(), 2);
    for ((fact, id), expected) in facts.iter().zip(endpoints).zip(["-100", "100"]) {
        assert_eq!(fact.get::<_, i64>(0), id);
        assert_eq!(fact.get::<_, i64>(1), company_currency);
        assert_eq!(fact.get::<_, Decimal>(2), dec(expected));
        assert_eq!(fact.get::<_, Date>(3), d(2020, 2, 1));
    }
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn foreign_legs_keep_their_issued_amounts_and_nothing_is_closed() {
    let (h, mut tx, env, cur, _) = history_fixture::ledger().await;
    let account = |code: &str, group: &str| {
        RawVals::new()
            .set_cell("name", Cell::Str(code.into()))
            .set_cell("code", Cell::Str(code.into()))
            .set_cell("account_type", Cell::Str(group.into()))
    };
    let control = create(
        &mut tx,
        &env,
        "account.account",
        account("110", "asset_current").set_cell("reconcile", Cell::Bool(true)),
    )
    .await;
    let contra = create(&mut tx, &env, "account.account", account("610", "expense")).await;
    let journal = create(
        &mut tx,
        &env,
        "account.journal",
        RawVals::new()
            .set_cell("name", Cell::Str("Issued".into()))
            .set_cell("code", Cell::Str("ISS".into()))
            .set_cell("type", Cell::Str("general".into())),
    )
    .await;
    let foreign = create(
        &mut tx,
        &env,
        "res.currency",
        RawVals::new()
            .set_cell("name", Cell::Str("EUR".into()))
            .set_cell("symbol", Cell::Str("€".into()))
            .set_cell("rounding", Cell::Decimal(dec("0.01"))),
    )
    .await;
    let mut items = std::collections::BTreeMap::new();
    for (name, booked, own, currency) in [
        ("invoice", "100", "80", foreign),
        ("payment", "-100", "-100", cur),
        ("invoice2", "55", "40", foreign),
        ("payment_fx", "-50", "-40", foreign),
        ("rest", "-5", "-5", cur),
    ] {
        let base = dec(booked);
        let leg = |account, balance, amount, currency| {
            Command::create(
                RawVals::new()
                    .set_cell("name", Cell::Str(name.into()))
                    .set_cell("account_id", Cell::Id(account))
                    .set_cell("balance", Cell::Decimal(balance))
                    .set_cell("amount_currency", Cell::Decimal(amount))
                    .set_cell("currency_id", Cell::Id(currency)),
            )
        };
        let entry = env
            .records("account.move")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("move_type", Cell::Str("entry".into()))
                        .set_cell("journal_id", Cell::Id(journal))
                        .set_cell("date", Cell::Date(d(2020, 2, 2)))
                        .set_commands(
                            "line_ids",
                            vec![
                                leg(control, base, dec(own), currency),
                                leg(contra, -base, -base, cur),
                            ],
                        ),
                ],
            )
            .await
            .unwrap();
        entry
            .call::<_, ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        let id: i64 = tx
            .query(
                "SELECT id FROM account_move_line WHERE move_id=$1 AND account_id=$2",
                &[&entry.ids()[0], &control],
            )
            .await
            .unwrap()[0]
            .get(0);
        items.insert(name, id);
        external(&mut tx, "account.move.line", name, id).await;
    }
    let count = async |tx: &mut Transaction, table: &str| -> i64 {
        tx.query(&format!("SELECT count(*) FROM {table}"), &[])
            .await
            .unwrap()[0]
            .get(0)
    };
    // What is still open on an item: company currency, own currency.
    let open = async |tx: &mut Transaction, name: &str| -> (Decimal, Decimal) {
        let rows = tx
            .query(
                "SELECT amount_residual, amount_residual_currency FROM account_open_item
                 WHERE line_id=$1",
                &[&items[name]],
            )
            .await
            .unwrap();
        (rows[0].get(0), rows[0].get(1))
    };
    for (bad, reason) in [
        (
            issued("leg", "invoice", "payment", ["60", "48", "59"]),
            "domestic leg",
        ),
        (
            issued("over", "invoice", "payment", ["60", "81", "60"]),
            "overdraw",
        ),
        (
            issued("fraction", "invoice", "payment", ["60", "48.001", "60"]),
            "not representable",
        ),
    ] {
        let refused = apply(&mut tx, &env, vec![bad]).await.unwrap_err();
        assert!(refused.message().contains(reason), "{refused}");
    }
    assert_eq!(count(&mut tx, "account_partial_reconcile").await, 0);

    let first = issued("fx1", "invoice", "payment", ["60", "48", "60"]);
    let matched = apply(&mut tx, &env, vec![first.clone()]).await.unwrap();
    let saved = tx
        .query(
            "SELECT id, amount, debit_amount_currency, credit_amount_currency,
                    debit_currency_id, credit_currency_id, full_reconcile_id
             FROM account_partial_reconcile",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(vec![saved[0].get::<_, i64>(0)], matched);
    for (column, amount) in [(1, "60"), (2, "48"), (3, "60")] {
        assert_eq!(saved[0].get::<_, Decimal>(column), dec(amount));
    }
    assert_eq!(saved[0].get::<_, i64>(4), foreign);
    assert_eq!(saved[0].get::<_, i64>(5), cur);
    assert_eq!(saved[0].get::<_, Option<i64>>(6), None);
    assert_eq!(open(&mut tx, "invoice").await, (dec("40"), dec("32")));
    assert_eq!(open(&mut tx, "payment").await, (dec("-40"), dec("-40")));
    // Replay compares each of the three amounts with what was issued.
    assert_eq!(apply(&mut tx, &env, vec![first]).await.unwrap(), matched);
    assert!(
        apply(
            &mut tx,
            &env,
            vec![issued("fx1", "invoice", "payment", ["60", "47", "60"])]
        )
        .await
        .is_err()
    );
    // A second allocation on the same pair stays refused here.
    assert!(
        apply(
            &mut tx,
            &env,
            vec![issued("again", "invoice", "payment", ["40", "32", "40"])]
        )
        .await
        .is_err()
    );
    assert_eq!(count(&mut tx, "account_partial_reconcile").await, 1);
    assert_eq!(open(&mut tx, "invoice").await, (dec("40"), dec("32")));

    // Both legs foreign at another rate, then the company-currency remainder with no foreign part.
    let closing = vec![
        issued("fx2", "invoice2", "payment_fx", ["50", "40", "40"]),
        issued("fx3", "invoice2", "rest", ["5", "0", "5"]),
    ];
    let closed = apply(&mut tx, &env, closing.clone()).await.unwrap();
    assert_eq!(closed.len(), 2);
    assert_eq!(apply(&mut tx, &env, closing).await.unwrap(), closed);
    assert_eq!(count(&mut tx, "account_partial_reconcile").await, 3);
    // Settled in both currencies, yet open as issued: the rows stay, at zero.
    for name in ["invoice2", "payment_fx", "rest"] {
        assert_eq!(open(&mut tx, name).await, (dec("0"), dec("0")), "{name}");
    }
    assert_eq!(count(&mut tx, "account_full_reconcile").await, 0);
    assert_eq!(
        count(
            &mut tx,
            "account_move_line WHERE full_reconcile_id IS NOT NULL"
        )
        .await,
        0
    );
    assert_eq!(count(&mut tx, "account_move").await, 5, "no exchange entry");
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}
