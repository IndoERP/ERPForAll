// SPDX-License-Identifier: MIT OR Apache-2.0
//! Order-level advances go through native drafts, posting, refunds and cancellation.

use super::*;

async fn request(
    tx: &mut Transaction,
    company: i64,
    order: &Records,
    sale: bool,
    method: &str,
    amount: i64,
) -> Records {
    let (model, link, choice) = if sale {
        (
            "sale.advance.payment.inv",
            "sale_order_id",
            "advance_payment_method",
        )
    } else {
        ("purchase.deposit", "order_id", "method")
    };
    let field = if method == "percentage" {
        "amount"
    } else {
        "fixed_amount"
    };
    let id = create(
        tx,
        company,
        model,
        RawVals::new()
            .set_cell(link, Cell::Id(order.ids()[0]))
            .set_cell(choice, text(method))
            .set_cell(field, Cell::Decimal(Decimal::from(amount))),
    )
    .await;
    env_of(tx, company)
        .records(model)
        .unwrap()
        .browse([id])
        .unwrap()
}

/// A 10% tax on `account`, which its own journal items use.
async fn vat(tx: &mut Transaction, company: i64, sale: bool, account: i64) -> i64 {
    let group = create(
        tx,
        company,
        "account.tax.group",
        RawVals::new().set_cell("name", text("Advance tax")),
    )
    .await;
    let country = xmlid(tx, "base", "id").await;
    let tax = create(
        tx,
        company,
        "account.tax",
        RawVals::new()
            .set_cell("name", text("Advance tax 10%"))
            .set_cell("amount_type", text("percent"))
            .set_cell("amount", Cell::Decimal(Decimal::TEN))
            .set_cell("type_tax_use", text(if sale { "sale" } else { "purchase" }))
            .set_cell("company_id", Cell::Id(company))
            .set_cell("country_id", Cell::Id(country))
            .set_cell("tax_group_id", Cell::Id(group)),
    )
    .await;
    tx.execute(
        "UPDATE account_tax_repartition_line SET account_id=$1
         WHERE tax_id=$2 AND repartition_type='tax'",
        &[&account, &tax],
    )
    .await
    .unwrap();
    tx.invalidate_model("account.tax.repartition.line", None)
        .await
        .unwrap();
    tax
}

/// The company account that customer deposits or vendor advances are booked on.
async fn advance_account(tx: &mut Transaction, company: i64, sale: bool) -> i64 {
    let rows = tx
        .query(
            "SELECT CASE WHEN $2 THEN customer_deposit_account_id ELSE vendor_advance_account_id END
             FROM res_company WHERE id=$1",
            &[&company, &sale],
        )
        .await
        .unwrap();
    rows[0].get(0)
}

/// A confirmed order with one line per (product, quantity, price, tax).
async fn order_of(
    f: &Fixture,
    tx: &mut Transaction,
    sale: bool,
    details: RawVals,
    lines: &[(i64, i64, i64, Option<i64>)],
) -> Records {
    let (model, partner, quantity, confirm) = if sale {
        (
            "sale.order",
            f.customer,
            "product_uom_qty",
            "action_confirm",
        )
    } else {
        ("purchase.order", f.vendor, "product_qty", "button_confirm")
    };
    let lines = lines.iter().map(|(product, units, price, tax)| {
        Command::create(
            RawVals::new()
                .set_cell("product_id", Cell::Id(*product))
                .set_cell("name", text("Ordered item"))
                .set_cell(quantity, Cell::Decimal(Decimal::from(*units)))
                .set_cell("price_unit", Cell::Decimal(Decimal::from(*price)))
                .set_commands("tax_ids", [Command::set(tax.iter().map(|tax| id(*tax)))]),
        )
    });
    let order = create(
        tx,
        f.company,
        model,
        details
            .set_cell("partner_id", Cell::Id(partner))
            .set_cell("company_id", Cell::Id(f.company))
            .set_commands("order_line", lines),
    )
    .await;
    let order = env_of(tx, f.company)
        .records(model)
        .unwrap()
        .browse([order])
        .unwrap();
    order.call::<(), ()>(tx, confirm, ()).await.unwrap();
    order
}

/// A posted advance of `order`, as a percentage or a fixed amount.
async fn advance(
    f: &Fixture,
    tx: &mut Transaction,
    order: &Records,
    sale: bool,
    method: &str,
    value: i64,
) -> Records {
    let wizard = request(tx, f.company, order, sale, method, value).await;
    let action = wizard.call(tx, create_method(sale), ()).await.unwrap();
    let document = opened(&env_of(tx, f.company), action, "account.move");
    document
        .call::<(), ()>(tx, "action_post", ())
        .await
        .unwrap();
    document
}

fn create_method(sale: bool) -> &'static str {
    if sale {
        "action_create_invoices"
    } else {
        "action_create_bill"
    }
}

/// The draft invoice or bill for everything left on `order`, with the default deduction or an
/// entered one.
async fn regular(
    f: &Fixture,
    tx: &mut Transaction,
    order: &Records,
    sale: bool,
    deduction: Option<Decimal>,
) -> erp_sdk::Result<Records> {
    let action: Value = if let Some(value) = deduction {
        let method = if sale { "delivered" } else { "regular" };
        let wizard = request(tx, f.company, order, sale, method, 0).await;
        wizard
            .write(
                tx,
                RawVals::new()
                    .set_cell("override_deduction", Cell::Bool(true))
                    .set_cell("deduction", Cell::Decimal(value)),
            )
            .await
            .unwrap();
        tx.savepoint(async |tx| wizard.call(tx, create_method(sale), ()).await)
            .await?
    } else if sale {
        order.call(tx, "action_create_draft_invoice", ()).await?
    } else {
        order.call(tx, "action_bill_remaining", ()).await?
    };
    Ok(opened(&env_of(tx, f.company), action, "account.move"))
}

/// The items of a draft for goods with (`taxed`) or without a tax.
async fn goods(tx: &mut Transaction, document: &Records, taxed: bool) -> Records {
    tx.flush().await.unwrap();
    let rows = tx
        .query(
            "SELECT l.id FROM account_move_line l
             WHERE l.move_id=$1 AND l.display_type='product' AND l.price_total>0
               AND $2=EXISTS (SELECT 1 FROM account_move_line_account_tax_rel r
                              WHERE r.account_move_line_id=l.id)",
            &[&document.ids()[0], &taxed],
        )
        .await
        .unwrap();
    document
        .env()
        .records("account.move.line")
        .unwrap()
        .browse(rows.iter().map(|row| row.get::<_, i64>(0)))
        .unwrap()
}

/// Change the items of a draft on its form.
async fn change(
    tx: &mut Transaction,
    document: &Records,
    commands: impl IntoIterator<Item = Command>,
) {
    document
        .write(
            tx,
            RawVals::new().set_commands("invoice_line_ids", commands),
        )
        .await
        .unwrap();
}

async fn remove_goods(tx: &mut Transaction, document: &Records, taxed: bool) {
    let items = goods(tx, document, taxed).await.ids();
    assert!(!items.is_empty());
    change(
        tx,
        document,
        items.into_iter().map(|i| Command::delete(id(i))),
    )
    .await;
}

/// What `document` deducts from the advance with a tax and from the one without, with its tax and
/// its total.
async fn deducted(tx: &mut Transaction, document: &Records) -> [Decimal; 4] {
    tx.flush().await.unwrap();
    let rows = tx
        .query(
            "SELECT COALESCE(-SUM(l.price_total) FILTER (WHERE l.price_total<0 AND t.taxed),0),
                    COALESCE(-SUM(l.price_total) FILTER (WHERE l.price_total<0 AND NOT t.taxed),0),
                    m.amount_tax, m.amount_total
             FROM account_move m JOIN account_move_line l ON l.move_id=m.id
             CROSS JOIN LATERAL (SELECT EXISTS (
                SELECT 1 FROM account_move_line_account_tax_rel r
                WHERE r.account_move_line_id=l.id) AS taxed) t
             WHERE m.id=$1 GROUP BY m.id, m.amount_tax, m.amount_total",
            &[&document.ids()[0]],
        )
        .await
        .unwrap();
    [0, 1, 2, 3].map(|column| rows[0].get::<_, Decimal>(column).normalize())
}

fn dec(value: &str) -> Decimal {
    value.parse().unwrap()
}

async fn amount(tx: &mut Transaction, rec: &Records, field: &str, expected: i64) {
    assert_eq!(
        rec.cell(tx, field).await.unwrap(),
        Cell::Decimal(Decimal::from(expected)),
        "{field}"
    );
}

#[test]
fn cancelled_advance_cannot_be_restored_after_its_limit_is_reused() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let env = env_of(&tx, f.company);
        for sale in [true, false] {
            let (order, method, total) = if sale {
                (
                    confirmed_sale(&mut tx, f.company, f.customer, f.seller, f.desk).await,
                    "action_create_invoices",
                    200,
                )
            } else {
                (
                    confirmed_purchase(&f, &mut tx, RawVals::new()).await,
                    "action_create_bill",
                    120,
                )
            };
            let first = request(&mut tx, f.company, &order, sale, "percentage", 100).await;
            let old = opened(
                &env,
                first.call(&mut tx, method, ()).await.unwrap(),
                "account.move",
            );
            // Simulate a saved draft edit without changing the order's authorization.
            let edited = tx
                .savepoint(async |tx| {
                    tx.execute(
                        "UPDATE account_move_line SET price_total=1 WHERE move_id=$1 AND display_type='product'",
                        &[&old.ids()[0]],
                    ).await?;
                    let extra = request(tx, f.company, &order, sale, "fixed", 10).await;
                    extra.call::<(), Value>(tx, method, ()).await
                })
                .await
                .unwrap_err();
            assert!(edited.message().contains("edited advance"), "{edited}");
            old.call::<(), ()>(&mut tx, "button_cancel", ())
                .await
                .unwrap();
            let next = request(&mut tx, f.company, &order, sale, "percentage", 100).await;
            let current = opened(
                &env,
                next.call(&mut tx, method, ()).await.unwrap(),
                "account.move",
            );
            let error = old
                .call::<(), ()>(&mut tx, "button_draft", ())
                .await
                .unwrap_err();
            assert!(error.message().contains("released its order limit"));
            current
                .call::<(), ()>(&mut tx, "action_post", ())
                .await
                .unwrap();
            amount(&mut tx, &order, "advance_invoiced", total).await;
            assert_eq!(old.cell(&mut tx, "state").await.unwrap(), text("cancel"));
        }
        tx.rollback().await.unwrap();
    });
}

#[test]
fn foreign_vendor_advance_clears_at_its_original_value_when_the_rate_changes() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let env = env_of(&tx, f.company);
        let company = env
            .records("res.company")
            .unwrap()
            .browse([f.company])
            .unwrap();
        let home = company
            .related(&mut tx, "currency_id")
            .await
            .unwrap()
            .int()
            .unwrap();
        let eur = xmlid(&mut tx, "base", "EUR").await;
        let foreign = if home == eur {
            xmlid(&mut tx, "base", "USD").await
        } else {
            eur
        };
        let today = erp_addon_base::company_calendar::business_date(&mut tx, f.company)
            .await
            .unwrap();
        // Ledger conversion uses the last spot rate strictly before each entry date.
        let yesterday = erp_fields::Date::from_days(today.days() - 1);
        let tomorrow = erp_fields::Date::from_days(today.days() + 1);
        env.records("res.currency")
            .unwrap()
            .browse([foreign])
            .unwrap()
            .write(&mut tx, RawVals::new().set_cell("active", Cell::Bool(true)))
            .await
            .unwrap();
        for (currency, day, rate) in [
            (home, yesterday, 1),
            (foreign, yesterday, 2),
            (foreign, today, 3),
        ] {
            create(
                &mut tx,
                f.company,
                "res.currency.rate",
                RawVals::new()
                    .set_cell("name", Cell::Date(day))
                    .set_cell("rate", Cell::Decimal(Decimal::from(rate)))
                    .set_cell("currency_id", Cell::Id(currency))
                    .set_cell("company_id", Cell::Id(f.company)),
            )
            .await;
        }
        let order = confirmed_purchase(
            &f,
            &mut tx,
            RawVals::new().set_cell("currency_id", Cell::Id(foreign)),
        )
        .await;
        let wizard = request(&mut tx, f.company, &order, false, "fixed", 30).await;
        let advance = opened(
            &env,
            wizard
                .call(&mut tx, "action_create_bill", ())
                .await
                .unwrap(),
            "account.move",
        );
        advance
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        let bill = opened(
            &env,
            order
                .call(&mut tx, "action_create_vendor_bill", ())
                .await
                .unwrap(),
            "account.move",
        );
        bill.write(
            &mut tx,
            RawVals::new()
                .set_cell("date", Cell::Date(tomorrow))
                .set_cell("invoice_date", Cell::Date(tomorrow)),
        )
        .await
        .unwrap();
        bill.call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        assert_eq!(
            bill.cell(&mut tx, "currency_id").await.unwrap(),
            Cell::Id(foreign)
        );
        amount(&mut tx, &bill, "amount_total", 90).await;
        let amounts = tx
            .query(
                "SELECT sum(l.balance) FILTER (WHERE l.account_id=c.vendor_advance_account_id),
                count(*) FILTER (WHERE l.display_type='advance_exchange'),
                sum(l.balance) FILTER (WHERE l.display_type='advance_exchange')
                FROM account_move_line l JOIN res_company c ON c.id=l.company_id
                WHERE l.move_id IN ($1,$2)",
                &[&advance.ids()[0], &bill.ids()[0]],
            )
            .await
            .unwrap();
        assert_eq!(amounts[0].get::<_, Decimal>(0), Decimal::ZERO);
        assert_eq!(amounts[0].get::<_, i64>(1), 2);
        assert_eq!(amounts[0].get::<_, Decimal>(2), Decimal::ZERO);
        tx.rollback().await.unwrap();
    });
}

#[test]
fn customer_deposits_are_liabilities_and_credit_notes_reduce_available_amounts() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let env = env_of(&tx, f.company);
        let order = confirmed_sale(&mut tx, f.company, f.customer, f.seller, f.desk).await;
        let method = "action_create_invoices";
        let first = request(&mut tx, f.company, &order, true, "percentage", 30).await;
        let invoice = opened(
            &env,
            first.call(&mut tx, method, ()).await.unwrap(),
            "account.move",
        );
        assert!(first.call::<(), Value>(&mut tx, method, ()).await.is_err());
        amount(&mut tx, &invoice, "amount_total", 60).await;
        invoice
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        let rows = tx
            .query(
                "SELECT i.balance FROM account_move_line i JOIN res_company c ON c.id=i.company_id
             WHERE i.move_id=$1 AND i.account_id=c.customer_deposit_account_id
               AND i.product_id IS NULL AND i.display_type='product'",
                &[&invoice.ids()[0]],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].try_get::<_, Decimal>(0).unwrap(),
            Decimal::from(-60)
        );
        let second = request(&mut tx, f.company, &order, true, "fixed", 50).await;
        let second = opened(
            &env,
            second.call(&mut tx, method, ()).await.unwrap(),
            "account.move",
        );
        second
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        amount(&mut tx, &order, "advance_open", 110).await;
        let excess = request(&mut tx, f.company, &order, true, "fixed", 91).await;
        assert!(excess.call::<(), Value>(&mut tx, method, ()).await.is_err());
        let reverse: Value = second.call(&mut tx, "action_reverse", ()).await.unwrap();
        let credit = opened(&env, reverse, "account.move");
        credit
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        amount(&mut tx, &order, "advance_open", 60).await;
        let regular: Value = order
            .call(&mut tx, "action_create_draft_invoice", ())
            .await
            .unwrap();
        let final_invoice = opened(&env, regular, "account.move");
        amount(&mut tx, &final_invoice, "amount_total", 140).await;
        final_invoice
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        amount(&mut tx, &order, "advance_deducted", 60).await;
        amount(&mut tx, &order, "advance_open", 0).await;
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}

#[test]
fn deposits_do_not_bill_goods_and_the_final_bill_applies_only_the_open_total() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let env = env_of(&tx, f.company);
        let order = confirmed_purchase(&f, &mut tx, RawVals::new()).await;
        for (method, input, gross) in [("percentage", 30, 36), ("fixed", 10, 10)] {
            let wizard = request(&mut tx, f.company, &order, false, method, input).await;
            let action: Value = wizard
                .call(&mut tx, "action_create_bill", ())
                .await
                .unwrap();
            let bill = opened(&env, action, "account.move");
            assert!(
                wizard
                    .call::<(), Value>(&mut tx, "action_create_bill", ())
                    .await
                    .is_err()
            );
            amount(&mut tx, &bill, "amount_total", gross).await;
            bill.call::<(), ()>(&mut tx, "action_post", ())
                .await
                .unwrap();
            let rows = tx.query(
                "SELECT i.balance FROM account_move_line i JOIN res_company c ON c.id=i.company_id
                 WHERE i.move_id=$1 AND i.account_id=c.vendor_advance_account_id
                   AND i.product_id IS NULL AND i.display_type='product'
                   AND NOT EXISTS (SELECT 1 FROM purchase_direct_bill_line k WHERE k.bill_line_id=i.id)",
                &[&bill.ids()[0]],
            ).await.unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(
                rows[0].try_get::<_, Decimal>(0).unwrap(),
                Decimal::from(gross)
            );
        }
        amount(&mut tx, &order, "advance_invoiced", 46).await;
        let lines = order.related(&mut tx, "order_line").await.unwrap();
        amount(&mut tx, &lines, "qty_to_invoice", 3).await;
        let excess = request(&mut tx, f.company, &order, false, "fixed", 75).await;
        assert!(
            excess
                .call::<(), Value>(&mut tx, "action_create_bill", ())
                .await
                .is_err()
        );
        let action: Value = order
            .call(&mut tx, "action_create_vendor_bill", ())
            .await
            .unwrap();
        let bill = opened(&env, action, "account.move");
        amount(&mut tx, &bill, "amount_total", 74).await;
        bill.call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        amount(&mut tx, &lines, "qty_to_invoice", 0).await;
        amount(&mut tx, &order, "advance_deducted", 46).await;
        amount(&mut tx, &order, "advance_open", 0).await;
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}

#[test]
fn cancellation_needs_a_disposition_and_creates_a_linked_vendor_credit() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let env = env_of(&tx, f.company);
        let order = confirmed_purchase(&f, &mut tx, RawVals::new()).await;
        let wizard = request(&mut tx, f.company, &order, false, "fixed", 50).await;
        let action: Value = wizard
            .call(&mut tx, "action_create_bill", ())
            .await
            .unwrap();
        let advance = opened(&env, action, "account.move");
        advance
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        assert!(
            order
                .call::<(), ()>(&mut tx, "button_cancel", ())
                .await
                .is_err()
        );
        order
            .with_context([("advance_disposition", Value::str("refund"))])
            .call::<(), ()>(&mut tx, "button_cancel", ())
            .await
            .unwrap();
        let rows = tx
            .query(
                "SELECT m.id FROM purchase_deposit_item k JOIN account_move m ON m.id=k.bill_id
             WHERE k.order_id=$1 AND m.move_type='in_refund' AND m.state='draft'",
                &[&order.ids()[0]],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let credit = env
            .records("account.move")
            .unwrap()
            .browse([rows[0].try_get::<_, i64>(0).unwrap()])
            .unwrap();
        amount(&mut tx, &credit, "amount_total", 50).await;
        credit
            .call::<(), ()>(&mut tx, "action_post", ())
            .await
            .unwrap();
        amount(&mut tx, &order, "advance_open", 0).await;
        tx.rollback().await.unwrap();
        drop(tx);
        f.db.cleanup().await.unwrap();
    });
}

#[test]
fn an_advance_covers_only_goods_with_its_own_taxes() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        for (sale, item) in [(true, f.desk), (false, f.service)] {
            let account = advance_account(&mut tx, f.company, sale).await;
            let tax = vat(&mut tx, f.company, sale, account).await;
            let lines = [(item, 1, 30, Some(tax)), (item, 1, 30, None)];
            let order = order_of(&f, &mut tx, sale, RawVals::new(), &lines).await;
            advance(&f, &mut tx, &order, sale, "percentage", 100).await;
            let taxed = regular(&f, &mut tx, &order, sale, Some(Decimal::ZERO))
                .await
                .unwrap();
            remove_goods(&mut tx, &taxed, false).await;
            let exempt = regular(&f, &mut tx, &order, sale, None).await.unwrap();
            assert_eq!(
                deducted(&mut tx, &exempt).await,
                ["0", "30", "0", "0"].map(dec),
                "goods without a tax take nothing of the advance with a tax"
            );
            // the taxed goods get their own part when they are billed again
            taxed
                .call::<(), ()>(&mut tx, "button_cancel", ())
                .await
                .unwrap();
            let last = regular(&f, &mut tx, &order, sale, None).await.unwrap();
            assert_eq!(
                deducted(&mut tx, &last).await,
                ["33", "0", "0", "0"].map(dec)
            );
            for document in [&exempt, &last] {
                document
                    .call::<(), ()>(&mut tx, "action_post", ())
                    .await
                    .unwrap();
            }
            amount(&mut tx, &order, "advance_open", 0).await;
        }
        tx.rollback().await.unwrap();
    });
}

#[test]
fn partial_documents_deduct_each_tax_combination_until_the_advance_is_used_up() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let account = advance_account(&mut tx, f.company, true).await;
        let tax = vat(&mut tx, f.company, true, account).await;
        let unit = xmlid(&mut tx, "uom", "product_uom_unit").await;
        let item = create(
            &mut tx,
            f.company,
            "product.product",
            RawVals::new()
                .set_cell("name", text("Delivered work"))
                .set_cell("type", text("service"))
                .set_cell("invoice_policy", text("delivery"))
                .set_cell("uom_id", Cell::Id(unit)),
        )
        .await;
        let lines = [(item, 3, 50, Some(tax)), (item, 2, 30, None)];
        let order = order_of(&f, &mut tx, true, RawVals::new(), &lines).await;
        // 50% of 165 with tax and of 60 without
        advance(&f, &mut tx, &order, true, "percentage", 50).await;
        let lines = order.related(&mut tx, "order_line").await.unwrap();
        let ids: Vec<i64> = lines.ids().into_iter().take(2).collect();
        for (delivered, expected) in [
            // a third of the taxed goods, all of the others
            ([1, 2], ["27.5", "30", "2.5", "57.5"]),
            ([3, 2], ["55", "0", "5", "55"]),
        ] {
            for (line, units) in ids.iter().zip(delivered) {
                lines
                    .browse([*line])
                    .unwrap()
                    .write(
                        &mut tx,
                        RawVals::new().set_cell("qty_delivered", Cell::Decimal(units.into())),
                    )
                    .await
                    .unwrap();
            }
            let invoice = regular(&f, &mut tx, &order, true, None).await.unwrap();
            assert_eq!(deducted(&mut tx, &invoice).await, expected.map(dec));
            invoice
                .call::<(), ()>(&mut tx, "action_post", ())
                .await
                .unwrap();
        }
        amount(&mut tx, &order, "advance_open", 0).await;
        tx.rollback().await.unwrap();
    });
}

#[test]
fn an_advance_without_goods_left_to_bill_needs_a_decision() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        for (sale, item) in [(true, f.desk), (false, f.service)] {
            let account = advance_account(&mut tx, f.company, sale).await;
            let tax = vat(&mut tx, f.company, sale, account).await;
            let lines = [(item, 1, 30, Some(tax)), (item, 1, 30, None)];
            let order = order_of(&f, &mut tx, sale, RawVals::new(), &lines).await;
            // 20.95 with tax and 19.05 without
            advance(&f, &mut tx, &order, sale, "fixed", 40).await;
            let taxed = regular(&f, &mut tx, &order, sale, Some(Decimal::ZERO))
                .await
                .unwrap();
            remove_goods(&mut tx, &taxed, false).await;
            let error = regular(&f, &mut tx, &order, sale, None).await.unwrap_err();
            for part in [
                "20.95",
                "Credit that advance",
                "Change proportional deduction",
            ] {
                assert!(error.message().contains(part), "{error}");
            }
            let error = regular(&f, &mut tx, &order, sale, Some(dec("30.01")))
                .await
                .unwrap_err();
            assert!(error.message().contains("between 0 and 30,"), "{error}");
            // the way out: the entered amount uses the goods' own advance first
            let exempt = regular(&f, &mut tx, &order, sale, Some(dec("25")))
                .await
                .unwrap();
            let [with_tax, without_tax, _, total] = deducted(&mut tx, &exempt).await;
            assert_eq!(
                [with_tax, without_tax, total],
                ["5.95", "19.05", "5"].map(dec)
            );
            // while goods with the tax are left to bill, their advance waits for them
            for document in [&taxed, &exempt] {
                document
                    .call::<(), ()>(&mut tx, "button_cancel", ())
                    .await
                    .unwrap();
            }
        }
        tx.rollback().await.unwrap();
    });
}

#[test]
fn an_entered_deduction_leaves_the_advance_of_goods_still_to_bill() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        let account = advance_account(&mut tx, f.company, true).await;
        let tax = vat(&mut tx, f.company, true, account).await;
        let unit = xmlid(&mut tx, "uom", "product_uom_unit").await;
        let later = create(
            &mut tx,
            f.company,
            "product.product",
            RawVals::new()
                .set_cell("name", text("Work to deliver later"))
                .set_cell("type", text("service"))
                .set_cell("invoice_policy", text("delivery"))
                .set_cell("uom_id", Cell::Id(unit)),
        )
        .await;
        let lines = [
            (later, 1, 30, Some(tax)),
            (f.desk, 1, 30, None),
            (f.desk, 1, 60, None),
        ];
        let order = order_of(&f, &mut tx, true, RawVals::new(), &lines).await;
        // 11 with tax and 30 without
        advance(&f, &mut tx, &order, true, "fixed", 41).await;
        let error = regular(&f, &mut tx, &order, true, Some(dec("35")))
            .await
            .unwrap_err();
        assert!(error.message().contains("between 0 and 30,"), "{error}");
        assert!(
            regular(&f, &mut tx, &order, true, Some(dec("-1")))
                .await
                .is_err()
        );
        let invoice = regular(&f, &mut tx, &order, true, Some(dec("12.5")))
            .await
            .unwrap();
        assert_eq!(
            deducted(&mut tx, &invoice).await,
            ["0", "12.5", "0", "77.5"].map(dec)
        );
        invoice
            .call::<(), ()>(&mut tx, "button_cancel", ())
            .await
            .unwrap();
        // everything is delivered: an entered amount uses both parts by what they can cover
        let line = order.related(&mut tx, "order_line").await.unwrap().ids()[0];
        env_of(&tx, f.company)
            .records("sale.order.line")
            .unwrap()
            .browse([line])
            .unwrap()
            .write(
                &mut tx,
                RawVals::new().set_cell("qty_delivered", Cell::Decimal(Decimal::ONE)),
            )
            .await
            .unwrap();
        let invoice = regular(&f, &mut tx, &order, true, Some(dec("20.5")))
            .await
            .unwrap();
        assert_eq!(
            deducted(&mut tx, &invoice).await,
            ["5.5", "15", "2.5", "102.5"].map(dec)
        );
        tx.rollback().await.unwrap();
    });
}

#[test]
fn a_tax_removed_from_an_earlier_draft_leaves_no_rest_of_the_advance() {
    run(async {
        let f = setup().await;
        let mut tx = f.installed.begin(SUPERUSER_ID).await.unwrap();
        for (sale, item) in [(true, f.desk), (false, f.service)] {
            let account = advance_account(&mut tx, f.company, sale).await;
            let tax = vat(&mut tx, f.company, sale, account).await;
            let lines = [
                (item, 1, 30, Some(tax)),
                (item, 1, 40, Some(tax)),
                (item, 1, 30, None),
            ];
            let order = order_of(&f, &mut tx, sale, RawVals::new(), &lines).await;
            // 43.18 with tax and 16.82 without
            advance(&f, &mut tx, &order, sale, "fixed", 60).await;
            let first = regular(&f, &mut tx, &order, sale, Some(Decimal::ZERO))
                .await
                .unwrap();
            remove_goods(&mut tx, &first, false).await;
            let items = goods(&mut tx, &first, true).await.ids();
            let untaxed = RawVals::new().set_commands("tax_ids", [Command::set([])]);
            change(
                &mut tx,
                &first,
                [
                    Command::update(id(items[0]), untaxed),
                    Command::delete(id(items[1])),
                ],
            )
            .await;
            let last = regular(&f, &mut tx, &order, sale, None).await.unwrap();
            // the untaxed 30 of the first document count as the 33 of its order line
            let [with_tax, without_tax, _, total] = deducted(&mut tx, &last).await;
            assert_eq!(
                [with_tax, without_tax, total],
                ["43.18", "16.82", "14"].map(dec)
            );
        }
        tx.rollback().await.unwrap();
    });
}
