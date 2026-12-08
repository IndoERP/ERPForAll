// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "isolated PostgreSQL fixtures"
)]
mod history_fixture;
use erp_sdk::{Command, ErrorKind, ValueMap, prelude::*};
use history_fixture::{create, d, dec, external};

fn evidence() -> ValueMap {
    [
        ("reference", Value::str("historic.full")),
        ("source_digest", Value::str("e".repeat(64))),
        ("settled_on", Value::str("2020-02-11")),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v))
    .collect()
}
fn allocation(
    name: &str,
    debit: &str,
    credit: &str,
    amount: &str,
    debit_fx: &str,
    credit_fx: &str,
) -> Value {
    Value::Map(Arc::new(
        [
            ("full_reference", Value::str("historic.full")),
            ("reference", Value::str(format!("historic.{name}"))),
            ("debit_ref", Value::str(format!("historic.{debit}"))),
            ("credit_ref", Value::str(format!("historic.{credit}"))),
            ("amount", Value::str(amount)),
            ("debit_amount_currency", Value::str(debit_fx)),
            ("credit_amount_currency", Value::str(credit_fx)),
            ("max_date", Value::str("2020-02-10")),
            ("source_digest", Value::str("a".repeat(64))),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v))
        .collect(),
    ))
}
async fn restore(
    tx: &mut Transaction,
    env: &Env,
    rows: Vec<Value>,
    members: &[&str],
) -> Result<i64> {
    let refs = members
        .iter()
        .map(|v| format!("historic.{v}"))
        .collect::<Vec<_>>();
    env.records("account.full.reconcile")?
        .call(tx, "action_restore_issued_full", (evidence(), refs, rows))
        .await
}

async fn compete(
    mut tx: Transaction,
    company: i64,
    rows: Vec<Value>,
    members: &[&str],
) -> Result<i64> {
    let env = tx.env().with_company(company)?;
    let result = restore(&mut tx, &env, rows, members).await;
    if result.is_ok() {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    result
}

#[tokio::test]
async fn complete_issued_group_preserves_allocations_and_disabled_setting() {
    let (h, mut tx, env, currency, company) = history_fixture::ledger().await;
    let account = |code: &str, kind: &str| {
        RawVals::new()
            .set_cell("name", Cell::Str(code.into()))
            .set_cell("code", Cell::Str(code.into()))
            .set_cell("account_type", Cell::Str(kind.into()))
    };
    let control = create(
        &mut tx,
        &env,
        "account.account",
        account("120", "asset_current").set_cell("reconcile", Cell::Bool(false)),
    )
    .await;
    let contra = create(&mut tx, &env, "account.account", account("640", "expense")).await;
    let journal = create(
        &mut tx,
        &env,
        "account.journal",
        RawVals::new()
            .set_cell("name", Cell::Str("Original".into()))
            .set_cell("code", Cell::Str("HIS".into()))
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
    let mut native = Vec::new();
    for (label, base, fx, cur) in [
        ("d", "100", "80", foreign),
        ("c1", "-60", "-60", currency),
        ("c2", "-40", "-40", currency),
        ("outside", "25", "25", currency),
        ("outside_credit", "-25", "-25", currency),
    ] {
        let line = |acc, bal, fc, cu| {
            Command::create(
                RawVals::new()
                    .set_cell("name", Cell::Str(label.into()))
                    .set_cell("account_id", Cell::Id(acc))
                    .set_cell("balance", Cell::Decimal(bal))
                    .set_cell("amount_currency", Cell::Decimal(fc))
                    .set_cell("currency_id", Cell::Id(cu)),
            )
        };
        let mv = env
            .records("account.move")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("journal_id", Cell::Id(journal))
                        .set_cell("date", Cell::Date(d(2020, 2, 10)))
                        .set_commands(
                            "line_ids",
                            vec![
                                line(control, dec(base), dec(fx), cur),
                                line(contra, -dec(base), -dec(base), currency),
                            ],
                        ),
                ],
            )
            .await
            .unwrap();
        mv.call::<_, ()>(&mut tx, "action_post", ()).await.unwrap();
        let sid = tx
            .query(
                "SELECT id FROM account_move_line WHERE move_id=$1 AND account_id=$2",
                &[&mv.ids()[0], &control],
            )
            .await
            .unwrap()[0]
            .get(0);
        if label == "c1" {
            let other = tx
                .query(
                    "SELECT id FROM account_move_line WHERE move_id=$1 AND account_id=$2",
                    &[&mv.ids()[0], &contra],
                )
                .await
                .unwrap()[0]
                .get(0);
            external(&mut tx, "account.move.line", "different_account", other).await;
        }
        external(&mut tx, "account.move.line", label, sid).await;
        native.push(sid);
    }
    let m = ["d", "c1", "c2"];
    let rows = vec![
        allocation("p1", "d", "c1", "60", "49", "60"),
        allocation("p2", "d", "c2", "40", "31", "40"),
    ];
    let normal = env
        .records("account.move.line")
        .unwrap()
        .browse(native[..3].iter().copied())
        .unwrap();
    let ordinary = normal
        .call::<_, ()>(&mut tx, "reconcile", ())
        .await
        .unwrap_err();
    assert!(
        ordinary.message().contains("does not allow reconciliation"),
        "{ordinary}"
    );
    assert_eq!(
        restore(&mut tx, &env.with_user(90211), rows.clone(), &m)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Access
    );
    let other_company = create(
        &mut tx,
        &env,
        "res.company",
        RawVals::new()
            .set_cell("name", Cell::Str("Second ledger".into()))
            .set_cell("currency_id", Cell::Id(currency)),
    )
    .await;
    assert!(
        restore(
            &mut tx,
            &env.with_company(other_company).unwrap(),
            rows.clone(),
            &m
        )
        .await
        .is_err()
    );
    let mut conflicting = rows.clone();
    let Value::Map(mismatched) = &mut conflicting[0] else {
        unreachable!()
    };
    Arc::make_mut(mismatched).insert(
        "full_reference".into(),
        Value::str("historic.other_settlement"),
    );
    for (bad, members) in [
        (conflicting, m.to_vec()),
        (
            vec![
                rows[0].clone(),
                rows[1].clone(),
                allocation("disjoint", "outside", "outside_credit", "25", "25", "25"),
            ],
            vec!["d", "c1", "c2", "outside", "outside_credit"],
        ),
        (
            vec![allocation(
                "account_mismatch",
                "different_account",
                "c1",
                "60",
                "60",
                "60",
            )],
            vec!["different_account", "c1"],
        ),
        (rows.clone(), vec!["d", "c1"]),
        (rows.clone(), vec!["d", "c1", "c2", "outside"]),
        (
            vec![
                rows[0].clone(),
                allocation("p2", "d", "c2", "40", "32", "40"),
            ],
            m.to_vec(),
        ),
        (
            vec![
                allocation("p1", "c1", "d", "60", "60", "49"),
                rows[1].clone(),
            ],
            m.to_vec(),
        ),
    ] {
        assert!(
            restore(&mut tx, &env, bad, &members).await.is_err(),
            "Unexpectedly accepted members {members:?}"
        );
    }
    assert_eq!(
        tx.query("SELECT count(*) FROM account_partial_reconcile", &[])
            .await
            .unwrap()[0]
            .get::<_, i64>(0),
        0
    );
    tx.commit().await.unwrap();
    drop(tx);
    // Both writers start from the same REPEATABLE READ snapshot. Either can win.
    let mut first = h.begin().await.unwrap();
    let mut second = h.begin().await.unwrap();
    for peer in [&mut first, &mut second] {
        peer.query("SELECT count(*) FROM account_full_reconcile", &[])
            .await
            .unwrap();
    }
    let (left, right) = tokio::join!(
        compete(first, company, rows.clone(), &m),
        compete(second, company, rows.clone(), &m)
    );
    assert_ne!(left.is_ok(), right.is_ok(), "{left:?} / {right:?}");
    let id = left.or(right).unwrap();
    let mut tx = h.begin().await.unwrap();
    let env = tx.env().with_company(company).unwrap();
    let mut reversed = rows.clone();
    reversed.reverse();
    assert_eq!(
        restore(&mut tx, &env, reversed, &["c2", "d", "c1"])
            .await
            .unwrap(),
        id
    );
    let sums = tx
        .query(
            "SELECT count(*), sum(amount), sum(debit_amount_currency), sum(credit_amount_currency),
                min(max_date), max(max_date)
         FROM account_partial_reconcile WHERE full_reconcile_id=$1",
            &[&id],
        )
        .await
        .unwrap();
    assert_eq!(sums[0].get::<_, i64>(0), 2);
    for (i, total) in [(1, "100"), (2, "80"), (3, "100")] {
        assert_eq!(sums[0].get::<_, Decimal>(i), dec(total));
    }
    assert_eq!(sums[0].get::<_, Date>(4), d(2020, 2, 10));
    assert_eq!(sums[0].get::<_, Date>(5), d(2020, 2, 10));
    assert_eq!(
        tx.query(
            "SELECT count(*) FROM account_move_line WHERE full_reconcile_id=$1",
            &[&id]
        )
        .await
        .unwrap()[0]
            .get::<_, i64>(0),
        3
    );
    assert_eq!(
        tx.query("SELECT count(*) FROM account_open_item", &[])
            .await
            .unwrap()[0]
            .get::<_, i64>(0),
        0
    );
    assert!(
        !tx.query(
            "SELECT reconcile FROM account_account WHERE id=$1",
            &[&control]
        )
        .await
        .unwrap()[0]
            .get::<_, bool>(0)
    );
    tx.commit().await.unwrap();
    drop(tx);
    let mut tx = h.begin().await.unwrap();
    let env = tx.env().with_company(company).unwrap();
    assert_eq!(restore(&mut tx, &env, rows.clone(), &m).await.unwrap(), id);
    assert_eq!(
        tx.query("SELECT count(*) FROM account_full_reconcile", &[])
            .await
            .unwrap()[0]
            .get::<_, i64>(0),
        1
    );
    let ordinary = env
        .records("account.move.line")
        .unwrap()
        .browse(native[3..].iter().copied())
        .unwrap()
        .call::<_, ()>(&mut tx, "reconcile", ())
        .await
        .unwrap_err();
    assert!(
        ordinary.message().contains("does not allow reconciliation"),
        "{ordinary}"
    );
    let original_date: Date = tx
        .query(
            "SELECT settled_on FROM account_reconcile_full_origin WHERE original_full_id=$1",
            &[&id],
        )
        .await
        .unwrap()[0]
        .get(0);
    assert_eq!(original_date, d(2020, 2, 11));
    let mut other = evidence();
    other.insert(
        "reference".into(),
        Value::str("historic.same_members_other_group"),
    );
    let aliases = m
        .iter()
        .map(|s| format!("historic.{s}"))
        .collect::<Vec<_>>();
    assert!(
        env.records("account.full.reconcile")
            .unwrap()
            .call::<_, i64>(
                &mut tx,
                "action_restore_issued_full",
                (other, aliases, rows.clone())
            )
            .await
            .is_err()
    );
    let wrong = vec![
        allocation("p1", "d", "c1", "60", "48", "60"),
        allocation("p2", "d", "c2", "40", "32", "40"),
    ];
    assert!(restore(&mut tx, &env, wrong, &m).await.is_err());
    let original = tx
        .query(
            "SELECT original_partial_id FROM account_reconcile_origin WHERE name=$1",
            &[&"historic.p1"],
        )
        .await
        .unwrap()[0]
        .get::<_, i64>(0);
    env.records("account.partial.reconcile")
        .unwrap()
        .browse([original])
        .unwrap()
        .unlink(&mut tx)
        .await
        .unwrap();
    assert!(
        restore(&mut tx, &env, rows, &m).await.is_err(),
        "A later unmatch must not recreate the issued group"
    );
    // A closed original cannot later be claimed as an explicitly open original (#217).
    let mut domestic_evidence = evidence();
    domestic_evidence.insert("reference".into(), Value::str("historic.domestic_full"));
    let mut domestic = allocation("domestic", "outside", "outside_credit", "25", "25", "25");
    let Value::Map(ref mut details) = domestic else {
        unreachable!()
    };
    Arc::make_mut(details).insert(
        "full_reference".into(),
        Value::str("historic.domestic_full"),
    );
    let members = vec![
        "historic.outside".to_owned(),
        "historic.outside_credit".to_owned(),
    ];
    env.records("account.full.reconcile")
        .unwrap()
        .call::<_, i64>(
            &mut tx,
            "action_restore_issued_full",
            (domestic_evidence, members, vec![domestic.clone()]),
        )
        .await
        .unwrap();
    let Value::Map(ref mut details) = domestic else {
        unreachable!()
    };
    Arc::make_mut(details).insert("full_reference".into(), Value::False);
    assert!(
        env.records("account.partial.reconcile")
            .unwrap()
            .call::<_, Vec<i64>>(
                &mut tx,
                "action_restore_open_allocations",
                (vec![domestic],)
            )
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn allocations_repeated_on_one_pair_each_keep_their_identity() {
    let (h, mut tx, env, currency, _) = history_fixture::ledger().await;
    let account = |code: &str, kind: &str| {
        RawVals::new()
            .set_cell("name", Cell::Str(code.into()))
            .set_cell("code", Cell::Str(code.into()))
            .set_cell("account_type", Cell::Str(kind.into()))
    };
    let control = create(
        &mut tx,
        &env,
        "account.account",
        account("120", "asset_current").set_cell("reconcile", Cell::Bool(true)),
    )
    .await;
    let contra = create(&mut tx, &env, "account.account", account("640", "expense")).await;
    let journal = create(
        &mut tx,
        &env,
        "account.journal",
        RawVals::new()
            .set_cell("name", Cell::Str("Original".into()))
            .set_cell("code", Cell::Str("HIS".into()))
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
    let mut native = Vec::new();
    for (label, base, fx, cur) in [("d", "100", "80", foreign), ("c", "-100", "-100", currency)] {
        let line = |acc, bal, fc, cu| {
            Command::create(
                RawVals::new()
                    .set_cell("name", Cell::Str(label.into()))
                    .set_cell("account_id", Cell::Id(acc))
                    .set_cell("balance", Cell::Decimal(bal))
                    .set_cell("amount_currency", Cell::Decimal(fc))
                    .set_cell("currency_id", Cell::Id(cu)),
            )
        };
        let mv = env
            .records("account.move")
            .unwrap()
            .create(
                &mut tx,
                vec![
                    RawVals::new()
                        .set_cell("journal_id", Cell::Id(journal))
                        .set_cell("date", Cell::Date(d(2020, 2, 10)))
                        .set_commands(
                            "line_ids",
                            vec![
                                line(control, dec(base), dec(fx), cur),
                                line(contra, -dec(base), -dec(base), currency),
                            ],
                        ),
                ],
            )
            .await
            .unwrap();
        mv.call::<_, ()>(&mut tx, "action_post", ()).await.unwrap();
        let sid: i64 = tx
            .query(
                "SELECT id FROM account_move_line WHERE move_id=$1 AND account_id=$2",
                &[&mv.ids()[0], &control],
            )
            .await
            .unwrap()[0]
            .get(0);
        external(&mut tx, "account.move.line", label, sid).await;
        native.push(sid);
    }
    // p1 and p2 are indistinguishable but for their identity; p3 differs in every amount.
    let issued = [
        ("p1", "30", "24", "30"),
        ("p2", "30", "24", "30"),
        ("p3", "40", "32", "40"),
    ];
    let rows: Vec<_> = issued
        .iter()
        .map(|(name, amount, debit_fx, credit_fx)| {
            allocation(name, "d", "c", amount, debit_fx, credit_fx)
        })
        .collect();
    let m = ["d", "c"];
    let id = restore(&mut tx, &env, rows.clone(), &m).await.unwrap();
    let bound = tx
        .query(
            "SELECT o.name, p.id, p.debit_move_id, p.credit_move_id, p.amount,
                p.debit_amount_currency, p.credit_amount_currency
         FROM account_partial_reconcile p
         JOIN account_reconcile_origin o ON o.original_partial_id = p.id
         WHERE p.full_reconcile_id = $1 ORDER BY o.name",
            &[&id],
        )
        .await
        .unwrap();
    assert_eq!(bound.len(), 3);
    let mut partials = Vec::new();
    for (row, (name, amount, debit_fx, credit_fx)) in bound.iter().zip(issued) {
        assert_eq!(row.get::<_, String>(0), format!("historic.{name}"));
        partials.push(row.get::<_, i64>(1));
        assert_eq!(row.get::<_, i64>(2), native[0]);
        assert_eq!(row.get::<_, i64>(3), native[1]);
        assert_eq!(row.get::<_, Decimal>(4), dec(amount));
        assert_eq!(row.get::<_, Decimal>(5), dec(debit_fx));
        assert_eq!(row.get::<_, Decimal>(6), dec(credit_fx));
    }
    partials.sort_unstable();
    partials.dedup();
    assert_eq!(partials.len(), 3, "each allocation has its own match");
    let count = async |tx: &mut Transaction, sql: &str| -> i64 {
        tx.query(sql, &[]).await.unwrap()[0].get(0)
    };
    assert_eq!(
        count(&mut tx, "SELECT count(*) FROM account_partial_reconcile").await,
        3
    );
    assert_eq!(
        tx.query(
            "SELECT count(*) FROM account_move_line WHERE full_reconcile_id=$1 AND id=ANY($2)",
            &[&id, &native],
        )
        .await
        .unwrap()[0]
            .get::<_, i64>(0),
        2
    );
    assert_eq!(
        count(&mut tx, "SELECT count(*) FROM account_open_item").await,
        0
    );
    let mut reversed = rows.clone();
    reversed.reverse();
    assert_eq!(restore(&mut tx, &env, reversed, &m).await.unwrap(), id);
    assert_eq!(
        count(&mut tx, "SELECT count(*) FROM account_partial_reconcile").await,
        3
    );
    assert_eq!(
        count(&mut tx, "SELECT count(*) FROM account_reconcile_origin").await,
        3
    );
    assert_eq!(
        count(&mut tx, "SELECT count(*) FROM account_full_reconcile").await,
        1
    );
    // The same allocations under other amounts are not the issued group.
    let mut moved = rows.clone();
    moved[1] = allocation("p2", "d", "c", "20", "16", "20");
    moved[2] = allocation("p3", "d", "c", "50", "40", "50");
    assert!(restore(&mut tx, &env, moved, &m).await.is_err());
    // Unmatching one of the three reopens the items by that allocation alone.
    let third: i64 = tx
        .query(
            "SELECT original_partial_id FROM account_reconcile_origin WHERE name=$1",
            &[&"historic.p3"],
        )
        .await
        .unwrap()[0]
        .get(0);
    env.records("account.partial.reconcile")
        .unwrap()
        .browse([third])
        .unwrap()
        .unlink(&mut tx)
        .await
        .unwrap();
    let open = tx
        .query(
            "SELECT amount_residual, amount_residual_currency FROM account_open_item
             WHERE line_id=ANY($1) ORDER BY line_id",
            &[&native],
        )
        .await
        .unwrap();
    assert_eq!(open.len(), 2);
    for (row, (base, own)) in open.iter().zip([("40", "32"), ("-40", "-40")]) {
        assert_eq!(row.get::<_, Decimal>(0), dec(base));
        assert_eq!(row.get::<_, Decimal>(1), dec(own));
    }
    assert_eq!(
        count(&mut tx, "SELECT count(*) FROM account_partial_reconcile").await,
        2
    );
    assert!(
        restore(&mut tx, &env, rows, &m).await.is_err(),
        "A later unmatch must not recreate the issued group"
    );
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}
