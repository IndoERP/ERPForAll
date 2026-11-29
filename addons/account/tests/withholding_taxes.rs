// SPDX-License-Identifier: MIT OR Apache-2.0
//! Withholding taxes as negative-rate percent taxes with the default +100 % repartition: the tax
//! and receivable/payable lines and totals of customer invoices and vendor bills, the side each
//! tax line takes on every document type, rounding per line, posting, and settling the net amount
//! by matching a payment entry.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]
use erp_sdk::Command;
use erp_sdk::prelude::*;
use erp_testkit::Harness;

/// The invoice harness, with `ir_model_data` created before the schema so posting can resolve the
/// settings groups it needs to create fiscal periods.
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

/// The groups the settings registry looks up by external id.
async fn seed_security_groups(tx: &mut Transaction) {
    for (module, name, label) in [
        ("base", "group_user", "Internal User"),
        ("base", "group_system", "Settings"),
        ("base", "group_erp_manager", "Access Rights"),
        ("account", "group_account_readonly", "Accounting Readonly"),
        ("account", "group_account_user", "Accounting User"),
        ("account", "group_account_manager", "Accounting Manager"),
        ("account", "group_budget_override", "Budget Override"),
        (
            "account",
            "group_cost_center_controlling",
            "Cost Center Controlling",
        ),
        ("account", "group_asset_cip", "Asset & CIP"),
        ("account", "group_budget_avc", "Budget AVC"),
        (
            "account",
            "group_group_consolidation",
            "Group Consolidation",
        ),
    ] {
        let gid: i64 = tx
            .query(
                "INSERT INTO res_groups (name) VALUES (jsonb_build_object('en_US', $1::text)) RETURNING id::int8",
                &[&label],
            )
            .await
            .unwrap()[0]
            .get(0);
        tx.execute(
            "INSERT INTO ir_model_data (module, name, model, res_id, noupdate) \
             VALUES ($1, $2, 'res.groups', $3, true)",
            &[&module, &name, &gid],
        )
        .await
        .unwrap();
    }
}

fn text(value: &str) -> Cell {
    Cell::Str(value.into())
}

fn d(value: &str) -> Decimal {
    value.parse().unwrap()
}

fn rec(id: i64) -> RecId {
    RecId::from_real(id).unwrap()
}

/// A company that rounds taxes per line, the only mode the computation applies.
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
        .set_cell("currency_id", Cell::Id(currency))
        .set_cell("tax_calculation_rounding_method", text("round_per_line"));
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
async fn journal(
    tx: &mut Transaction,
    company: i64,
    code: &str,
    kind: &str,
    default_account: Option<i64>,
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

async fn partner(tx: &mut Transaction, name: &str) -> i64 {
    tx.env()
        .records("res.partner")
        .unwrap()
        .create(tx, vec![RawVals::new().set_cell("name", text(name))])
        .await
        .unwrap()
        .ids()[0]
}

async fn tax_group(tx: &mut Transaction, company: i64, name: &str) -> i64 {
    tx.query(
        "INSERT INTO account_tax_group (name, sequence, company_id) \
         VALUES (jsonb_build_object('en_US', $2::text), 10, $1) RETURNING id::int8",
        &[&company, &name],
    )
    .await
    .unwrap()[0]
        .get(0)
}

/// The columns of a percent tax row.
struct Rate {
    name: &'static str,
    use_: &'static str,
    amount: &'static str,
    included: bool,
    sequence: i32,
    group: i64,
}

/// A percent tax of `company` without repartition lines, written directly (the tax rules read
/// settings the harness does not install). `included` makes its prices tax-included.
async fn tax_row(tx: &mut Transaction, company: i64, rate: &Rate) -> i64 {
    let country: i64 = match tx
        .query("SELECT id::int8 FROM res_country ORDER BY id LIMIT 1", &[])
        .await
        .unwrap()
        .first()
    {
        Some(row) => row.get(0),
        None => tx
            .env()
            .records("res.country")
            .unwrap()
            .create(
                tx,
                vec![
                    RawVals::new()
                        .set_cell("name", text("Testland"))
                        .set_cell("code", text("TL")),
                ],
            )
            .await
            .unwrap()
            .ids()[0],
    };
    let price_include: Option<&str> = rate.included.then_some("tax_included");
    tx.query(
        "INSERT INTO account_tax (name, type_tax_use, amount_type, active, company_id, \
         root_company_id, sequence, amount, include_base_amount, is_base_affected, tax_group_id, \
         country_id, repartition_serial, analytic, price_include_override) \
         VALUES (jsonb_build_object('en_US', $2::text), $3::text, 'percent', true, $1, $1, $8, \
         $4::text::numeric, false, true, $5, $6, 0, false, $7::text) RETURNING id::int8",
        &[
            &company,
            &rate.name,
            &rate.use_,
            &rate.amount,
            &rate.group,
            &country,
            &price_include,
            &rate.sequence,
        ],
    )
    .await
    .unwrap()[0]
        .get(0)
}

/// The repartition lines of `tax` for one document kind (`invoice` or `refund`): the base line
/// and one `tax` line per (factor in percent, account) of `parts`, in that order.
async fn repartition(
    tx: &mut Transaction,
    tax: i64,
    company: i64,
    document: &str,
    parts: &[(&str, i64)],
) {
    tx.query(
        "INSERT INTO account_tax_repartition_line (factor_percent, repartition_type, document_type, \
         account_id, tax_id, company_id, sequence, use_in_tax_closing) VALUES \
         (100, 'base', $3::text, NULL, $1, $2, 1, false)",
        &[&tax, &company, &document],
    )
    .await
    .unwrap();
    for (i, (factor, account)) in parts.iter().enumerate() {
        let sequence = i32::try_from(i).unwrap() + 2;
        tx.query(
            "INSERT INTO account_tax_repartition_line (factor_percent, repartition_type, \
             document_type, account_id, tax_id, company_id, sequence, use_in_tax_closing) VALUES \
             ($4::text::numeric, 'tax', $3::text, $5, $1, $2, $6, true)",
            &[&tax, &company, &document, factor, account, &sequence],
        )
        .await
        .unwrap();
    }
}

/// A tax of `company` with the default repartition: one base line and one +100 % tax line on
/// `account`, for invoices and for refunds. A withholding tax is a percent tax with a negative
/// rate and this repartition.
async fn tax(tx: &mut Transaction, company: i64, rate: Rate, account: i64) -> i64 {
    let id = tax_row(tx, company, &rate).await;
    repartition(tx, id, company, "invoice", &[("100", account)]).await;
    repartition(tx, id, company, "refund", &[("100", account)]).await;
    id
}

/// One company with sale, purchase and general journals, the accounts the withholding cases book
/// on, two partners, and the VAT and withholding taxes of both sides.
struct Books {
    company: i64,
    misc: i64,
    income: i64,
    expense: i64,
    receivable: i64,
    payable: i64,
    bank: i64,
    vat_out: i64,
    vat_in: i64,
    wht_payable: i64,
    wht_prepaid: i64,
    vat_withheld: i64,
    customer: i64,
    vendor: i64,
    sale_vat: i64,
    sale_vat_incl: i64,
    sale_pph23: i64,
    sale_pph23_incl: i64,
    sale_vat_collector: i64,
    sale_final_withholding: i64,
    purchase_vat: i64,
    purchase_vat_incl: i64,
    purchase_pph23: i64,
    purchase_pph23_incl: i64,
}

/// The books, after seeding the groups posting needs.
async fn books(tx: &mut Transaction, name: &str) -> Books {
    seed_security_groups(tx).await;
    let company = company(tx, name).await;
    let income = account(tx, company, "400000", "income").await;
    let expense = account(tx, company, "600000", "expense").await;
    let receivable = account(tx, company, "121000", "asset_receivable").await;
    let payable = account(tx, company, "211000", "liability_payable").await;
    let bank = account(tx, company, "101000", "asset_current").await;
    let vat_out = account(tx, company, "251000", "liability_current").await;
    let vat_in = account(tx, company, "131000", "asset_current").await;
    let wht_payable = account(tx, company, "252000", "liability_current").await;
    let wht_prepaid = account(tx, company, "132000", "asset_prepayments").await;
    let vat_withheld = account(tx, company, "133000", "asset_current").await;
    journal(tx, company, "INV", "sale", Some(income)).await;
    journal(tx, company, "BILL", "purchase", Some(expense)).await;
    let misc = journal(tx, company, "MISC", "general", None).await;
    let customer = partner(tx, "Customer").await;
    let vendor = partner(tx, "Vendor").await;
    let vat = tax_group(tx, company, "VAT").await;
    let wht = tax_group(tx, company, "Withholding").await;
    let rate = |name, use_, amount, included, sequence, group| Rate {
        name,
        use_,
        amount,
        included,
        sequence,
        group,
    };
    let c = company;
    Books {
        company,
        misc,
        income,
        expense,
        receivable,
        payable,
        bank,
        vat_out,
        vat_in,
        wht_payable,
        wht_prepaid,
        vat_withheld,
        customer,
        vendor,
        sale_vat: tax(
            tx,
            c,
            rate("PPN 11%", "sale", "11", false, 24, vat),
            vat_out,
        )
        .await,
        sale_vat_incl: tax(
            tx,
            c,
            rate("PPN 11% included", "sale", "11", true, 27, vat),
            vat_out,
        )
        .await,
        sale_pph23: tax(
            tx,
            c,
            rate("PPh 23 2%", "sale", "-2", false, 12, wht),
            wht_prepaid,
        )
        .await,
        sale_pph23_incl: tax(
            tx,
            c,
            rate("PPh 23 2% included", "sale", "-2", true, 12, wht),
            wht_prepaid,
        )
        .await,
        sale_vat_collector: tax(
            tx,
            c,
            rate("VAT collector 11%", "sale", "-11", false, 26, vat),
            vat_withheld,
        )
        .await,
        sale_final_withholding: tax(
            tx,
            c,
            rate("PPh final 0.5%", "sale", "-0.5", false, 13, wht),
            wht_prepaid,
        )
        .await,
        purchase_vat: tax(
            tx,
            c,
            rate("PPN 11%", "purchase", "11", false, 23, vat),
            vat_in,
        )
        .await,
        purchase_vat_incl: tax(
            tx,
            c,
            rate("PPN 11% included", "purchase", "11", true, 23, vat),
            vat_in,
        )
        .await,
        purchase_pph23: tax(
            tx,
            c,
            rate("PPh 23 2%", "purchase", "-2", false, 12, wht),
            wht_payable,
        )
        .await,
        purchase_pph23_incl: tax(
            tx,
            c,
            rate("PPh 23 2% included", "purchase", "-2", true, 12, wht),
            wht_payable,
        )
        .await,
    }
}

/// One invoice type: its partner and accounts, the price-excluded (withholding, VAT) taxes of its
/// side, and its direction sign (a tax amount is booked as `sign × amount`).
struct Side {
    move_type: &'static str,
    sign: Decimal,
    partner: i64,
    product: i64,
    vat: i64,
    wht: i64,
    term: i64,
    taxes: [i64; 2],
}

fn side(b: &Books, move_type: &'static str) -> Side {
    let (sale, sign) = match move_type {
        "out_invoice" => (true, -1),
        "out_refund" => (true, 1),
        "in_invoice" => (false, 1),
        "in_refund" => (false, -1),
        other => panic!("{other} is not an invoice type"),
    };
    if sale {
        Side {
            move_type,
            sign: Decimal::from(sign),
            partner: b.customer,
            product: b.income,
            vat: b.vat_out,
            wht: b.wht_prepaid,
            term: b.receivable,
            taxes: [b.sale_pph23, b.sale_vat],
        }
    } else {
        Side {
            move_type,
            sign: Decimal::from(sign),
            partner: b.vendor,
            product: b.expense,
            vat: b.vat_in,
            wht: b.wht_payable,
            term: b.payable,
            taxes: [b.purchase_pph23, b.purchase_vat],
        }
    }
}

fn moves(tx: &Transaction, company: i64) -> Records {
    tx.env()
        .with_company(company)
        .unwrap()
        .records("account.move")
        .unwrap()
}

fn product_line(quantity: &str, price: &str, discount: &str, taxes: &[i64]) -> Command {
    Command::create(
        RawVals::new()
            .set_cell("name", text("Consulting"))
            .set_cell("quantity", Cell::Decimal(d(quantity)))
            .set_cell("price_unit", Cell::Decimal(d(price)))
            .set_cell("discount", Cell::Decimal(d(discount)))
            .set_commands("tax_ids", [Command::set(taxes.iter().map(|t| rec(*t)))]),
    )
}

fn invoice(move_type: &str, partner: i64, lines: Vec<Command>) -> RawVals {
    RawVals::new()
        .set_cell("move_type", text(move_type))
        .set_cell("partner_id", Cell::Id(partner))
        .set_cell(
            "invoice_date",
            Cell::Date(Date::parse_odoo("2026-11-16").unwrap()),
        )
        .set_commands("invoice_line_ids", lines)
}

/// A draft invoice of `move_type` with one line of `price` and `taxes`.
async fn create(
    tx: &mut Transaction,
    b: &Books,
    move_type: &str,
    partner: i64,
    price: &str,
    taxes: &[i64],
) -> Records {
    moves(tx, b.company)
        .create(
            tx,
            vec![invoice(
                move_type,
                partner,
                vec![product_line("1", price, "0", taxes)],
            )],
        )
        .await
        .unwrap()
}

async fn decimal(record: &Records, tx: &mut Transaction, field: &str) -> Decimal {
    match record.cell(tx, field).await.unwrap() {
        Cell::Decimal(value) => value,
        other => panic!("{field} is {other:?}"),
    }
}

/// (display type, account, balance) of every journal item of `entry`, sorted.
async fn items(entry: &Records, tx: &mut Transaction) -> Vec<(String, i64, Decimal)> {
    tx.flush().await.unwrap();
    let mut rows: Vec<(String, i64, Decimal)> = tx
        .query(
            "SELECT display_type, account_id::int8, balance::text FROM account_move_line \
             WHERE move_id = $1",
            &[&entry.ids()[0]],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), d(&r.get::<_, String>(2))))
        .collect();
    rows.sort();
    rows
}

fn sorted<T: Ord>(mut rows: Vec<T>) -> Vec<T> {
    rows.sort();
    rows
}

fn item(display_type: &str, account: i64, balance: Decimal) -> (String, i64, Decimal) {
    (display_type.to_owned(), account, balance)
}

/// (tax, account, debit, credit) of every tax line of `entry`, sorted: what the tax report
/// groups by `tax_line_id, account_id` once the entry is posted.
async fn tax_lines(entry: &Records, tx: &mut Transaction) -> Vec<(i64, i64, Decimal, Decimal)> {
    tx.flush().await.unwrap();
    let rows = tx
        .query(
            "SELECT tax_line_id::int8, account_id::int8, debit::text, credit::text \
             FROM account_move_line WHERE move_id = $1 AND display_type = 'tax'",
            &[&entry.ids()[0]],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| {
            (
                r.get(0),
                r.get(1),
                d(&r.get::<_, String>(2)),
                d(&r.get::<_, String>(3)),
            )
        })
        .collect();
    sorted(rows)
}

/// (tax, account, debit, credit) of a tax line of `balance`.
fn tax_line(tax: i64, account: i64, balance: Decimal) -> (i64, i64, Decimal, Decimal) {
    (
        tax,
        account,
        balance.max(Decimal::ZERO),
        (-balance).max(Decimal::ZERO),
    )
}

/// The items of `entries` on `account`.
async fn items_on(tx: &mut Transaction, entries: &[&Records], account: i64) -> Records {
    let ids: Vec<i64> = entries.iter().flat_map(|e| e.ids()).collect();
    let found: Vec<i64> = tx
        .query(
            "SELECT id::int8 FROM account_move_line WHERE move_id = ANY($1) AND account_id = $2 \
             ORDER BY move_id, id",
            &[&ids, &account],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    tx.env()
        .records("account.move.line")
        .unwrap()
        .browse(found)
        .unwrap()
}

async fn string(record: &Records, tx: &mut Transaction, field: &str) -> String {
    match record.cell(tx, field).await.unwrap() {
        Cell::Str(value) => value.to_string(),
        Cell::Null | Cell::Bool(false) => String::new(),
        other => panic!("{field} is {other:?}"),
    }
}

/// Posts `entry` and checks it is posted.
async fn post(entry: &Records, tx: &mut Transaction) {
    entry.call::<(), ()>(tx, "action_post", ()).await.unwrap();
    assert_eq!(string(entry, tx, "state").await, "posted");
}

/// A posted entry of the general journal: `balance` (positive: a debit) on `term_account` for
/// `partner`, the opposite on the bank account.
async fn pay(
    tx: &mut Transaction,
    b: &Books,
    partner: i64,
    term_account: i64,
    balance: Decimal,
) -> Records {
    let term = RawVals::new()
        .set_cell("account_id", Cell::Id(term_account))
        .set_cell("partner_id", Cell::Id(partner))
        .set_cell("balance", Cell::Decimal(balance));
    let bank = RawVals::new()
        .set_cell("account_id", Cell::Id(b.bank))
        .set_cell("balance", Cell::Decimal(-balance));
    let entry = moves(tx, b.company)
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("move_type", text("entry"))
                    .set_cell("journal_id", Cell::Id(b.misc))
                    .set_cell("date", Cell::Date(Date::parse_odoo("2026-11-30").unwrap()))
                    .set_commands(
                        "line_ids",
                        vec![Command::create(term), Command::create(bank)],
                    ),
            ],
        )
        .await
        .unwrap();
    post(&entry, tx).await;
    entry
}

/// Pays `balance` on `term_account` and matches it with the open item of `doc`: the document is
/// paid and both items are fully matched.
async fn settle(
    tx: &mut Transaction,
    b: &Books,
    doc: &Records,
    partner: i64,
    term_account: i64,
    balance: Decimal,
) {
    let payment = pay(tx, b, partner, term_account, balance).await;
    let both = items_on(tx, &[doc, &payment], term_account).await;
    assert_eq!(both.len(), 2);
    both.call::<(), ()>(tx, "reconcile", ()).await.unwrap();
    assert_eq!(decimal(doc, tx, "amount_residual").await, d("0"));
    assert_eq!(string(doc, tx, "payment_state").await, "paid");
    let mut full = None;
    for id in both.ids() {
        let line = tx
            .env()
            .records("account.move.line")
            .unwrap()
            .browse([id])
            .unwrap();
        assert_eq!(decimal(&line, tx, "amount_residual").await, d("0"));
        assert_eq!(line.cell(tx, "reconciled").await.unwrap(), Cell::Bool(true));
        let Cell::Id(f) = line.cell(tx, "full_reconcile_id").await.unwrap() else {
            panic!("a settled item has its settlement");
        };
        assert_eq!(*full.get_or_insert(f), f, "both items share one settlement");
        assert_eq!(string(&line, tx, "matching_number").await, f.to_string());
    }
}

/// Creates an invoice of `side` with `price` and its (withholding, VAT) `taxes` that come to a
/// subtotal of 1000, a 2 % withholding and an 11 % VAT; checks its lines, totals and tax lines,
/// posts it and settles the net 1090.
async fn invoice_for_the_net(
    tx: &mut Transaction,
    b: &Books,
    side: &Side,
    price: &str,
    taxes: [i64; 2],
) {
    let [pph, vat] = taxes;
    let doc = create(tx, b, side.move_type, side.partner, price, &taxes).await;
    let s = side.sign;
    let expected = sorted(vec![
        item("payment_term", side.term, -s * d("1090")),
        item("product", side.product, s * d("1000")),
        item("tax", side.vat, s * d("110")),
        item("tax", side.wht, s * d("-20")),
    ]);
    assert_eq!(items(&doc, tx).await, expected, "{}", side.move_type);
    assert_eq!(decimal(&doc, tx, "amount_untaxed").await, d("1000"));
    // 110 VAT less 20 withheld
    assert_eq!(decimal(&doc, tx, "amount_tax").await, d("90"));
    assert_eq!(decimal(&doc, tx, "amount_total").await, d("1090"));
    assert_eq!(decimal(&doc, tx, "amount_residual").await, d("1090"));
    assert_eq!(string(&doc, tx, "payment_state").await, "not_paid");
    let lines = doc.related(tx, "invoice_line_ids").await.unwrap();
    assert_eq!(decimal(&lines, tx, "price_subtotal").await, d("1000"));
    assert_eq!(decimal(&lines, tx, "price_total").await, d("1090"));
    let by_tax = sorted(vec![
        tax_line(vat, side.vat, s * d("110")),
        tax_line(pph, side.wht, s * d("-20")),
    ]);
    assert_eq!(tax_lines(&doc, tx).await, by_tax);

    post(&doc, tx).await;
    assert_eq!(items(&doc, tx).await, expected);
    // As computed by addons/account_reporting/data/tax_report.xml from these lines: Sales Taxes
    // read 0 - balance and Purchase Taxes the balance, so both show PPN 110, PPh -20, total 90;
    // Net Tax Payable is 90 for the invoice and -90 for the bill.
    assert_eq!(tax_lines(&doc, tx).await, by_tax);
    settle(tx, b, &doc, side.partner, side.term, s * d("1090")).await;
}

#[tokio::test]
async fn vendor_bills_with_vat_and_withholding_post_and_are_paid_for_the_net() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Bills").await;
    // what lets purchase and sale order lines accept a withholding tax
    let taxes = tx
        .env()
        .with_company(b.company)
        .unwrap()
        .records("account.tax")
        .unwrap()
        .browse([b.purchase_pph23, b.purchase_pph23_incl])
        .unwrap();
    assert_eq!(
        taxes.cells(&mut tx, "has_negative_factor").await.unwrap(),
        [Cell::Bool(false), Cell::Bool(false)]
    );
    let bill = side(&b, "in_invoice");
    invoice_for_the_net(&mut tx, &b, &bill, "1000", bill.taxes).await;
    // both included share the divisor 109: 1090 = 1000 - 20 + 110
    let included = [b.purchase_pph23_incl, b.purchase_vat_incl];
    invoice_for_the_net(&mut tx, &b, &bill, "1090", included).await;

    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn customer_invoices_with_vat_and_withholding_post_and_are_paid_for_the_net() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Invoices").await;
    let inv = side(&b, "out_invoice");
    invoice_for_the_net(&mut tx, &b, &inv, "1000", inv.taxes).await;
    let included = [b.sale_pph23_incl, b.sale_vat_incl];
    invoice_for_the_net(&mut tx, &b, &inv, "1090", included).await;

    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_vat_collector_withholding_cancels_the_vat_of_an_invoice() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Collector").await;
    let expected = sorted(vec![
        item("payment_term", b.receivable, d("1000")),
        item("product", b.income, d("-1000")),
        item("tax", b.vat_out, d("-110")),
        item("tax", b.vat_withheld, d("110")),
    ]);
    // excluded: VAT 110 and -110 withheld on 1000; included VAT: 1110 * 11 / 111 = 110, and the
    // excluded withholding is taken on the 1000 left
    for (price, taxes) in [
        ("1000", [b.sale_vat, b.sale_vat_collector]),
        ("1110", [b.sale_vat_collector, b.sale_vat_incl]),
    ] {
        let inv = create(&mut tx, &b, "out_invoice", b.customer, price, &taxes).await;
        assert_eq!(items(&inv, &mut tx).await, expected, "price {price}");
        assert_eq!(decimal(&inv, &mut tx, "amount_untaxed").await, d("1000"));
        assert_eq!(decimal(&inv, &mut tx, "amount_tax").await, d("0"));
        assert_eq!(decimal(&inv, &mut tx, "amount_total").await, d("1000"));
        let lines = inv.related(&mut tx, "invoice_line_ids").await.unwrap();
        assert_eq!(decimal(&lines, &mut tx, "price_total").await, d("1000"));
    }

    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_withholding_tax_alone_leaves_less_to_pay_than_the_subtotal() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Alone").await;

    let bill = create(
        &mut tx,
        &b,
        "in_invoice",
        b.vendor,
        "1000",
        &[b.purchase_pph23],
    )
    .await;
    assert_eq!(
        items(&bill, &mut tx).await,
        sorted(vec![
            item("payment_term", b.payable, d("-980")),
            item("product", b.expense, d("1000")),
            item("tax", b.wht_payable, d("-20")),
        ])
    );
    assert_eq!(decimal(&bill, &mut tx, "amount_untaxed").await, d("1000"));
    assert_eq!(decimal(&bill, &mut tx, "amount_tax").await, d("-20"));
    assert_eq!(decimal(&bill, &mut tx, "amount_total").await, d("980"));
    // a negative tax amount is not a negative total: the bill posts
    post(&bill, &mut tx).await;

    // 1000 * -2 / 98 = -20.41 withheld, so the subtotal is 1020.41
    let taxes = [b.purchase_pph23_incl];
    let bill = create(&mut tx, &b, "in_invoice", b.vendor, "1000", &taxes).await;
    assert_eq!(
        items(&bill, &mut tx).await,
        sorted(vec![
            item("payment_term", b.payable, d("-1000")),
            item("product", b.expense, d("1020.41")),
            item("tax", b.wht_payable, d("-20.41")),
        ])
    );
    assert_eq!(
        decimal(&bill, &mut tx, "amount_untaxed").await,
        d("1020.41")
    );
    assert_eq!(decimal(&bill, &mut tx, "amount_tax").await, d("-20.41"));
    assert_eq!(decimal(&bill, &mut tx, "amount_total").await, d("1000"));

    let taxes = [b.sale_final_withholding];
    let inv = create(&mut tx, &b, "out_invoice", b.customer, "1000", &taxes).await;
    assert_eq!(
        items(&inv, &mut tx).await,
        sorted(vec![
            item("payment_term", b.receivable, d("995")),
            item("product", b.income, d("-1000")),
            item("tax", b.wht_prepaid, d("5")),
        ])
    );
    assert_eq!(decimal(&inv, &mut tx, "amount_untaxed").await, d("1000"));
    assert_eq!(decimal(&inv, &mut tx, "amount_tax").await, d("-5"));
    assert_eq!(decimal(&inv, &mut tx, "amount_total").await, d("995"));

    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn withholding_lines_take_the_side_opposite_to_the_vat_on_every_document_type() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Sides").await;
    for move_type in ["out_invoice", "out_refund", "in_invoice", "in_refund"] {
        let side = side(&b, move_type);
        let s = side.sign;
        let entry = create(&mut tx, &b, move_type, side.partner, "1000", &side.taxes).await;
        let expected = sorted(vec![
            item("product", side.product, s * d("1000")),
            item("tax", side.vat, s * d("110")),
            item("tax", side.wht, s * d("-20")),
            item("payment_term", side.term, -s * d("1090")),
        ]);
        assert_eq!(items(&entry, &mut tx).await, expected, "{move_type}");
        assert_eq!(
            decimal(&entry, &mut tx, "amount_total").await,
            d("1090"),
            "{move_type}"
        );
    }

    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn withholding_and_vat_lines_are_rounded_per_line() {
    let h = harness().await;
    let mut tx = h.begin().await.unwrap();
    let b = books(&mut tx, "Rounding").await;
    let company = tx
        .env()
        .records("res.company")
        .unwrap()
        .browse([b.company])
        .unwrap();
    assert_eq!(
        string(&company, &mut tx, "tax_calculation_rounding_method").await,
        "round_per_line"
    );
    let taxes = [b.purchase_pph23, b.purchase_vat];
    let bill = moves(&tx, b.company)
        .create(
            &mut tx,
            vec![invoice(
                "in_invoice",
                b.vendor,
                vec![
                    product_line("1", "333.33", "0", &taxes),
                    product_line("1", "333.33", "0", &taxes),
                    product_line("1", "333.33", "0", &taxes),
                ],
            )],
        )
        .await
        .unwrap();
    // per line: VAT 36.6663 -> 36.67 and withholding -6.6666 -> -6.67, three times; rounding
    // globally would give 110.00 and -20.00 for the same total
    assert_eq!(
        items(&bill, &mut tx).await,
        sorted(vec![
            item("payment_term", b.payable, d("-1089.99")),
            item("product", b.expense, d("333.33")),
            item("product", b.expense, d("333.33")),
            item("product", b.expense, d("333.33")),
            item("tax", b.vat_in, d("110.01")),
            item("tax", b.wht_payable, d("-20.01")),
        ])
    );
    let lines = bill.related(&mut tx, "invoice_line_ids").await.unwrap();
    assert_eq!(lines.len(), 3);
    for total in lines.cells(&mut tx, "price_total").await.unwrap() {
        assert_eq!(total, Cell::Decimal(d("363.33")));
    }
    assert_eq!(decimal(&bill, &mut tx, "amount_untaxed").await, d("999.99"));
    assert_eq!(decimal(&bill, &mut tx, "amount_tax").await, d("90.00"));
    assert_eq!(decimal(&bill, &mut tx, "amount_total").await, d("1089.99"));

    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}
