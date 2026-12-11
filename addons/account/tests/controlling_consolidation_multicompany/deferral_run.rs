// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

async fn start(tx: &mut Transaction, b: &Books, name: &str, kind: &str, first: Date) -> Records {
    let vals = terms(b, 3, "90")
        .set_cell("name", Cell::Str(name.into()))
        .set_cell("entry_kind", Cell::Str(kind.into()))
        .set_cell("start_date", Cell::Date(first));
    let entry = schedule(tx, b, vals).await;
    entry.call::<_, ()>(tx, "action_start", ()).await.unwrap();
    entry
}

async fn new_run(tx: &mut Transaction, company: i64, cutoff: Date) -> Records {
    co_env(tx, company)
        .records("account.deferral.run")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell("cutoff_date", Cell::Date(cutoff)),
            ],
        )
        .await
        .unwrap()
}

async fn count_due(tx: &mut Transaction, run: &Records) -> Value {
    run.read(tx, &["due_count"]).await.unwrap()[0]["due_count"].clone()
}

async fn outcome(tx: &mut Transaction, run: &Records) -> (i32, i32, String) {
    let row=&tx.query("SELECT posted_count, failed_count, failure_details FROM account_deferral_run WHERE id=$1", &[&run.ids()[0]]).await.unwrap()[0];
    (row.get(0), row.get(1), row.get(2))
}

#[tokio::test]
async fn a_close_counts_visible_due_deferrals_and_reports_locked_periods_without_stopping() {
    let policy = erp_testkit::DomainPolicy::builder(erp_testkit::Otherwise::Allow)
        .rule(
            "account.recurring.entry",
            erp_sdk::Operation::Read,
            Domain::field("name").unwrap().ne("Prepaid lease"),
        )
        .deny("account.deferral.run", erp_sdk::Operation::Write)
        .build()
        .unwrap();
    let h = accounting_harness().policy(policy).build().await.unwrap();
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Northern books").await;
    let locked = start(
        &mut tx,
        &b,
        "Prepaid lease",
        "deferred_expense",
        d(2024, 1, 31),
    )
    .await;
    let open = start(
        &mut tx,
        &b,
        "Annual subscriptions",
        "deferred_revenue",
        d(2024, 2, 1),
    )
    .await;
    let recurring = start(&mut tx, &b, "Monthly transfer", "recurring", d(2024, 1, 1)).await;
    let usd = ensure_currency(&mut tx, "USD", "$").await;
    let company = make_company(&mut tx, "Southern books", usd).await;
    let other = Books {
        company,
        journal: make_journal(&mut tx, company, "Deferrals", "DEF").await,
        prepaid: make_account(&mut tx, company, "Prepaid", "1412", "asset_current").await,
        expense: make_account(&mut tx, company, "Expense", "5910", "expense").await,
    };
    let foreign = start(
        &mut tx,
        &other,
        "Other lease",
        "deferred_expense",
        d(2024, 1, 1),
    )
    .await;
    change_lock_dates(
        &mut tx,
        b.company,
        &LockPatch::new().set(LockField::Hard, Some(d(2024, 1, 31))),
    )
    .await
    .unwrap();
    let run = new_run(&mut tx, b.company, d(2024, 2, 29)).await;
    assert_eq!(
        count_due(&mut tx, &run.with_user(447755)).await,
        Value::Int(1)
    );
    assert_eq!(count_due(&mut tx, &run).await, Value::Int(3));
    run.write(
        &mut tx,
        RawVals::new().set_cell("cutoff_date", Cell::Date(d(2024, 3, 1))),
    )
    .await
    .unwrap();
    assert_eq!(count_due(&mut tx, &run).await, Value::Int(4));
    assert!(
        tx.savepoint(async |tx| run
            .with_user(447755)
            .call::<_, ()>(tx, "action_post_due", ())
            .await)
            .await
            .is_err()
    );
    assert!(
        tx.savepoint(async |tx| run
            .write(tx, RawVals::new().set_cell("posted_count", Cell::Int(9)))
            .await)
            .await
            .is_err()
    );
    run.call::<_, ()>(&mut tx, "action_post_due", ())
        .await
        .unwrap();
    let (posted, failed, details) = outcome(&mut tx, &run).await;
    assert_eq!((posted, failed), (2, 2), "{details}");
    assert!(
        details.contains("Prepaid lease — period 1 (2024-01-31)"),
        "{details}"
    );
    assert!(details.to_lowercase().contains("lock"), "{details}");
    assert!(
        details.contains("Prepaid lease — period 2 (2024-02-29)"),
        "{details}"
    );
    let paid = periods(&mut tx, &open).await;
    assert!(paid[0].4.is_some() && paid[1].4.is_some() && paid[2].4.is_none());
    for unchanged in [&locked, &recurring, &foreign] {
        assert!(
            periods(&mut tx, unchanged)
                .await
                .iter()
                .all(|p| p.4.is_none())
        );
    }
    assert!(
        tx.savepoint(async |tx| run.call::<_, ()>(tx, "action_post_due", ()).await)
            .await
            .is_err()
    );
    assert!(tx.savepoint(async |tx| run.unlink(tx).await).await.is_err());
    let again = new_run(&mut tx, b.company, d(2024, 3, 1)).await;
    assert_eq!(count_due(&mut tx, &again).await, Value::Int(2));
    again
        .call::<_, ()>(&mut tx, "action_post_due", ())
        .await
        .unwrap();
    assert_eq!(outcome(&mut tx, &again).await.0, 0);
    assert_eq!(periods(&mut tx, &open).await, paid);
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_soft_lock_cannot_move_a_batch_journal_past_cutoff_and_the_period_can_be_retried() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Quarter end").await;
    let schedule = schedule(
        &mut tx,
        &b,
        terms(&b, 1, "90").set_cell("name", Cell::Str("Insurance".into())),
    )
    .await;
    schedule
        .call::<_, ()>(&mut tx, "action_start", ())
        .await
        .unwrap();
    change_lock_dates(
        &mut tx,
        b.company,
        &LockPatch::new().set(LockField::FiscalYear, Some(d(2024, 2, 15))),
    )
    .await
    .unwrap();
    let run = new_run(&mut tx, b.company, d(2024, 1, 31)).await;
    run.call::<_, ()>(&mut tx, "action_post_due", ())
        .await
        .unwrap();
    let (posted, failed, reason) = outcome(&mut tx, &run).await;
    assert_eq!((posted, failed), (0, 1));
    assert!(reason.contains("after the run cutoff"), "{reason}");
    assert_eq!(progress(&mut tx, &schedule).await.1, 0);
    let count = "SELECT count(*) FROM account_move WHERE company_id=$1 AND ref LIKE 'Insurance (%'";
    assert_eq!(
        tx.query(count, &[&b.company]).await.unwrap()[0].get::<_, i64>(0),
        0
    );
    let later = new_run(&mut tx, b.company, d(2024, 2, 29)).await;
    later
        .call::<_, ()>(&mut tx, "action_post_due", ())
        .await
        .unwrap();
    assert_eq!(outcome(&mut tx, &later).await, (1, 0, String::new()));
    let empty = new_run(&mut tx, b.company, d(2024, 2, 29)).await;
    assert_eq!(count_due(&mut tx, &empty).await, Value::Int(0));
    assert!(
        empty
            .call::<_, ()>(&mut tx, "action_post_due", ())
            .await
            .is_err()
    );
    assert_eq!(
        tx.query(count, &[&b.company]).await.unwrap()[0].get::<_, i64>(0),
        1
    );
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_reactivated_account_allows_a_new_run_to_post_only_the_previously_refused_period() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Supplier contracts").await;
    let blocked = start(
        &mut tx,
        &b,
        "Prepaid contract",
        "deferred_expense",
        d(2024, 5, 2),
    )
    .await;
    let expense = make_account(&mut tx, b.company, "Other expense", "5911", "expense").await;
    let valid_books = Books { expense, ..b };
    let open = start(
        &mut tx,
        &valid_books,
        "Open contract",
        "deferred_expense",
        d(2024, 5, 2),
    )
    .await;
    let archive = co_env(&tx, b.company)
        .records("account.account")
        .unwrap()
        .browse([b.expense])
        .unwrap();
    archive
        .write(
            &mut tx,
            RawVals::new().set_cell("active", Cell::Bool(false)),
        )
        .await
        .unwrap();
    let cutoff = d(2024, 5, 31);
    let run = new_run(&mut tx, b.company, cutoff).await;
    run.call::<_, ()>(&mut tx, "action_post_due", ())
        .await
        .unwrap();
    let (ok, refused, report) = outcome(&mut tx, &run).await;
    assert_eq!((ok, refused), (1, 1));
    assert!(
        report.contains("Prepaid contract") && report.contains("archived"),
        "{report}"
    );
    let already_posted = periods(&mut tx, &open).await;
    assert!(already_posted[0].4.is_some());
    assert!(periods(&mut tx, &blocked).await[0].4.is_none());
    archive
        .write(&mut tx, RawVals::new().set_cell("active", Cell::Bool(true)))
        .await
        .unwrap();
    let retry = new_run(&mut tx, b.company, cutoff).await;
    assert_eq!(count_due(&mut tx, &retry).await, Value::Int(1));
    retry
        .call::<_, ()>(&mut tx, "action_post_due", ())
        .await
        .unwrap();
    assert_eq!(outcome(&mut tx, &retry).await, (1, 0, String::new()));
    assert_eq!(periods(&mut tx, &open).await, already_posted);
    assert!(periods(&mut tx, &blocked).await[0].4.is_some());
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}
