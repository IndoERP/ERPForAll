// SPDX-License-Identifier: MIT OR Apache-2.0
//! Discount, coupon and hand-typed lines of a quotation: their price, their taxes, their currency
//! and their way onto the invoice.

use erp_fields::Decimal;

use super::prices::{company_country, dec, foreign_pricelist, tax};
use super::*;

const DISCOUNTS: &str = "sale.group_discount_per_so_line";

async fn create(tx: &mut Transaction, model: &str, vals: RawVals) -> Records {
    let company = xmlid(tx, "base", "main_company").await;
    tx.env()
        .with_company(company)
        .unwrap()
        .records(model)
        .unwrap()
        .create(tx, vec![vals])
        .await
        .unwrap()
}

/// A line at a typed price; `vals` gives its product or description.
async fn line(
    tx: &mut Transaction,
    order: &Records,
    quantity: i32,
    price: &str,
    taxes: &[i64],
    vals: RawVals,
) -> Records {
    create(
        tx,
        "sale.order.line",
        vals.set_cell("order_id", Cell::Id(order.ids()[0]))
            .set_cell("product_uom_qty", Cell::Decimal(Decimal::from(quantity)))
            .set_cell("price_unit", Cell::Decimal(dec(price)))
            .set_commands(
                "tax_ids",
                [Command::set(
                    taxes.iter().map(|tax| id(*tax)).collect::<Vec<_>>(),
                )],
            ),
    )
    .await
}

fn of(product: i64) -> RawVals {
    RawVals::new().set_cell("product_id", Cell::Id(product))
}

async fn amount(tx: &mut Transaction, record: &Records, field: &str) -> Decimal {
    match record.cell(tx, field).await.unwrap() {
        Cell::Decimal(value) => value,
        other => panic!("{field} is {other:?}"),
    }
}

/// Untaxed amount, tax and total.
async fn totals(tx: &mut Transaction, record: &Records) -> [Decimal; 3] {
    [
        amount(tx, record, "amount_untaxed").await,
        amount(tx, record, "amount_tax").await,
        amount(tx, record, "amount_total").await,
    ]
}

async fn press(
    tx: &mut Transaction,
    record: &Records,
    button: &'static str,
) -> erp_fields::Result<Value> {
    let record = record.clone();
    tx.savepoint(async move |tx| record.call::<(), Value>(tx, button, ()).await)
        .await
}

/// The Discount dialog: a percentage on the order or a fixed amount.
async fn discount(tx: &mut Transaction, order: &Records, kind: &str, value: &str) {
    let field = match kind {
        "amount" => "discount_amount",
        _ => "discount_percentage",
    };
    let dialog = create(
        tx,
        "sale.order.discount",
        RawVals::new()
            .set_cell("sale_order_id", Cell::Id(order.ids()[0]))
            .set_cell("discount_type", Cell::Str(kind.into()))
            .set_cell(field, Cell::Decimal(dec(value))),
    )
    .await;
    press(tx, &dialog, "action_apply_discount").await.unwrap();
}

/// A promotion of the main company behind the code `code`.
async fn promotion(tx: &mut Transaction, code: &str, mode: &str, value: &str, minimum: &str) {
    let company = xmlid(tx, "base", "main_company").await;
    let program = create(
        tx,
        "loyalty.program",
        RawVals::new()
            .set_cell("name", Cell::Str(code.into()))
            .set_cell("company_id", Cell::Id(company)),
    )
    .await
    .ids()[0];
    create(
        tx,
        "loyalty.rule",
        RawVals::new()
            .set_cell("program_id", Cell::Id(program))
            .set_cell("code", Cell::Str(code.into()))
            .set_cell("minimum_amount", Cell::Decimal(dec(minimum))),
    )
    .await;
    create(
        tx,
        "loyalty.reward",
        RawVals::new()
            .set_cell("program_id", Cell::Id(program))
            .set_cell("description", Cell::Str(code.into()))
            .set_cell("discount_mode", Cell::Str(mode.into()))
            .set_cell("discount", Cell::Decimal(dec(value))),
    )
    .await;
    create(
        tx,
        "loyalty.card",
        RawVals::new()
            .set_cell("program_id", Cell::Id(program))
            .set_cell("code", Cell::Str(format!("CARD-{code}").into())),
    )
    .await;
}

async fn redeem(tx: &mut Transaction, order: &Records, code: &str) -> erp_fields::Result<()> {
    let dialog = create(
        tx,
        "sale.loyalty.coupon.wizard",
        RawVals::new()
            .set_cell("order_id", Cell::Id(order.ids()[0]))
            .set_cell("coupon_code", Cell::Str(code.into())),
    )
    .await;
    press(tx, &dialog, "action_apply").await.map(|_| ())
}

/// The lines of `order` that lower its price.
async fn reductions(tx: &mut Transaction, order: &Records) -> Vec<Records> {
    tx.flush().await.unwrap();
    let rows = tx
        .query(
            "SELECT id::int8 FROM sale_order_line WHERE order_id = $1 AND price_unit < 0 ORDER BY id",
            &[&order.ids()[0]],
        )
        .await
        .unwrap();
    let lines = order.env().records("sale.order.line").unwrap();
    rows.iter()
        .map(|row| lines.browse([row.get::<_, i64>(0)]).unwrap())
        .collect()
}

async fn taxes_of(tx: &mut Transaction, line: &Records) -> Vec<i64> {
    line.related(tx, "tax_ids").await.unwrap().ids()
}

/// The main company set up to invoice, with discounts on; its environment comes back.
async fn billing(tx: &mut Transaction, world: &World) -> erp_sdk::Env {
    let env = tx.env().with_company(world.company).unwrap();
    super::lines::invoice_chart(tx, &env, world.company).await;
    admin(tx).await;
    company_country(tx, world.company).await;
    set_setting(tx, DISCOUNTS, Value::Bool(true)).await;
    env
}

#[test]
fn a_percentage_comes_off_the_price_the_customer_sees() {
    run(async {
        let (_db, orm) = cloned_sale().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let world = world(&mut tx).await;
        billing(&mut tx, &world).await;
        let excluded = tax(&mut tx, world.company, "VAT on top", "11").await;
        let included = tax(&mut tx, world.company, "VAT in the price", "11").await;
        let taxes = tx.env().records("account.tax").unwrap();
        write(
            &mut tx,
            &taxes.browse([included]).unwrap(),
            RawVals::new().set_cell("price_include_override", Cell::Str("tax_included".into())),
        )
        .await
        .unwrap();
        let desk = super::lines::product(&mut tx, "Desk", "consu", "order").await;
        promotion(&mut tx, "TEN", "percent", "10", "0").await;
        promotion(&mut tx, "GIFT", "per_order", "11100", "0").await;
        for (price, vat, expected) in [
            ("111000", included, ["90000", "9900", "99900"]),
            ("100000", excluded, ["90000", "9900", "99900"]),
        ] {
            for code in [None, Some("TEN")] {
                let order = new_order(&mut tx, &world).await;
                line(&mut tx, &order, 1, price, &[vat], of(desk)).await;
                match code {
                    Some(code) => redeem(&mut tx, &order, code).await.unwrap(),
                    None => discount(&mut tx, &order, "so_discount", "10").await,
                }
                assert_eq!(
                    totals(&mut tx, &order).await,
                    expected.map(dec),
                    "{price} {code:?}"
                );
            }
        }
        // a fixed coupon is an amount of the same price; the line discount is already off it
        let order = new_order(&mut tx, &world).await;
        let vals = of(desk).set_cell("discount", Cell::Decimal(dec("50")));
        line(&mut tx, &order, 2, "111000", &[included], vals).await;
        redeem(&mut tx, &order, "GIFT").await.unwrap();
        assert_eq!(
            totals(&mut tx, &order).await,
            ["90000", "9900", "99900"].map(dec)
        );
        tx.rollback().await.unwrap();
    });
}

#[test]
fn a_coupon_takes_the_taxes_of_the_goods() {
    run(async {
        let (_db, orm) = cloned_sale().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let world = world(&mut tx).await;
        let env = billing(&mut tx, &world).await;
        let vat = tax(&mut tx, world.company, "Default VAT", "10").await;
        let other = tax(&mut tx, world.company, "Other VAT", "10").await;
        let levy = tax(&mut tx, world.company, "Levy per piece", "5").await;
        write(
            &mut tx,
            &env.records("account.tax").unwrap().browse([levy]).unwrap(),
            RawVals::new().set_cell("amount_type", Cell::Str("fixed".into())),
        )
        .await
        .unwrap();
        let company = env.records("res.company").unwrap();
        write(
            &mut tx,
            &company.browse([world.company]).unwrap(),
            RawVals::new().set_cell("account_sale_tax_id", Cell::Id(vat)),
        )
        .await
        .unwrap();
        let desk = super::lines::product(&mut tx, "Desk", "consu", "order").await;
        promotion(&mut tx, "TEN", "percent", "10", "0").await;
        let ten = dec("-10");
        for (goods, coupons, expected) in [
            (
                vec![("1000", vec![])],
                vec![(dec("-100"), vec![])],
                ["900", "0", "900"],
            ),
            (
                vec![("100", vec![]), ("100", vec![vat])],
                vec![(ten, vec![]), (ten, vec![vat])],
                ["180", "9", "189"],
            ),
            // an untaxed discount lowers the price the coupon counts on, not the taxed shares
            (
                vec![
                    ("-20", vec![]),
                    ("33.35", vec![vat]),
                    ("33.35", vec![other]),
                ],
                vec![(dec("-2.34"), vec![vat]), (dec("-2.33"), vec![other])],
                ["42.03", "6.22", "48.25"],
            ),
            // a lower price does not lower a tax per piece
            (
                vec![("100", vec![vat, levy])],
                vec![(ten, vec![vat])],
                ["90", "14", "104"],
            ),
        ] {
            let order = new_order(&mut tx, &world).await;
            for (price, taxes) in &goods {
                line(&mut tx, &order, 1, price, taxes, of(desk)).await;
            }
            let earlier = reductions(&mut tx, &order).await.len();
            redeem(&mut tx, &order, "TEN").await.unwrap();
            let mut lines = Vec::new();
            for reduction in reductions(&mut tx, &order).await.split_off(earlier) {
                lines.push((
                    amount(&mut tx, &reduction, "price_unit").await,
                    taxes_of(&mut tx, &reduction).await,
                ));
            }
            assert_eq!(lines, coupons);
            assert_eq!(totals(&mut tx, &order).await, expected.map(dec));
        }
        tx.rollback().await.unwrap();
    });
}

#[test]
fn a_coupon_in_company_currency_is_converted_for_a_foreign_order() {
    run(async {
        let (_db, orm) = cloned_sale().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let world = world(&mut tx).await;
        billing(&mut tx, &world).await;
        let (_, _, pricelist) = foreign_pricelist(&mut tx, &world).await;
        let desk = super::lines::product(&mut tx, "Desk", "consu", "order").await;
        // 10 off from 100, in the company currency; the order currency is at 0.9
        promotion(&mut tx, "TENNER", "per_order", "10", "100").await;
        for code in ["TENNER", "CARD-TENNER"] {
            for (price, enough) in [("89.99", false), ("90", true)] {
                let order = order(
                    &mut tx,
                    &world,
                    RawVals::new().set_cell("pricelist_id", Cell::Id(pricelist)),
                )
                .await;
                line(&mut tx, &order, 1, price, &[], of(desk)).await;
                let result = redeem(&mut tx, &order, code).await;
                if !enough {
                    refused(result, ErrorKind::UserError, "90");
                    continue;
                }
                result.unwrap();
                let coupon = reductions(&mut tx, &order).await.remove(0);
                assert_eq!(amount(&mut tx, &coupon, "price_unit").await, dec("-9"));
                assert_eq!(amount(&mut tx, &order, "amount_untaxed").await, dec("81"));
            }
        }
        tx.rollback().await.unwrap();
    });
}

#[test]
fn a_quotation_in_another_currency_converts_its_discounts_and_options() {
    run(async {
        let (_db, orm) = cloned_sale().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let world = world(&mut tx).await;
        billing(&mut tx, &world).await;
        let (home, _, abroad) = foreign_pricelist(&mut tx, &world).await;
        let local = create(
            &mut tx,
            "product.pricelist",
            RawVals::new()
                .set_cell("name", Cell::Str("Local".into()))
                .set_cell("currency_id", Cell::Id(home)),
        )
        .await
        .ids()[0];
        let desk = super::prices::product(&mut tx, "Desk", "100", &[]).await;
        let order = new_order(&mut tx, &world).await;
        line(&mut tx, &order, 1, "100", &[], of(desk)).await;
        discount(&mut tx, &order, "amount", "20").await;
        let reduction = reductions(&mut tx, &order).await.remove(0);
        let option = create(
            &mut tx,
            "sale.order.option",
            of(desk)
                .set_cell("order_id", Cell::Id(order.ids()[0]))
                .set_cell("price_unit", Cell::Decimal(dec("50"))),
        )
        .await;
        let to = |pricelist: i64| RawVals::new().set_cell("pricelist_id", Cell::Id(pricelist));
        for (pricelist, discount, extra, total) in
            [(abroad, "-18", "45", "72"), (local, "-20", "50", "80")]
        {
            write(&mut tx, &order, to(pricelist)).await.unwrap();
            assert_eq!(
                amount(&mut tx, &reduction, "price_unit").await,
                dec(discount)
            );
            assert_eq!(amount(&mut tx, &option, "price_unit").await, dec(extra));
            assert_eq!(amount(&mut tx, &order, "amount_total").await, dec(total));
        }
        // a price given with the change is already in the new currency
        write(
            &mut tx,
            &order,
            to(abroad).set_commands(
                "order_line",
                [Command::update(
                    id(reduction.ids()[0]),
                    RawVals::new().set_cell("price_unit", Cell::Decimal(dec("-5"))),
                )],
            ),
        )
        .await
        .unwrap();
        assert_eq!(amount(&mut tx, &order, "amount_total").await, dec("85"));
        // and a line removed with it stays away
        write(
            &mut tx,
            &order,
            to(local).set_commands("order_line", [Command::delete(id(reduction.ids()[0]))]),
        )
        .await
        .unwrap();
        assert_eq!(amount(&mut tx, &order, "amount_total").await, dec("100"));
        tx.rollback().await.unwrap();
    });
}
