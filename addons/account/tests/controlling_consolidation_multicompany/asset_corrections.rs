// SPDX-License-Identifier: MIT OR Apache-2.0
//! Corrections of an asset: undone depreciation and disposal, reopening and the disposal date.
use super::*;

struct Books {
    company: i64,
    journal: i64,
    bank: i64,
    cip: i64,
    fixed: i64,
    accum: i64,
    expense: i64,
    result: i64,
}

async fn books(tx: &mut Transaction) -> Books {
    seed_security_groups(tx).await;
    let usd = ensure_currency(tx, "USD", "$").await;
    let company = make_company(tx, "Asset Works", usd).await;
    Books {
        company,
        journal: make_journal(tx, company, "General", "GEN").await,
        bank: make_account(tx, company, "Bank", "1010", "asset_cash").await,
        cip: make_account(tx, company, "Projects", "1590", "asset_non_current").await,
        fixed: make_account(tx, company, "Fixed Assets", "1510", "asset_fixed").await,
        accum: make_account(tx, company, "Accum Dep", "1519", "asset_non_current").await,
        expense: make_account(tx, company, "Dep Expense", "6810", "expense_depreciation").await,
        result: make_account(tx, company, "Disposals", "6900", "expense").await,
    }
}

impl Books {
    /// A draft straight-line asset with one installment a month.
    async fn asset(&self, tx: &mut Transaction, value: &str, start: Date, periods: i32) -> Records {
        co_env(tx, self.company)
            .records("account.asset")
            .unwrap()
            .create(
                tx,
                vec![
                    RawVals::new()
                        .set_cell("name", Cell::Str("Press".into()))
                        .set_cell("company_id", Cell::Id(self.company))
                        .set_cell("journal_id", Cell::Id(self.journal))
                        .set_cell("account_asset_id", Cell::Id(self.fixed))
                        .set_cell("account_depreciation_id", Cell::Id(self.accum))
                        .set_cell("account_depreciation_expense_id", Cell::Id(self.expense))
                        .set_cell("account_disposal_gain_loss_id", Cell::Id(self.result))
                        .set_cell("acquisition_date", Cell::Date(start))
                        .set_cell("original_value", Cell::Decimal(dec(value)))
                        .set_cell("salvage_value", Cell::Decimal(Decimal::ZERO))
                        .set_cell("method_number", Cell::Int(periods))
                        .set_cell("method_period", Cell::Int(1)),
                ],
            )
            .await
            .unwrap()
    }

    /// Posted balances of the cost, accumulated depreciation, expense and disposal accounts.
    async fn balances(&self, tx: &mut Transaction) -> [Decimal; 4] {
        let mut found = [Decimal::ZERO; 4];
        for (sum, account) in
            found
                .iter_mut()
                .zip([self.fixed, self.accum, self.expense, self.result])
        {
            *sum = balance(tx, account).await;
        }
        found
    }
}

async fn balance(tx: &mut Transaction, account: i64) -> Decimal {
    tx.query(
        "SELECT COALESCE(SUM(balance), 0) FROM account_move_line \
         WHERE account_id = $1 AND parent_state = 'posted'",
        &[&account],
    )
    .await
    .unwrap()[0]
        .get(0)
}

async fn act(tx: &mut Transaction, record: &Records, action: &'static str) {
    record.call::<(), ()>(tx, action, ()).await.unwrap();
}

/// The text of the refusal of `action`, which changes nothing.
async fn refused(tx: &mut Transaction, record: &Records, action: &'static str) -> String {
    tx.savepoint(async |tx| {
        if action == "action_reverse" {
            record.call::<(), Value>(tx, action, ()).await.map(|_| ())
        } else {
            record.call::<(), ()>(tx, action, ()).await
        }
    })
    .await
    .unwrap_err()
    .message()
    .to_owned()
}

/// `(sequence, date, amount, state)` of the board.
async fn board(tx: &mut Transaction, asset: &Records) -> Vec<(i32, Date, Decimal, String)> {
    tx.query(
        "SELECT sequence, depreciation_date, amount, state::text \
         FROM account_asset_depreciation_line WHERE asset_id = $1 ORDER BY sequence",
        &[&asset.int().unwrap()],
    )
    .await
    .unwrap()
    .iter()
    .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
    .collect()
}

/// The entry of installment `sequence`.
async fn entry_of(tx: &mut Transaction, asset: &Records, sequence: i32) -> Option<i64> {
    tx.query(
        "SELECT move_id::int8 FROM account_asset_depreciation_line \
         WHERE asset_id = $1 AND sequence = $2",
        &[&asset.int().unwrap(), &sequence],
    )
    .await
    .unwrap()[0]
        .get(0)
}

fn entry(tx: &Transaction, id: i64) -> Records {
    tx.env()
        .records("account.move")
        .unwrap()
        .browse([id])
        .unwrap()
}

async fn state(tx: &mut Transaction, record: &Records) -> String {
    match record.cell(tx, "state").await.unwrap() {
        Cell::Str(state) => state.to_string(),
        other => panic!("state {other:?}"),
    }
}

async fn dispose_on(tx: &mut Transaction, asset: &Records, date: Date) {
    asset
        .write(
            tx,
            RawVals::new().set_cell("disposal_date", Cell::Date(date)),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn depreciation_and_disposal_are_undone_on_the_asset() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx).await;
    let hundred = dec("100");

    // a board computed before the value was corrected is built again on Confirm
    let press = b.asset(&mut tx, "2400", d(2026, 1, 16), 12).await;
    act(&mut tx, &press, "action_compute_depreciation_board").await;
    press
        .write(
            &mut tx,
            RawVals::new().set_cell("original_value", Cell::Decimal(dec("1200"))),
        )
        .await
        .unwrap();
    act(&mut tx, &press, "action_validate").await;
    let first = board(&mut tx, &press).await;
    assert_eq!(first.len(), 12);
    assert!(first.iter().all(|line| line.2 == hundred));
    for _ in 0..3 {
        act(&mut tx, &press, "action_post_next_depreciation").await;
    }
    assert_eq!(
        b.balances(&mut tx).await,
        [Decimal::ZERO, dec("-300"), dec("300"), Decimal::ZERO]
    );

    // the entry alone is not reversed, the installment is
    let third = entry_of(&mut tx, &press, 3).await.unwrap();
    let source = entry(&tx, third);
    let text = refused(&mut tx, &source, "action_reverse").await;
    assert!(text.contains("Undo Last Depreciation"), "{text}");
    act(&mut tx, &press, "action_undo_last_depreciation").await;
    assert_eq!(board(&mut tx, &press).await[2].3, "draft");
    assert_eq!(entry_of(&mut tx, &press, 3).await, None);
    assert_eq!(state(&mut tx, &press).await, "open");
    assert_eq!(
        press.cell(&mut tx, "value_residual").await.unwrap(),
        Cell::Decimal(dec("1000"))
    );
    assert_eq!(
        b.balances(&mut tx).await,
        [Decimal::ZERO, dec("-200"), dec("200"), Decimal::ZERO]
    );
    let on_the_day: i64 = tx
        .query(
            "SELECT count(*) FROM account_move \
             WHERE company_id = $1 AND date = '2026-03-16' AND state = 'posted'",
            &[&b.company],
        )
        .await
        .unwrap()[0]
        .get(0);
    assert_eq!(on_the_day, 2, "the reversal carries the date of its entry");

    // an earlier release let somebody reverse the entry of an installment by hand
    let second = entry_of(&mut tx, &press, 2).await.unwrap();
    let mark = "UPDATE account_asset_depreciation_line SET state = $2 WHERE move_id = $1";
    tx.execute(mark, &[&second, &"draft"]).await.unwrap();
    let source = entry(&tx, second);
    let Value::Map(action) = source
        .call::<(), Value>(&mut tx, "action_reverse", ())
        .await
        .unwrap()
    else {
        panic!("the reversal opens")
    };
    let Value::Int(reversal) = action["res_id"] else {
        panic!("the reversal has an id")
    };
    let reversal = entry(&tx, reversal);
    act(&mut tx, &reversal, "action_post").await;
    tx.execute(mark, &[&second, &"posted"]).await.unwrap();
    act(&mut tx, &press, "action_undo_last_depreciation").await;
    assert_eq!(
        b.balances(&mut tx).await[1],
        dec("-100"),
        "the entry is not reversed a second time"
    );
    assert_eq!(board(&mut tx, &press).await[1].3, "draft");

    // the installments are posted again; a rebuilt board keeps its dates and amounts
    act(&mut tx, &press, "action_post_next_depreciation").await;
    act(&mut tx, &press, "action_post_next_depreciation").await;
    let before = board(&mut tx, &press).await;
    act(&mut tx, &press, "action_compute_depreciation_board").await;
    assert_eq!(board(&mut tx, &press).await, before);

    // the disposal takes the chosen day and leaves no due installment behind
    for (day, expected) in [
        (d(2026, 6, 20), "3 depreciation entries"),
        (d(2026, 2, 20), "posted up to 2026-03-16"),
        (d(2026, 1, 1), "before the acquisition date"),
        (d(2999, 1, 1), "in the future"),
    ] {
        dispose_on(&mut tx, &press, day).await;
        let text = refused(&mut tx, &press, "action_dispose_asset").await;
        assert!(text.contains(expected), "{day}: {text}");
    }
    for _ in 0..3 {
        act(&mut tx, &press, "action_post_next_depreciation").await;
    }
    dispose_on(&mut tx, &press, d(2026, 6, 20)).await;
    act(&mut tx, &press, "action_dispose_asset").await;
    let disposal = press.related(&mut tx, "disposal_move_id").await.unwrap();
    assert_eq!(
        disposal.cell(&mut tx, "date").await.unwrap(),
        Cell::Date(d(2026, 6, 20))
    );
    assert_eq!(
        b.balances(&mut tx).await,
        [dec("-1200"), Decimal::ZERO, dec("600"), dec("600")]
    );
    let text = refused(&mut tx, &disposal, "action_reverse").await;
    assert!(text.contains("Undo Disposal"), "{text}");
    let text = refused(&mut tx, &press, "action_undo_last_depreciation").await;
    assert!(text.contains("Undo Disposal"), "{text}");

    act(&mut tx, &press, "action_reopen").await;
    assert_eq!(state(&mut tx, &press).await, "open");
    assert_eq!(
        b.balances(&mut tx).await,
        [Decimal::ZERO, dec("-600"), dec("600"), Decimal::ZERO]
    );
    assert_eq!(
        board(&mut tx, &press).await[6..],
        first[6..],
        "the deleted installments are back"
    );
    assert_eq!(
        press.cell(&mut tx, "disposal_date").await.unwrap(),
        Cell::Null
    );

    // a closed asset continues, or is disposed of with the book value that is left
    act(&mut tx, &press, "action_close").await;
    act(&mut tx, &press, "action_reopen").await;
    assert_eq!(state(&mut tx, &press).await, "open");
    assert_eq!(board(&mut tx, &press).await[6..], first[6..]);
    act(&mut tx, &press, "action_close").await;
    dispose_on(&mut tx, &press, d(2026, 8, 31)).await;
    act(&mut tx, &press, "action_dispose_asset").await;
    assert_eq!(state(&mut tx, &press).await, "disposed");
    assert_eq!(
        b.balances(&mut tx).await,
        [dec("-1200"), Decimal::ZERO, dec("600"), dec("600")]
    );

    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_fully_depreciated_asset_leaves_the_books() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx).await;
    for (salvage, items) in [
        ("100", vec![dec("-1000"), dec("900"), dec("100")]),
        ("0", vec![dec("-1000"), dec("1000")]),
    ] {
        let press = b.asset(&mut tx, "1000", d(2026, 1, 1), 2).await;
        press
            .write(
                &mut tx,
                RawVals::new().set_cell("salvage_value", Cell::Decimal(dec(salvage))),
            )
            .await
            .unwrap();
        act(&mut tx, &press, "action_validate").await;
        act(&mut tx, &press, "action_post_next_depreciation").await;
        act(&mut tx, &press, "action_post_next_depreciation").await;
        assert_eq!(state(&mut tx, &press).await, "close");
        let text = refused(&mut tx, &press, "action_reopen").await;
        assert!(text.contains("fully depreciated"), "{text}");

        act(&mut tx, &press, "action_dispose_asset").await;
        let disposal = press.related(&mut tx, "disposal_move_id").await.unwrap();
        let booked: Vec<Decimal> = tx
            .query(
                "SELECT balance FROM account_move_line WHERE move_id = $1 ORDER BY id",
                &[&disposal.int().unwrap()],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect();
        assert_eq!(booked, items);

        // back to closed, and to running once an installment is taken back
        act(&mut tx, &press, "action_reopen").await;
        assert_eq!(state(&mut tx, &press).await, "close");
        assert_eq!(b.balances(&mut tx).await[0], Decimal::ZERO);
        act(&mut tx, &press, "action_undo_last_depreciation").await;
        assert_eq!(state(&mut tx, &press).await, "open");
        act(&mut tx, &press, "action_undo_last_depreciation").await;
        let text = refused(&mut tx, &press, "action_undo_last_depreciation").await;
        assert!(text.contains("no posted depreciation"), "{text}");
        assert_eq!(b.balances(&mut tx).await, [Decimal::ZERO; 4]);
    }
    tx.rollback().await.unwrap();
    drop(tx);
    h.cleanup().await.unwrap();
}
