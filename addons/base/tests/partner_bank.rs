// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bank accounts of contacts (`res.partner.bank`): one number per contact once separators are
//! removed, a number needs a letter or digit, the BIC in capitals, the display name, the contact's
//! list of active accounts, and accounts deleted with their contact.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]
use erp_sdk::ErrorKind;
use erp_sdk::prelude::*;
use erp_testkit::Harness;

async fn harness() -> Harness {
    Harness::builder([&erp_addon_base::ADDON])
        .build()
        .await
        .unwrap()
}

fn text(value: &str) -> Cell {
    Cell::Str(value.into())
}

async fn partner(tx: &mut Transaction, name: &str) -> i64 {
    tx.env()
        .records("res.partner")
        .unwrap()
        .create(tx, vec![RawVals::new().set_cell("name", text(name))])
        .await
        .unwrap()
        .ids()[0]
}

fn bank_vals(partner: i64, number: &str) -> RawVals {
    RawVals::new()
        .set_cell("partner_id", Cell::Id(partner))
        .set_cell("account_number", text(number))
}

/// Creates the bank account in a savepoint and flushes it, so a database refusal surfaces here.
async fn try_bank(tx: &mut Transaction, vals: RawVals) -> Result<Records> {
    let banks = tx.env().records("res.partner.bank").unwrap();
    tx.savepoint(async move |tx| {
        let created = banks.create(tx, vec![vals]).await?;
        tx.flush().await?;
        Ok(created)
    })
    .await
}

async fn bank(tx: &mut Transaction, vals: RawVals) -> Records {
    try_bank(tx, vals).await.unwrap()
}

#[tokio::test]
async fn account_numbers_are_unique_per_partner_after_sanitizing() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let owner = partner(&mut tx, "Mitra Kayu").await;
    let other = partner(&mut tx, "Kopi Gunung").await;
    let first = bank(&mut tx, bank_vals(owner, "BE68 5390 0754 7034")).await;
    assert_eq!(
        first
            .cell(&mut tx, "sanitized_account_number")
            .await
            .unwrap(),
        text("BE68539007547034")
    );
    let error = try_bank(&mut tx, bank_vals(owner, "be68-5390-0754-7034"))
        .await
        .expect_err("the same number twice on one partner");
    assert_eq!(error.kind(), ErrorKind::Validation, "{error}");
    assert!(
        error
            .message()
            .contains("This partner already has a bank account with this number."),
        "{error}"
    );
    let reused = bank(&mut tx, bank_vals(other, "be68-5390-0754-7034")).await;
    assert_eq!(
        reused
            .cell(&mut tx, "sanitized_account_number")
            .await
            .unwrap(),
        text("BE68539007547034")
    );
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn an_account_number_without_letters_or_digits_is_refused() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let owner = partner(&mut tx, "Separator Only").await;
    let error = try_bank(&mut tx, bank_vals(owner, "---"))
        .await
        .expect_err("a number of separators only");
    assert_eq!(error.kind(), ErrorKind::Validation, "{error}");
    assert!(
        error
            .message()
            .contains("Enter an account number with at least one letter or digit."),
        "{error}"
    );
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn the_bic_is_stored_in_capitals() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let owner = partner(&mut tx, "Capital Bic").await;
    let account = bank(
        &mut tx,
        bank_vals(owner, "0987 6543 21").set_cell("bank_bic", text("exrbidjb ")),
    )
    .await;
    assert_eq!(
        account.cell(&mut tx, "bank_bic").await.unwrap(),
        text("EXRBIDJB")
    );
    account
        .write(&mut tx, RawVals::new().set_cell("bank_bic", text("  ")))
        .await
        .unwrap();
    assert_eq!(account.cell(&mut tx, "bank_bic").await.unwrap(), Cell::Null);
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn display_name_shows_the_number_and_the_bank() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let owner = partner(&mut tx, "Labelled").await;
    let named = bank(
        &mut tx,
        bank_vals(owner, "123").set_cell("bank_name", text("Demo Bank")),
    )
    .await;
    let plain = bank(&mut tx, bank_vals(owner, "456")).await;
    assert_eq!(
        named.cell(&mut tx, "display_name").await.unwrap(),
        text("123 - Demo Bank")
    );
    assert_eq!(
        plain.cell(&mut tx, "display_name").await.unwrap(),
        text("456")
    );
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_partner_lists_its_active_bank_accounts() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let owner = partner(&mut tx, "Two Accounts").await;
    let kept = bank(&mut tx, bank_vals(owner, "111")).await;
    let archived = bank(&mut tx, bank_vals(owner, "222")).await;
    archived
        .write(
            &mut tx,
            RawVals::new().set_cell("active", Cell::Bool(false)),
        )
        .await
        .unwrap();
    let contact = tx
        .env()
        .records("res.partner")
        .unwrap()
        .browse([owner])
        .unwrap();
    let listed = contact.related(&mut tx, "bank_ids").await.unwrap();
    assert_eq!(listed.ids(), kept.ids());
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn deleting_a_partner_without_documents_deletes_its_bank_accounts() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let owner = partner(&mut tx, "Leaving").await;
    let account = bank(&mut tx, bank_vals(owner, "333")).await;
    let id = account.ids()[0];
    tx.env()
        .records("res.partner")
        .unwrap()
        .browse([owner])
        .unwrap()
        .unlink(&mut tx)
        .await
        .unwrap();
    tx.flush().await.unwrap();
    let left: i64 = tx
        .query(
            "SELECT count(*) FROM res_partner_bank WHERE id = $1",
            &[&id],
        )
        .await
        .unwrap()[0]
        .get(0);
    assert_eq!(left, 0);
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}
