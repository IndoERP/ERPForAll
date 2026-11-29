// SPDX-License-Identifier: MIT OR Apache-2.0
//! Customer and vendor ranks of partners: raised once per posting of an invoice document for the
//! partner and its commercial entity, never lowered, never by plain entries, and backfilled with
//! absolute counts.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]
use erp_addon_account::partner_rank::{backfill_partner_ranks, increase_ranks};
use erp_sdk::Command;
use erp_sdk::migrations::SemverVersion;
use erp_sdk::prelude::*;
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
    // posting reads external ids, which a harness without data files does not create
    .before_schema(
        "CREATE TABLE IF NOT EXISTS ir_model_data (\
         id bigserial PRIMARY KEY, \
         module text NOT NULL, \
         name text NOT NULL, \
         model text NOT NULL, \
         res_id int8 NOT NULL, \
         noupdate boolean NOT NULL DEFAULT false\
         )",
    )
    .schema_sync_options(erp_testkit::SchemaSyncOptions::inline().lifecycle(true))
    .build()
    .await
    .unwrap()
}

/// The groups the posting settings name, under their external ids (as
/// `tests/controlling_consolidation_multicompany.rs` seeds them).
async fn seed_security_groups(tx: &mut Transaction) {
    for (module, name) in [
        ("base", "group_user"),
        ("base", "group_system"),
        ("base", "group_erp_manager"),
        ("account", "group_account_readonly"),
        ("account", "group_account_user"),
        ("account", "group_account_manager"),
        ("account", "group_budget_override"),
        ("account", "group_cost_center_controlling"),
        ("account", "group_asset_cip"),
        ("account", "group_budget_avc"),
        ("account", "group_group_consolidation"),
    ] {
        let group: i64 = tx
            .query(
                "INSERT INTO res_groups (name) VALUES (jsonb_build_object('en_US', $1::text)) \
                 RETURNING id::int8",
                &[&name],
            )
            .await
            .unwrap()[0]
            .get(0);
        tx.execute(
            "INSERT INTO ir_model_data (module, name, model, res_id, noupdate) \
             VALUES ($1, $2, 'res.groups', $3, true)",
            &[&module, &name, &group],
        )
        .await
        .unwrap();
    }
}

fn text(value: &str) -> Cell {
    Cell::Str(value.into())
}

async fn company(tx: &mut Transaction) -> i64 {
    let currency = match tx
        .query("SELECT id::int8 FROM res_currency ORDER BY id LIMIT 1", &[])
        .await
        .unwrap()
        .first()
    {
        Some(row) => row.get(0),
        None => erp_testkit::fixtures::seed_currency_in(tx).await.unwrap(),
    };
    tx.env()
        .records("res.company")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", text("Ranks"))
                    .set_cell("currency_id", Cell::Id(currency)),
            ],
        )
        .await
        .unwrap()
        .ids()[0]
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

/// A journal written directly: the journal rules read declared settings that a harness without
/// data files does not install (as `tests/invoices.rs` does).
async fn journal(
    tx: &mut Transaction,
    company: i64,
    code: &str,
    kind: &str,
    default_account: i64,
) -> i64 {
    tx.query(
        "INSERT INTO account_journal (name, code, active, type, company_id, sequence, \
         refund_sequence, payment_sequence, sequence_reset, sequence_padding, color, show_on_dashboard, \
         default_account_id) \
         VALUES (jsonb_build_object('en_US', $2::text), $2::text, true, $3::text, $1, 10, \
         false, false, 'month', 4, 0, true, $4) RETURNING id::int8",
        &[&company, &code, &kind, &default_account],
    )
    .await
    .unwrap()[0]
        .get(0)
}

async fn partner(tx: &mut Transaction, company: i64, vals: RawVals) -> i64 {
    // account's company-dependent partner fields need a current company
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

/// A company with a sale, a purchase and a miscellaneous journal, a customer company with one
/// contact, and a vendor.
struct Books {
    company: i64,
    misc: i64,
    income: i64,
    customer: i64,
    contact: i64,
    vendor: i64,
}

async fn books(tx: &mut Transaction) -> Books {
    seed_security_groups(tx).await;
    let company = company(tx).await;
    let income = account(tx, company, "400000", "income").await;
    let expense = account(tx, company, "600000", "expense").await;
    account(tx, company, "121000", "asset_receivable").await;
    account(tx, company, "211000", "liability_payable").await;
    journal(tx, company, "INV", "sale", income).await;
    journal(tx, company, "BILL", "purchase", expense).await;
    let misc = journal(tx, company, "MISC", "general", income).await;
    let customer = partner(
        tx,
        company,
        RawVals::new()
            .set_cell("name", text("Azure Interior"))
            .set_cell("is_company", Cell::Bool(true)),
    )
    .await;
    let contact = partner(
        tx,
        company,
        RawVals::new()
            .set_cell("name", text("Azure buyer"))
            .set_cell("parent_id", Cell::Id(customer)),
    )
    .await;
    let vendor = partner(
        tx,
        company,
        RawVals::new().set_cell("name", text("Cedar Supply")),
    )
    .await;
    Books {
        company,
        misc,
        income,
        customer,
        contact,
        vendor,
    }
}

fn moves(tx: &Transaction, company: i64) -> Records {
    tx.env()
        .with_company(company)
        .unwrap()
        .records("account.move")
        .unwrap()
}

/// A draft document of `move_type` for `partner` with one line of 100.
async fn document(tx: &mut Transaction, b: &Books, move_type: &str, partner: i64) -> Records {
    let vals = RawVals::new()
        .set_cell("move_type", text(move_type))
        .set_cell("partner_id", Cell::Id(partner))
        .set_cell(
            "invoice_date",
            Cell::Date(Date::parse_odoo("2026-11-16").unwrap()),
        )
        .set_commands(
            "invoice_line_ids",
            [Command::create(
                RawVals::new()
                    .set_cell("name", text("Consulting"))
                    .set_cell("quantity", Cell::Decimal(Decimal::ONE))
                    .set_cell("price_unit", Cell::Decimal(Decimal::from(100))),
            )],
        );
    moves(tx, b.company).create(tx, vec![vals]).await.unwrap()
}

/// (customer rank, vendor rank) of `partner`, read through the ORM.
async fn ranks(tx: &mut Transaction, company: i64, partner: i64) -> (i32, i32) {
    let record = tx
        .env()
        .with_company(company)
        .unwrap()
        .records("res.partner")
        .unwrap()
        .browse([partner])
        .unwrap();
    let int = |cell: Cell| match cell {
        Cell::Int(value) => value,
        other => panic!("a rank is {other:?}"),
    };
    (
        int(record.cell(tx, "customer_rank").await.unwrap()),
        int(record.cell(tx, "supplier_rank").await.unwrap()),
    )
}

async fn post(tx: &mut Transaction, entry: &Records) {
    entry.call::<(), ()>(tx, "action_post", ()).await.unwrap();
}

#[tokio::test]
async fn increase_ranks_counts_partner_and_company_once_each() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx).await;
    let first = document(&mut tx, &b, "out_invoice", b.contact).await;
    let second = document(&mut tx, &b, "out_invoice", b.contact).await;
    let bill = document(&mut tx, &b, "in_invoice", b.vendor).await;
    tx.flush().await.unwrap();
    for partner in [b.contact, b.customer, b.vendor] {
        assert_eq!(ranks(&mut tx, b.company, partner).await, (0, 0));
    }
    let ids = [first.ids()[0], second.ids()[0], bill.ids()[0]];
    let before = tx.query_count();
    increase_ranks(&mut tx, &ids).await.unwrap();
    assert_eq!(tx.query_count() - before, 1, "one batched update");
    assert_eq!(ranks(&mut tx, b.company, b.contact).await, (2, 0));
    assert_eq!(ranks(&mut tx, b.company, b.customer).await, (2, 0));
    assert_eq!(ranks(&mut tx, b.company, b.vendor).await, (0, 1));
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn increase_ranks_without_invoices_runs_no_statement() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let before = tx.query_count();
    increase_ranks(&mut tx, &[]).await.unwrap();
    assert_eq!(tx.query_count(), before);
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn posting_ranks_customer_and_vendor() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx).await;
    let invoice = document(&mut tx, &b, "out_invoice", b.customer).await;
    let bill = document(&mut tx, &b, "in_invoice", b.vendor).await;
    post(&mut tx, &invoice).await;
    assert_eq!(ranks(&mut tx, b.company, b.customer).await, (1, 0));
    post(&mut tx, &bill).await;
    assert_eq!(ranks(&mut tx, b.company, b.vendor).await, (0, 1));
    let credit = document(&mut tx, &b, "out_refund", b.customer).await;
    post(&mut tx, &credit).await;
    assert_eq!(ranks(&mut tx, b.company, b.customer).await, (2, 0));
    // a plain entry naming the partners changes no rank
    let line = |partner: i64, debit: i64, credit: i64| {
        Command::create(
            RawVals::new()
                .set_cell("account_id", Cell::Id(b.income))
                .set_cell("name", text("Adjustment"))
                .set_cell("partner_id", Cell::Id(partner))
                .set_cell("debit", Cell::Decimal(Decimal::from(debit)))
                .set_cell("credit", Cell::Decimal(Decimal::from(credit))),
        )
    };
    let entry = moves(&tx, b.company)
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("move_type", text("entry"))
                    .set_cell("journal_id", Cell::Id(b.misc))
                    .set_cell("partner_id", Cell::Id(b.customer))
                    .set_cell("date", Cell::Date(Date::parse_odoo("2026-11-16").unwrap()))
                    .set_commands("line_ids", [line(b.customer, 10, 0), line(b.vendor, 0, 10)]),
            ],
        )
        .await
        .unwrap();
    post(&mut tx, &entry).await;
    assert_eq!(ranks(&mut tx, b.company, b.customer).await, (2, 0));
    assert_eq!(ranks(&mut tx, b.company, b.vendor).await, (0, 1));
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[test]
fn accounting_contact_menus_filter_without_inventing_a_first_document() {
    let views = include_str!("../views/partner_rank_views.xml");
    assert!(views.contains("{'search_default_customer': 1}"));
    assert!(views.contains("{'search_default_supplier': 1}"));
    assert!(!views.contains("default_customer_rank") && !views.contains("default_supplier_rank"));
}

#[tokio::test]
async fn backfill_counts_posted_documents_only() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx).await;
    let mut documents = Vec::new();
    for (move_type, partner, state) in [
        ("out_invoice", b.contact, "posted"),
        ("out_refund", b.customer, "posted"),
        ("out_invoice", b.customer, "draft"),
        ("out_invoice", b.customer, "cancel"),
        ("in_invoice", b.vendor, "posted"),
        ("in_refund", b.vendor, "posted"),
        ("in_invoice", b.vendor, "cancel"),
    ] {
        let id = document(&mut tx, &b, move_type, partner).await.ids()[0];
        documents.push((id, state));
    }
    tx.flush().await.unwrap();
    for (id, state) in &documents {
        tx.execute(
            "UPDATE account_move SET state = $2::text WHERE id = $1",
            &[id, state],
        )
        .await
        .unwrap();
    }
    // a stale count is replaced, not added to
    tx.execute(
        "UPDATE res_partner SET supplier_rank = jsonb_build_object($2::int8::text, 7) WHERE id = $1",
        &[&b.customer, &b.company],
    )
    .await
    .unwrap();
    let from = SemverVersion::new(1, 17, 0);
    backfill_partner_ranks(&mut tx, &from).await.unwrap();
    let expected = [
        (b.contact, (1, 0)),
        (b.customer, (2, 0)),
        (b.vendor, (0, 2)),
    ];
    for (partner, counts) in expected {
        assert_eq!(
            ranks(&mut tx, b.company, partner).await,
            counts,
            "partner {partner}"
        );
    }
    backfill_partner_ranks(&mut tx, &from).await.unwrap();
    for (partner, counts) in expected {
        assert_eq!(
            ranks(&mut tx, b.company, partner).await,
            counts,
            "partner {partner}"
        );
    }
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn posting_for_a_contact_ranks_the_contact_and_its_company_once_each() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx).await;
    let invoice = document(&mut tx, &b, "out_invoice", b.contact).await;
    post(&mut tx, &invoice).await;
    assert_eq!(ranks(&mut tx, b.company, b.contact).await, (1, 0));
    assert_eq!(ranks(&mut tx, b.company, b.customer).await, (1, 0));
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn increase_ranks_skips_plain_entries() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx).await;
    let entry = moves(&tx, b.company)
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("move_type", text("entry"))
                    .set_cell("journal_id", Cell::Id(b.misc))
                    .set_cell("partner_id", Cell::Id(b.customer)),
            ],
        )
        .await
        .unwrap();
    tx.flush().await.unwrap();
    let before = tx.query_count();
    increase_ranks(&mut tx, &entry.ids()).await.unwrap();
    assert_eq!(
        tx.query_count() - before,
        1,
        "one batch, no matching update"
    );
    assert_eq!(ranks(&mut tx, b.company, b.customer).await, (0, 0));
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn resetting_cancelling_and_reposting_never_lowers_a_rank() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx).await;
    tx.env()
        .with_company(b.company)
        .unwrap()
        .records("res.company")
        .unwrap()
        .browse([b.company])
        .unwrap()
        .write(
            &mut tx,
            RawVals::new().set_cell("allow_posted_reset", Cell::Bool(true)),
        )
        .await
        .unwrap();
    let invoice = document(&mut tx, &b, "out_invoice", b.customer).await;
    post(&mut tx, &invoice).await;
    assert_eq!(ranks(&mut tx, b.company, b.customer).await, (1, 0));
    for (method, state, expected) in [
        ("button_draft", "draft", (1, 0)),
        ("button_cancel", "cancel", (1, 0)),
        ("button_draft", "draft", (1, 0)),
        // each posting counts, a repost too
        ("action_post", "posted", (2, 0)),
    ] {
        invoice.call::<(), ()>(&mut tx, method, ()).await.unwrap();
        assert_eq!(invoice.cell(&mut tx, "state").await.unwrap(), text(state));
        assert_eq!(
            ranks(&mut tx, b.company, b.customer).await,
            expected,
            "after {method}"
        );
    }
    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}
