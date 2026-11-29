// SPDX-License-Identifier: MIT OR Apache-2.0
//! The salesperson of customer invoices and credit notes (`invoice_user_id`): taken from the
//! partner or its commercial partner, left empty by the system principal and by an explicit empty
//! value, refused on vendor bills, cleared when a draft becomes a bill, and proposed by the
//! partner onchange.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]
use erp_sdk::prelude::*;
use erp_sdk::{ErrorKind, ValueMap};
use erp_testkit::Harness;

async fn harness() -> Harness {
    Harness::builder([
        &erp_addon_base::ADDON,
        &erp_addon_web::ADDON,
        &erp_addon_uom::ADDON,
        &erp_addon_product::ADDON,
        &erp_addon_analytic::ADDON,
        &erp_addon_account::ADDON,
    ])
    .require_sql_objects([&erp_addon_account::reconcile::history_guard::MANIFEST])
    .schema_sync_options(erp_testkit::SchemaSyncOptions::inline().lifecycle(true))
    .build()
    .await
    .unwrap()
}

fn text(value: &str) -> Cell {
    Cell::Str(value.into())
}

async fn company(tx: &mut Transaction, name: &str) -> i64 {
    let rows = tx
        .query("SELECT id::int8 FROM res_currency ORDER BY id LIMIT 1", &[])
        .await
        .unwrap();
    let currency = match rows.first() {
        Some(row) => row.get(0),
        None => erp_testkit::fixtures::seed_currency_in(tx).await.unwrap(),
    };
    let vals = RawVals::new()
        .set_cell("name", text(name))
        .set_cell("currency_id", Cell::Id(currency));
    tx.env()
        .records("res.company")
        .unwrap()
        .create(tx, vec![vals])
        .await
        .unwrap()
        .ids()[0]
}

/// A journal written directly: the journal rules read declared settings that a harness without
/// data files does not install.
async fn journal(tx: &mut Transaction, company: i64, code: &str, kind: &str, account: i64) -> i64 {
    tx.query(
        "INSERT INTO account_journal (name, code, active, type, company_id, sequence, \
         refund_sequence, payment_sequence, sequence_reset, sequence_padding, color, show_on_dashboard, \
         default_account_id) \
         VALUES (jsonb_build_object('en_US', $2::text), $2::text, true, $3::text, $1, 10, \
         false, false, 'month', 4, 0, true, $4) RETURNING id::int8",
        &[&company, &code, &kind, &account],
    )
    .await
    .unwrap()[0]
        .get(0)
}

async fn account(tx: &mut Transaction, company: i64, code: &str, kind: &str) -> i64 {
    tx.env()
        .with_company(company)
        .unwrap()
        .records("account.account")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", text(code))
                    .set_cell("code", text(code))
                    .set_cell("account_type", text(kind)),
            ],
        )
        .await
        .unwrap()
        .ids()[0]
}

struct Books {
    company: i64,
    sale: i64,
    purchase: i64,
}

async fn books(tx: &mut Transaction, name: &str) -> Books {
    let company = company(tx, name).await;
    let income = account(tx, company, "400000", "income").await;
    let expense = account(tx, company, "600000", "expense").await;
    account(tx, company, "121000", "asset_receivable").await;
    account(tx, company, "211000", "liability_payable").await;
    let sale = journal(tx, company, "INV", "sale", income).await;
    let purchase = journal(tx, company, "BILL", "purchase", expense).await;
    Books {
        company,
        sale,
        purchase,
    }
}

/// A user row (the harness has no access rules to satisfy).
async fn user(tx: &mut Transaction, login: &str) -> i64 {
    tx.flush().await.unwrap();
    let id = tx
        .query(
            "INSERT INTO res_users (name, login, active) VALUES ($1::text, $1::text, true) \
             RETURNING id::int8",
            &[&login],
        )
        .await
        .unwrap()[0]
        .get(0);
    tx.invalidate_all().await.unwrap();
    id
}

/// A partner created in `company` (a contact copies company-dependent fields of its parent).
async fn partner(tx: &mut Transaction, company: i64, vals: RawVals) -> i64 {
    tx.env()
        .with_company(company)
        .unwrap()
        .records("res.partner")
        .unwrap()
        .create(tx, vec![vals])
        .await
        .unwrap()
        .ids()[0]
}

fn moves(tx: &Transaction, company: i64) -> Records {
    tx.env()
        .with_company(company)
        .unwrap()
        .records("account.move")
        .unwrap()
}

fn invoice(move_type: &str, partner: i64) -> RawVals {
    RawVals::new()
        .set_cell("move_type", text(move_type))
        .set_cell("partner_id", Cell::Id(partner))
}

async fn salesperson(entry: &Records, tx: &mut Transaction) -> Cell {
    entry.cell(tx, "invoice_user_id").await.unwrap()
}

#[tokio::test]
async fn a_customer_invoice_takes_the_partner_salesperson() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Salesperson Co").await;
    let seller = user(&mut tx, "partner-seller").await;
    let customer = partner(
        &mut tx,
        b.company,
        RawVals::new()
            .set_cell("name", text("Azure"))
            .set_cell("user_id", Cell::Id(seller)),
    )
    .await;
    let entry = moves(&tx, b.company)
        .create(&mut tx, vec![invoice("out_invoice", customer)])
        .await
        .unwrap();
    assert_eq!(salesperson(&entry, &mut tx).await, Cell::Id(seller));
    let credit = moves(&tx, b.company)
        .create(&mut tx, vec![invoice("out_refund", customer)])
        .await
        .unwrap();
    assert_eq!(salesperson(&credit, &mut tx).await, Cell::Id(seller));
}

#[tokio::test]
async fn a_contact_brings_its_company_salesperson() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Contact Co").await;
    let seller = user(&mut tx, "company-seller").await;
    let firm = partner(
        &mut tx,
        b.company,
        RawVals::new()
            .set_cell("name", text("Birch Ltd"))
            .set_cell("is_company", Cell::Bool(true))
            .set_cell("user_id", Cell::Id(seller)),
    )
    .await;
    let contact = partner(
        &mut tx,
        b.company,
        RawVals::new()
            .set_cell("name", text("Bea Birch"))
            .set_cell("parent_id", Cell::Id(firm)),
    )
    .await;
    let entry = moves(&tx, b.company)
        .create(&mut tx, vec![invoice("out_invoice", contact)])
        .await
        .unwrap();
    assert_eq!(salesperson(&entry, &mut tx).await, Cell::Id(seller));
}

#[tokio::test]
async fn the_system_principal_leaves_it_empty_without_a_partner_salesperson() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "System Co").await;
    let customer = partner(
        &mut tx,
        b.company,
        RawVals::new().set_cell("name", text("Cedar")),
    )
    .await;
    let entry = moves(&tx, b.company)
        .create(&mut tx, vec![invoice("out_invoice", customer)])
        .await
        .unwrap();
    assert_eq!(salesperson(&entry, &mut tx).await, Cell::Null);
}

#[tokio::test]
async fn an_explicit_empty_salesperson_stays_empty() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Import Co").await;
    let seller = user(&mut tx, "import-seller").await;
    let customer = partner(
        &mut tx,
        b.company,
        RawVals::new()
            .set_cell("name", text("Dune"))
            .set_cell("user_id", Cell::Id(seller)),
    )
    .await;
    let entry = moves(&tx, b.company)
        .create(
            &mut tx,
            vec![invoice("out_invoice", customer).set_cell("invoice_user_id", Cell::Null)],
        )
        .await
        .unwrap();
    assert_eq!(salesperson(&entry, &mut tx).await, Cell::Null);
}

#[tokio::test]
async fn a_vendor_bill_refuses_a_salesperson() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Bill Co").await;
    let seller = user(&mut tx, "bill-seller").await;
    let vendor = partner(
        &mut tx,
        b.company,
        RawVals::new().set_cell("name", text("Elm Supply")),
    )
    .await;
    let bills = moves(&tx, b.company);
    let refused = tx
        .savepoint(async |tx| {
            bills
                .create(
                    tx,
                    vec![
                        invoice("in_invoice", vendor).set_cell("invoice_user_id", Cell::Id(seller)),
                    ],
                )
                .await
        })
        .await
        .expect_err("a vendor bill has no salesperson");
    assert_eq!(refused.kind(), ErrorKind::Validation, "{refused}");
    assert!(
        refused.to_string().contains(
            "Only customer invoices and credit notes have a salesperson; remove it from this \
             vendor bill or journal entry."
        ),
        "{refused}"
    );
    // a vendor bill created without one gets none from its partner either
    let bill = bills
        .create(&mut tx, vec![invoice("in_invoice", vendor)])
        .await
        .unwrap();
    assert_eq!(salesperson(&bill, &mut tx).await, Cell::Null);
}

#[tokio::test]
async fn a_draft_vendor_bill_refuses_a_new_salesperson() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Draft Bill Co").await;
    let seller = user(&mut tx, "draft-bill-seller").await;
    let vendor = partner(
        &mut tx,
        b.company,
        RawVals::new().set_cell("name", text("Hazel Supply")),
    )
    .await;
    let bill = moves(&tx, b.company)
        .create(&mut tx, vec![invoice("in_invoice", vendor)])
        .await
        .unwrap();
    let refused = tx
        .savepoint(async |tx| {
            bill.write(
                tx,
                RawVals::new().set_cell("invoice_user_id", Cell::Id(seller)),
            )
            .await
        })
        .await
        .expect_err("a draft vendor bill has no salesperson");
    assert_eq!(refused.kind(), ErrorKind::Validation, "{refused}");
    assert!(
        refused.to_string().contains(
            "Only customer invoices and credit notes have a salesperson; remove it from this \
             vendor bill or journal entry."
        ),
        "{refused}"
    );
    assert_eq!(salesperson(&bill, &mut tx).await, Cell::Null);
}

#[tokio::test]
async fn a_context_default_salesperson_wins_over_the_partner() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Default Co").await;
    let seller = user(&mut tx, "default-partner-seller").await;
    let chosen = user(&mut tx, "default-context-seller").await;
    let customer = partner(
        &mut tx,
        b.company,
        RawVals::new()
            .set_cell("name", text("Ivy"))
            .set_cell("user_id", Cell::Id(seller)),
    )
    .await;
    let entry = moves(&tx, b.company)
        .with_context([("default_invoice_user_id", Value::Int(chosen))])
        .create(&mut tx, vec![invoice("out_invoice", customer)])
        .await
        .unwrap();
    assert_eq!(salesperson(&entry, &mut tx).await, Cell::Id(chosen));
}

#[tokio::test]
async fn a_default_customer_supplies_its_salesperson() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Default customer").await;
    let seller = user(&mut tx, "default-customer-seller").await;
    let customer = partner(
        &mut tx,
        b.company,
        RawVals::new()
            .set_cell("name", text("Customer"))
            .set_cell("user_id", Cell::Id(seller)),
    )
    .await;
    let records =
        moves(&tx, b.company).with_context([("default_partner_id", Value::Int(customer))]);
    let base = RawVals::new().set_cell("move_type", text("out_invoice"));
    let invoice = records.create(&mut tx, vec![base.clone()]).await.unwrap();
    assert_eq!(salesperson(&invoice, &mut tx).await, Cell::Id(seller));
    let blank = records
        .create(&mut tx, vec![base.set_cell("partner_id", Cell::Null)])
        .await
        .unwrap();
    assert_eq!(salesperson(&blank, &mut tx).await, Cell::Null);
}

#[tokio::test]
async fn turning_a_draft_invoice_into_a_bill_clears_the_salesperson() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Retype Co").await;
    let seller = user(&mut tx, "retype-seller").await;
    let customer = partner(
        &mut tx,
        b.company,
        RawVals::new()
            .set_cell("name", text("Fir"))
            .set_cell("user_id", Cell::Id(seller)),
    )
    .await;
    let entry = moves(&tx, b.company)
        .create(
            &mut tx,
            vec![invoice("out_invoice", customer).set_cell("journal_id", Cell::Id(b.sale))],
        )
        .await
        .unwrap();
    assert_eq!(salesperson(&entry, &mut tx).await, Cell::Id(seller));
    entry
        .write(
            &mut tx,
            RawVals::new()
                .set_cell("move_type", text("in_invoice"))
                .set_cell("journal_id", Cell::Id(b.purchase)),
        )
        .await
        .unwrap();
    assert_eq!(salesperson(&entry, &mut tx).await, Cell::Null);
}

#[tokio::test]
async fn onchange_partner_proposes_the_salesperson() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Onchange Co").await;
    let seller = user(&mut tx, "onchange-seller").await;
    let customer = partner(
        &mut tx,
        b.company,
        RawVals::new()
            .set_cell("name", text("Gum"))
            .set_cell("user_id", Cell::Id(seller)),
    )
    .await;
    let obj = |pairs: Vec<(&str, Value)>| -> Value {
        let mut map = ValueMap::new();
        for (k, v) in pairs {
            map.insert(k.to_owned(), v);
        }
        Value::Map(std::sync::Arc::new(map))
    };
    let result = moves(&tx, b.company)
        .web_call(
            &mut tx,
            "onchange",
            &obj(vec![
                (
                    "values",
                    obj(vec![
                        ("move_type", Value::str("out_invoice")),
                        ("state", Value::str("draft")),
                        ("company_id", Value::Int(b.company)),
                        ("journal_id", Value::Int(b.sale)),
                        ("partner_id", Value::Int(customer)),
                        ("invoice_user_id", Value::False),
                    ]),
                ),
                ("field_names", Value::list([Value::str("partner_id")])),
                ("fields_spec", obj(vec![("invoice_user_id", obj(vec![]))])),
            ]),
        )
        .await
        .unwrap();
    let value = result.dict().unwrap().get("value").unwrap();
    let proposed = value.dict().unwrap().get("invoice_user_id").unwrap();
    let proposed = match proposed {
        Value::Int(id) => id,
        Value::Map(map) => match map.get("id") {
            Some(Value::Int(id)) => *id,
            other => panic!("invoice_user_id is {other:?}"),
        },
        other => panic!("invoice_user_id is {other:?}"),
    };
    assert_eq!(proposed, seller);
}
