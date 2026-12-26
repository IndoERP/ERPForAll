// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::panic, reason = "integration fixture")]
use erp_sdk::prelude::*;
#[path = "../../erp-cli/tests/support/accounting.rs"]
mod accounting;
#[allow(dead_code, reason = "Only the common ledger fixture is used here.")]
mod history_fixture;
#[allow(dead_code, reason = "Only the large-stack runner is used here.")]
mod installed;
use history_fixture::{create, d, dec};

#[test]
fn an_inbound_deposit_settles_its_original_batch_and_can_be_rematched_after_undo() {
    installed::big_stack(|| match_combined_deposit(false));
}

#[test]
fn a_foreign_deposit_at_another_rate_books_the_exchange_difference_of_each_payment() {
    installed::big_stack(|| match_combined_deposit(true));
}

#[test]
fn a_lock_date_of_the_parent_company_keeps_a_branch_statement_posted() {
    installed::big_stack(reopen_a_branch_statement);
}

#[test]
fn a_bank_line_settles_a_dollar_invoice_and_books_the_exchange_difference() {
    accounting::big_stack(match_dollar_invoices);
}

async fn match_dollar_invoices() {
    use accounting::*;
    let (db, orm) = install().await;
    let (mut tx, r) = rupiah_books(
        &orm,
        &[
            (d(2024, 1, 1), "16000"),
            (d(2024, 1, 31), "15800"),
            (d(2024, 2, 29), "16200"),
            (d(2024, 4, 10), "15625"),
        ],
    )
    .await;
    let b = &r.books;
    let mut banks = Vec::new();
    for (code, currency) in [("USDB", Some(r.usd)), ("IDRB", None)] {
        let cash = account(&mut tx, b.company, &format!("10{code}"), "asset_cash").await;
        let mut vals = RawVals::new()
            .set_cell("name", text(code))
            .set_cell("code", text(code))
            .set_cell("type", text("bank"))
            .set_cell("company_id", Cell::Id(b.company))
            .set_cell("default_account_id", Cell::Id(cash));
        if let Some(currency) = currency {
            vals.insert("currency_id".into(), Cell::Id(currency));
        }
        let env = tx.env().with_company(b.company).unwrap();
        banks.push(create(&mut tx, &env, "account.journal", vals).await);
    }
    let statement_line = async |tx: &mut Transaction, bank: i64, day, amount: &str, invoice| {
        let env = tx.env().with_company(b.company).unwrap();
        let id = create(
            tx,
            &env,
            "account.bank.statement.line",
            RawVals::new()
                .set_cell("journal_id", Cell::Id(bank))
                .set_cell("date", Cell::Date(day))
                .set_cell("payment_ref", text("Transfer"))
                .set_cell("amount", Cell::Decimal(num(amount)))
                .set_cell("matched_move_id", Cell::Id(invoice)),
        )
        .await;
        env.records("account.bank.statement.line")
            .unwrap()
            .browse([id])
            .unwrap()
    };
    let (mut loss, mut gain) = (Decimal::ZERO, Decimal::ZERO);
    for (bank, invoiced, day, amount, change) in [
        (0, d(2024, 1, 10), d(2024, 2, 10), "1000", "200000"),
        (0, d(2024, 1, 10), d(2024, 3, 10), "1000", "-200000"),
        // on the day of a new rate the invoice and the bank line both use the one before
        (0, d(2024, 4, 10), d(2024, 4, 10), "1000", "0"),
        (1, d(2024, 1, 10), d(2024, 2, 10), "15800000", "200000"),
    ] {
        let invoice =
            posted_foreign_invoice(&mut tx, b, "out_invoice", r.usd, "1000", invoiced).await;
        let line = statement_line(&mut tx, banks[bank], day, amount, invoice.ids()[0]).await;
        line.call::<_, ()>(&mut tx, "action_reconcile_line", ())
            .await
            .unwrap();
        assert_eq!(string(&invoice, &mut tx, "payment_state").await, "paid");
        assert_eq!(
            decimal(&invoice, &mut tx, "amount_residual").await,
            Decimal::ZERO
        );
        assert_eq!(
            line.cell(&mut tx, "is_reconciled").await.unwrap(),
            Cell::Bool(true)
        );
        let change = num(change);
        if change > Decimal::ZERO {
            loss += change;
        } else {
            gain += change;
        }
        assert_eq!(account_balance(&mut tx, r.loss).await, loss, "{day}");
        assert_eq!(account_balance(&mut tx, r.gain).await, gain, "{day}");
        assert_eq!(
            unsettled_items(&mut tx, b.receivable).await,
            0,
            "neither the invoice nor the bank entry keeps an open item"
        );
        assert_eq!(
            exchange_entries(&mut tx, &invoice).await.len(),
            usize::from(!change.is_zero())
        );
    }

    let env = tx.env().with_company(b.company).unwrap();
    env.records("res.company")
        .unwrap()
        .browse([b.company])
        .unwrap()
        .write(
            &mut tx,
            RawVals::new().set_cell("income_currency_exchange_account_id", Cell::Null),
        )
        .await
        .unwrap();
    let january = d(2024, 1, 10);
    let invoice = posted_foreign_invoice(&mut tx, b, "out_invoice", r.usd, "1000", january).await;
    let line = statement_line(&mut tx, banks[0], d(2024, 3, 10), "1000", invoice.ids()[0]).await;
    let error = try_call(&line, &mut tx, "action_reconcile_line")
        .await
        .unwrap_err();
    assert!(
        error.message().contains("Exchange gain account"),
        "{}",
        error.message()
    );
    assert_eq!(line.cell(&mut tx, "move_id").await.unwrap(), Cell::Null);
    assert_eq!(string(&invoice, &mut tx, "payment_state").await, "not_paid");
    tx.rollback().await.unwrap();
    drop(orm);
    db.cleanup().await.unwrap();
}

async fn reopen_a_branch_statement() {
    let (_h, mut tx, env, currency, company) = history_fixture::ledger().await;
    let date = d(2026, 6, 30);
    let bank = create(
        &mut tx,
        &env,
        "account.account",
        RawVals::new()
            .set_cell("name", Cell::Str("Bank".into()))
            .set_cell("code", Cell::Str("101".into()))
            .set_cell("account_type", Cell::Str("asset_cash".into())),
    )
    .await;
    let branch = create(
        &mut tx,
        &env,
        "res.company",
        RawVals::new()
            .set_cell("name", Cell::Str("Branch".into()))
            .set_cell("parent_id", Cell::Id(company))
            .set_cell("currency_id", Cell::Id(currency)),
    )
    .await;
    let env = env.with_company(branch).unwrap();
    let journal = create(
        &mut tx,
        &env,
        "account.journal",
        RawVals::new()
            .set_cell("name", Cell::Str("Branch bank".into()))
            .set_cell("code", Cell::Str("BNK".into()))
            .set_cell("type", Cell::Str("bank".into()))
            .set_cell("default_account_id", Cell::Id(bank)),
    )
    .await;
    let statement = env
        .records("account.bank.statement")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("June".into()))
                    .set_cell("journal_id", Cell::Id(journal))
                    .set_cell("date", Cell::Date(date)),
            ],
        )
        .await
        .unwrap();
    for lock in ["fiscalyear_lock_date", "hard_lock_date"] {
        statement
            .call::<_, ()>(&mut tx, "action_post_statement", ())
            .await
            .unwrap();
        tx.execute(
            &format!("UPDATE res_company SET {lock}=$2 WHERE id=$1"),
            &[&company, &date],
        )
        .await
        .unwrap();
        let error = tx
            .savepoint(async |tx| statement.call::<_, ()>(tx, "action_reopen", ()).await)
            .await
            .unwrap_err();
        assert_eq!(
            error.message(),
            "Cannot reopen bank statement dated 2026-06-30: period is locked.",
            "{lock}"
        );
        tx.execute(
            &format!("UPDATE res_company SET {lock}=NULL WHERE id=$1"),
            &[&company],
        )
        .await
        .unwrap();
        statement
            .call::<_, ()>(&mut tx, "action_reopen", ())
            .await
            .unwrap();
    }
    tx.rollback().await.unwrap();
}

async fn match_combined_deposit(foreign: bool) {
    let (_h, mut tx, env, base_currency, company) = history_fixture::ledger().await;
    let date = d(2026, 6, 15);
    let currency = if foreign {
        create(
            &mut tx,
            &env,
            "res.currency.rate.type",
            RawVals::new()
                .set_cell("name", Cell::Str("Spot".into()))
                .set_cell("code", Cell::Str("spot".into()))
                .set_cell("date_rule", Cell::Str("strictly_before".into()))
                .set_cell("later_fallback", Cell::Bool(true)),
        )
        .await;
        let currency = create(
            &mut tx,
            &env,
            "res.currency",
            RawVals::new()
                .set_cell("name", Cell::Str("EUR".into()))
                .set_cell("symbol", Cell::Str("EUR".into()))
                .set_cell("rounding", Cell::Decimal(dec("0.01"))),
        )
        .await;
        for (on, value) in [(d(2026, 6, 1), "0.5"), (d(2026, 6, 16), "0.3")] {
            create(
                &mut tx,
                &env,
                "res.currency.rate",
                RawVals::new()
                    .set_cell("name", Cell::Date(on))
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell("currency_id", Cell::Id(currency))
                    .set_cell("rate", Cell::Decimal(dec(value))),
            )
            .await;
        }
        currency
    } else {
        base_currency
    };
    let mut accounts = Vec::new();
    for (code, kind, reconcile) in [
        ("101", "asset_cash", false),
        ("105", "asset_current", true),
        ("110", "asset_receivable", true),
        ("106", "asset_current", true),
    ] {
        accounts.push(
            create(
                &mut tx,
                &env,
                "account.account",
                RawVals::new()
                    .set_cell("name", Cell::Str(code.into()))
                    .set_cell("code", Cell::Str(code.into()))
                    .set_cell("account_type", Cell::Str(kind.into()))
                    .set_cell("reconcile", Cell::Bool(reconcile)),
            )
            .await,
        );
    }
    let journal = create(
        &mut tx,
        &env,
        "account.journal",
        RawVals::new()
            .set_cell("name", Cell::Str("Deposits".into()))
            .set_cell("code", Cell::Str("DEP".into()))
            .set_cell("currency_id", Cell::Id(currency))
            .set_cell("type", Cell::Str("bank".into()))
            .set_cell("default_account_id", Cell::Id(accounts[0])),
    )
    .await;
    let mut methods = Vec::new();
    for (name, clearing) in [("Transfer", accounts[1]), ("Check", accounts[3])] {
        let method = create(
            &mut tx,
            &env,
            "account.payment.method",
            RawVals::new()
                .set_cell("name", Cell::Str(name.into()))
                .set_cell("code", Cell::Str(name.to_lowercase().into()))
                .set_cell("payment_type", Cell::Str("inbound".into())),
        )
        .await;
        methods.push(
            create(
                &mut tx,
                &env,
                "account.payment.method.line",
                RawVals::new()
                    .set_cell("journal_id", Cell::Id(journal))
                    .set_cell("payment_method_id", Cell::Id(method))
                    .set_cell("payment_account_id", Cell::Id(clearing)),
            )
            .await,
        );
    }
    let batch = env
        .records("account.batch.payment")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("date", Cell::Date(date))
                    .set_cell("journal_id", Cell::Id(journal))
                    .set_cell("batch_type", Cell::Str("inbound".into())),
            ],
        )
        .await
        .unwrap();
    let payments = if foreign {
        [("First", "50", methods[0]), ("Second", "50", methods[1])]
    } else {
        [("First", "70", methods[0]), ("Second", "30", methods[0])]
    };
    for (name, amount, method) in payments {
        let partner = create(
            &mut tx,
            &env,
            "res.partner",
            RawVals::new().set_cell("name", Cell::Str(name.into())),
        )
        .await;
        create(
            &mut tx,
            &env,
            "account.payment",
            RawVals::new()
                .set_cell("company_id", Cell::Id(company))
                .set_cell("partner_id", Cell::Id(partner))
                .set_cell("amount", Cell::Decimal(dec(amount)))
                .set_cell("journal_id", Cell::Id(journal))
                .set_cell("currency_id", Cell::Id(currency))
                .set_cell("date", Cell::Date(date))
                .set_cell("payment_type", Cell::Str("inbound".into()))
                .set_cell("partner_type", Cell::Str("customer".into()))
                .set_cell("payment_method_line_id", Cell::Id(method))
                .set_cell("destination_account_id", Cell::Id(accounts[2]))
                .set_cell("batch_payment_id", Cell::Id(batch.int().unwrap())),
        )
        .await;
    }
    batch
        .call::<_, ()>(&mut tx, "validate_batch", ())
        .await
        .unwrap();
    assert_eq!(
        batch.cell(&mut tx, "state").await.unwrap(),
        Cell::Str("sent".into())
    );
    let statement = env
        .records("account.bank.statement")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", Cell::Str("June deposit".into()))
                    .set_cell("date", Cell::Date(date))
                    .set_cell("journal_id", Cell::Id(journal))
                    .set_cell("balance_start", Cell::Decimal(Decimal::ZERO))
                    .set_cell("balance_end_real", Cell::Decimal(dec("100"))),
            ],
        )
        .await
        .unwrap();
    let deposit = env
        .records("account.bank.statement.line")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("statement_id", Cell::Id(statement.int().unwrap()))
                    .set_cell("journal_id", Cell::Id(journal))
                    .set_cell("date", Cell::Date(date))
                    .set_cell("payment_ref", Cell::Str("Combined deposit".into()))
                    .set_cell("amount", Cell::Decimal(dec("100"))),
            ],
        )
        .await
        .unwrap();
    deposit
        .write(
            &mut tx,
            RawVals::new().set_cell("matched_batch_id", Cell::Id(batch.int().unwrap())),
        )
        .await
        .unwrap();
    let since_sent = tx
        .query("SELECT count(*) FROM account_move", &[])
        .await
        .unwrap()[0]
        .get::<_, i64>(0);
    let actions = "action_reconcile_line";
    let ordinary = deposit.with_user(90211);
    assert!(ordinary.call::<_, ()>(&mut tx, actions, ()).await.is_err());
    for invalid in [dec("99.99"), dec("-100")] {
        deposit
            .write(
                &mut tx,
                RawVals::new().set_cell("amount", Cell::Decimal(invalid)),
            )
            .await
            .unwrap();
        assert!(deposit.call::<_, ()>(&mut tx, actions, ()).await.is_err());
    }
    deposit
        .write(
            &mut tx,
            RawVals::new().set_cell("amount", Cell::Decimal(dec("100"))),
        )
        .await
        .unwrap();
    let mut gain = 0;
    if foreign {
        // the payments are worth 100 each, and the bank books their 100 at 333.33 two days later
        deposit
            .write(
                &mut tx,
                RawVals::new().set_cell("date", Cell::Date(d(2026, 6, 17))),
            )
            .await
            .unwrap();
        let unset = deposit
            .call::<_, ()>(&mut tx, actions, ())
            .await
            .unwrap_err();
        assert!(
            unset.message().contains("Exchange difference journal"),
            "{unset}"
        );
        let exchange = create(
            &mut tx,
            &env,
            "account.journal",
            RawVals::new()
                .set_cell("name", Cell::Str("Exchange difference".into()))
                .set_cell("code", Cell::Str("EXCH".into()))
                .set_cell("type", Cell::Str("general".into())),
        )
        .await;
        gain = create(
            &mut tx,
            &env,
            "account.account",
            RawVals::new()
                .set_cell("name", Cell::Str("Exchange gain".into()))
                .set_cell("code", Cell::Str("491".into()))
                .set_cell("account_type", Cell::Str("income_other".into())),
        )
        .await;
        env.records("res.company")
            .unwrap()
            .browse([company])
            .unwrap()
            .write(
                &mut tx,
                RawVals::new()
                    .set_cell("currency_exchange_journal_id", Cell::Id(exchange))
                    .set_cell("income_currency_exchange_account_id", Cell::Id(gain)),
            )
            .await
            .unwrap();
    }
    let booked = async |tx: &mut Transaction| -> Decimal {
        tx.query(
            "SELECT -COALESCE(sum(balance),0) FROM account_move_line WHERE account_id=$1 AND parent_state='posted'",
            &[&gain],
        )
        .await
        .unwrap()[0]
            .get(0)
    };
    let difference = |amount: &str| if foreign { dec(amount) } else { Decimal::ZERO };
    let matched = async |tx: &mut Transaction| -> i64 {
        tx.query(
            "SELECT count(*) FROM account_partial_reconcile p JOIN account_bank_batch_item b
             ON b.payment_item_id=p.debit_move_id AND b.deposit_item_id=p.credit_move_id",
            &[],
        )
        .await
        .unwrap()[0]
            .get(0)
    };
    let other = create(
        &mut tx,
        &env,
        "account.journal",
        RawVals::new()
            .set_cell("name", Cell::Str("Other bank".into()))
            .set_cell("code", Cell::Str("OTH".into()))
            .set_cell("type", Cell::Str("bank".into()))
            .set_cell("default_account_id", Cell::Id(accounts[0])),
    )
    .await;
    deposit
        .write(
            &mut tx,
            RawVals::new().set_cell("journal_id", Cell::Id(other)),
        )
        .await
        .unwrap();
    assert!(deposit.call::<_, ()>(&mut tx, actions, ()).await.is_err());
    deposit
        .write(
            &mut tx,
            RawVals::new().set_cell("journal_id", Cell::Id(journal)),
        )
        .await
        .unwrap();
    assert_eq!(
        since_sent,
        tx.query("SELECT count(*) FROM account_move", &[])
            .await
            .unwrap()[0]
            .get::<_, i64>(0)
    );
    let payments = env.records("account.payment").unwrap();
    let batch_id = batch.int().unwrap();
    let rejected = tx
        .savepoint(async move |tx| {
            payments
                .create(
                    tx,
                    vec![RawVals::new().set_cell("batch_payment_id", Cell::Id(batch_id))],
                )
                .await
        })
        .await
        .unwrap_err();
    assert!(rejected.message().contains("draft batch"), "{rejected}");
    statement
        .call::<_, ()>(&mut tx, "action_reconcile_all", ())
        .await
        .unwrap();
    assert_eq!(
        deposit.cell(&mut tx, "is_reconciled").await.unwrap(),
        Cell::Bool(true)
    );
    assert_eq!(
        batch.cell(&mut tx, "state").await.unwrap(),
        Cell::Str("reconciled".into())
    );
    assert!(deposit.call::<_, ()>(&mut tx, actions, ()).await.is_err());
    assert_eq!(
        deposit
            .cell(&mut tx, "counterpart_account_id")
            .await
            .unwrap(),
        if foreign {
            Cell::Null
        } else {
            Cell::Id(accounts[1])
        }
    );
    let paid = batch.related(&mut tx, "payment_ids").await.unwrap();
    assert_eq!(
        paid.cells(&mut tx, "is_matched").await.unwrap(),
        vec![Cell::Bool(true); 2]
    );
    let mid = deposit
        .related(&mut tx, "move_id")
        .await
        .unwrap()
        .int()
        .unwrap();
    assert_eq!(matched(&mut tx).await, 2);
    assert_eq!(booked(&mut tx).await, difference("133.33"));
    assert_eq!(
        tx.query(
            "SELECT count(*) FROM account_move_line WHERE account_id=ANY($1) AND parent_state='posted' AND full_reconcile_id IS NULL",
            &[&vec![accounts[1], accounts[3]]],
        )
        .await
        .unwrap()[0]
            .get::<_, i64>(0),
        0,
        "nothing stays open between the payments and the bank"
    );
    let move_count = tx
        .query("SELECT count(*) FROM account_move", &[])
        .await
        .unwrap()[0]
        .get::<_, i64>(0);
    let offsets = tx
        .query(
            "SELECT id FROM account_move_line WHERE move_id=$1 AND account_id=$2 ORDER BY id",
            &[&mid, &accounts[1]],
        )
        .await
        .unwrap();
    let first: i64 = offsets[0].get(0);
    let offset = env
        .records("account.move.line")
        .unwrap()
        .browse([first])
        .unwrap();
    assert_eq!(
        statement.cell(&mut tx, "state").await.unwrap(),
        Cell::Str("posted".into())
    );
    let blocked = offset
        .call::<_, ()>(&mut tx, "remove_move_reconcile", ())
        .await
        .unwrap_err();
    assert!(
        blocked.message().contains("Reopen the bank statement"),
        "{blocked}"
    );
    assert_eq!(
        batch.cell(&mut tx, "state").await.unwrap(),
        Cell::Str("reconciled".into())
    );
    statement
        .call::<_, ()>(&mut tx, "action_reopen", ())
        .await
        .unwrap();
    offset
        .call::<_, ()>(&mut tx, "remove_move_reconcile", ())
        .await
        .unwrap();
    assert_eq!(
        deposit.cell(&mut tx, "is_reconciled").await.unwrap(),
        Cell::Bool(false)
    );
    assert_eq!(
        batch.cell(&mut tx, "state").await.unwrap(),
        Cell::Str("sent".into())
    );
    assert_eq!(
        paid.cells(&mut tx, "is_matched")
            .await
            .unwrap()
            .iter()
            .filter(|v| **v == Cell::Bool(false))
            .count(),
        1
    );
    // 166.67 went to the first payment and the exact rest to the second
    assert_eq!(booked(&mut tx).await, difference("66.66"));
    // Even after one pair reopens, another deposit cannot take the original clearing items.
    let second = env
        .records("account.bank.statement.line")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("journal_id", Cell::Id(journal))
                    .set_cell("date", Cell::Date(date))
                    .set_cell("payment_ref", Cell::Str("Second deposit".into()))
                    .set_cell("amount", Cell::Decimal(dec("100")))
                    .set_cell("matched_batch_id", Cell::Id(batch_id)),
            ],
        )
        .await
        .unwrap();
    assert!(second.call::<_, ()>(&mut tx, actions, ()).await.is_err());
    assert_eq!(second.cell(&mut tx, "move_id").await.unwrap(), Cell::Null);
    assert!(
        batch
            .call::<_, ()>(&mut tx, "action_reconcile_batch", ())
            .await
            .is_err()
    );
    assert!(
        batch
            .call::<_, ()>(&mut tx, "action_reset_draft", ())
            .await
            .is_err()
    );
    deposit
        .call::<_, ()>(&mut tx, "action_reconcile_line", ())
        .await
        .unwrap();
    assert_eq!(
        deposit
            .related(&mut tx, "move_id")
            .await
            .unwrap()
            .int()
            .unwrap(),
        mid
    );
    assert_eq!(
        tx.query("SELECT count(*) FROM account_move", &[])
            .await
            .unwrap()[0]
            .get::<_, i64>(0),
        // the reversal of the first exchange entry and the new entry
        move_count + if foreign { 2 } else { 0 }
    );
    assert_eq!(matched(&mut tx).await, 2);
    assert_eq!(booked(&mut tx).await, difference("133.33"));
    // A bank transaction keeps the date of the bank. Matched after that day was hard locked, its
    // entry takes a later date, because nobody can give the transaction another one.
    let late = env
        .records("account.bank.statement.line")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("journal_id", Cell::Id(journal))
                    .set_cell("date", Cell::Date(date))
                    .set_cell("payment_ref", Cell::Str("Late deposit".into()))
                    .set_cell("amount", Cell::Decimal(dec("25")))
                    .set_cell("counterpart_account_id", Cell::Id(accounts[1])),
            ],
        )
        .await
        .unwrap();
    tx.execute(
        "UPDATE res_company SET hard_lock_date=$2 WHERE id=$1",
        &[&company, &date],
    )
    .await
    .unwrap();
    tx.invalidate_all().await.unwrap();
    late.call::<_, ()>(&mut tx, actions, ()).await.unwrap();
    let entry = late.related(&mut tx, "move_id").await.unwrap();
    assert_eq!(
        entry.cell(&mut tx, "state").await.unwrap(),
        Cell::Str("posted".into())
    );
    assert!(
        matches!(entry.cell(&mut tx, "date").await.unwrap(), Cell::Date(posted) if posted > date)
    );
    assert_eq!(
        late.cell(&mut tx, "date").await.unwrap(),
        Cell::Date(date),
        "the transaction itself keeps its date"
    );
    tx.rollback().await.unwrap();
}
