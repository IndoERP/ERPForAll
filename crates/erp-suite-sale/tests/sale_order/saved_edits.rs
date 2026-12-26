// SPDX-License-Identifier: MIT OR Apache-2.0
//! Changes of a saved quotation keep what its form shows.

use std::collections::BTreeMap;
use std::sync::Arc;

use erp_fields::Decimal;
use erp_sdk::ValueMap;
use erp_sdk::web::Spec;

use super::prices::{add_line, company_country, dec, product, tax};
use super::*;

/// The fields a line form holds that its onchanges read or set.
const FORM: [&str; 9] = [
    "product_id",
    "name",
    "product_uom_id",
    "product_uom_qty",
    "price_unit",
    "technical_price_unit",
    "discount",
    "tax_ids",
    "price_subtotal",
];

async fn create(tx: &mut Transaction, model: &str, vals: RawVals) -> Records {
    let company = xmlid(tx, "base", "main_company").await;
    let env = tx.env().with_company(company).unwrap();
    let model = env.records(model).unwrap();
    model.create(tx, vec![vals]).await.unwrap()
}

fn cell(value: &str) -> Cell {
    Cell::Decimal(dec(value))
}

fn number(value: &str) -> Value {
    Value::Decimal(dec(value))
}

fn quantity(value: &str) -> RawVals {
    RawVals::new().set_cell("product_uom_qty", cell(value))
}

fn of(product: i64) -> RawVals {
    RawVals::new().set_cell("product_id", Cell::Id(product))
}

async fn amount(tx: &mut Transaction, record: &Records, field: &str) -> Decimal {
    match record.cell(tx, field).await.unwrap() {
        Cell::Decimal(value) => value.normalize(),
        other => panic!("{field} is {other:?}"),
    }
}

async fn price(tx: &mut Transaction, record: &Records) -> Decimal {
    amount(tx, record, "price_unit").await
}

async fn taxes(tx: &mut Transaction, line: &Records) -> Vec<i64> {
    line.related(tx, "tax_ids").await.unwrap().ids()
}

/// Untaxed amount, tax and total.
async fn totals(tx: &mut Transaction, order: &Records) -> [Decimal; 3] {
    [
        amount(tx, order, "amount_untaxed").await,
        amount(tx, order, "amount_tax").await,
        amount(tx, order, "amount_total").await,
    ]
}

fn sums(values: [&str; 3]) -> [Decimal; 3] {
    values.map(|value| dec(value).normalize())
}

/// The taxes an onchange answers as the command that sets them; the answer links every tax.
fn taxes_after(commands: &Value) -> Value {
    let Value::List(commands) = commands else {
        panic!("invalid tax commands {commands:?}")
    };
    let ids = commands.iter().filter_map(|command| match command {
        Value::List(command) => match &command[..] {
            [Value::Int(4), id, ..] => Some(id.clone()),
            [Value::Int(5), ..] => None,
            other => panic!("unexpected tax command {other:?}"),
        },
        other => panic!("invalid tax command {other:?}"),
    });
    Value::list([Value::list([
        Value::Int(6),
        Value::Int(0),
        Value::list(ids.collect::<Vec<_>>()),
    ])])
}

/// Changes the saved `line` in its form and saves its order as the web client does: an onchange
/// after every change, then only the keys that changed, whether the user or an onchange did it.
/// Answers the unit price and the untaxed amount that the form showed before it was saved.
async fn edit(
    tx: &mut Transaction,
    order: &Records,
    line: &Records,
    changes: Vec<(&'static str, Value)>,
) -> [Decimal; 2] {
    let mut parent = ValueMap::from([("id".into(), Value::False)]);
    for field in [
        "partner_id",
        "company_id",
        "currency_id",
        "pricelist_id",
        "date_order",
        "state",
    ] {
        parent.insert(
            field.into(),
            Value::from_cell(&order.cell(tx, field).await.unwrap()),
        );
    }
    let mut values = ValueMap::from([("order_id".into(), Value::Map(Arc::new(parent)))]);
    let mut spec = Spec::new();
    for field in FORM {
        let mut value = Value::from_cell(&line.cell(tx, field).await.unwrap());
        if field == "tax_ids" {
            value = Value::list([Value::list([Value::Int(6), Value::Int(0), value])]);
        }
        values.insert(field.into(), value);
        spec = spec.field(field);
    }
    let mut sent = BTreeMap::new();
    for (field, value) in changes {
        values.insert(field.into(), value.clone());
        sent.insert(field.to_owned(), value);
        let answer = line
            .onchange(tx, values.clone(), vec![field.into()], spec.clone())
            .await
            .unwrap();
        let Value::Map(answer) = answer else {
            panic!("invalid onchange answer")
        };
        let Value::Map(set) = &answer["value"] else {
            panic!("the onchange answers no values")
        };
        for (name, value) in set.iter() {
            let value = if name == "tax_ids" {
                taxes_after(value)
            } else {
                value.clone()
            };
            values.insert(name.clone(), value.clone());
            // the amount is read-only in the form
            if name != "price_subtotal" {
                sent.insert(name.clone(), value);
            }
        }
    }
    let vals = line.vals_from_values(&sent).unwrap();
    write(
        tx,
        order,
        RawVals::new().set_commands("order_line", [Command::Update(line.rec_ids()[0], vals)]),
    )
    .await
    .unwrap();
    ["price_unit", "price_subtotal"].map(|field| match &values[field] {
        Value::Decimal(value) => value.normalize(),
        other => panic!("{field} is {other:?}"),
    })
}

/// A pricelist of the main company in `currency`.
async fn pricelist(tx: &mut Transaction, name: &str, currency: i64) -> i64 {
    let vals = RawVals::new()
        .set_cell("name", Cell::Str(name.into()))
        .set_cell("currency_id", Cell::Id(currency));
    create(tx, "product.pricelist", vals).await.ids()[0]
}

/// The fixed price `price` of `product` on `pricelist`; `rule` limits it.
async fn listed(
    tx: &mut Transaction,
    pricelist: i64,
    product: i64,
    price: &str,
    rule: RawVals,
) -> Records {
    let vals = rule
        .set_cell("pricelist_id", Cell::Id(pricelist))
        .set_cell("applied_on", Cell::Str("0_product_variant".into()))
        .set_cell("product_id", Cell::Id(product))
        .set_cell("compute_price", Cell::Str("fixed".into()))
        .set_cell("fixed_price", cell(price));
    create(tx, "product.pricelist.item", vals).await
}

async fn home(tx: &mut Transaction, world: &World) -> i64 {
    let companies = tx.env().records("res.company").unwrap();
    let company = companies.browse([world.company]).unwrap();
    many2one(tx, &company, "currency_id").await.unwrap()
}

#[test]
fn an_edited_line_is_saved_as_its_form_shows_it() {
    run(async {
        let (_db, orm) = cloned_sale().await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let tx = &mut tx;
        let world = world(tx).await;
        company_country(tx, world.company).await;
        let vat = tax(tx, world.company, "VAT", "10").await;
        let chair = product(tx, "Chair", "100", &[]).await;
        let desk = product(tx, "Desk", "150", &[vat]).await;
        let stool = product(tx, "Stool", "80", &[]).await;
        let currency = home(tx, &world).await;
        let list = pricelist(tx, "Breaks", currency).await;
        let ten = RawVals::new().set_cell("min_quantity", cell("10"));
        listed(tx, list, chair, "90", ten).await;
        let quotation = order(
            tx,
            &world,
            RawVals::new().set_cell("pricelist_id", Cell::Id(list)),
        )
        .await;

        // another product, and a quantity over a price break
        let line = add_line(tx, &quotation, of(chair)).await;
        let seen = edit(
            tx,
            &quotation,
            &line,
            vec![("product_id", Value::Int(desk))],
        )
        .await;
        assert_eq!(seen, [dec("150"), dec("150")]);
        assert_eq!(price(tx, &line).await, dec("150"));
        assert_eq!(taxes(tx, &line).await, vec![vat]);
        assert_eq!(text(tx, &line, "name").await, "Desk");
        assert_eq!(totals(tx, &quotation).await, sums(["150", "15", "165"]));
        let back = vec![
            ("product_id", Value::Int(chair)),
            ("product_uom_qty", number("10")),
        ];
        let seen = edit(tx, &quotation, &line, back).await;
        assert_eq!(seen, [dec("90"), dec("900")]);
        assert_eq!(price(tx, &line).await, dec("90"));
        assert_eq!(totals(tx, &quotation).await, sums(["900", "0", "900"]));

        // a price typed before stays with a new quantity and gives way to a new product
        for (product, listed) in [(desk, "150"), (stool, "80")] {
            let typed = of(chair)
                .set_cell("price_unit", cell("80"))
                .set_cell("technical_price_unit", cell("100"));
            let line = add_line(tx, &quotation, typed).await;
            let seen = edit(
                tx,
                &quotation,
                &line,
                vec![("product_uom_qty", number("10"))],
            )
            .await;
            assert_eq!(seen, [dec("80"), dec("800")]);
            assert_eq!(price(tx, &line).await, dec("80"));
            let seen = edit(
                tx,
                &quotation,
                &line,
                vec![("product_id", Value::Int(product))],
            )
            .await;
            assert_eq!(seen[0], dec(listed));
            assert_eq!(price(tx, &line).await, dec(listed));
            // the price of the new product counts as the list's again
            assert_eq!(amount(tx, &line, "technical_price_unit").await, dec(listed));
        }

        // a price typed after the form proposed one stays, also with the next quantity
        let line = add_line(tx, &quotation, of(chair)).await;
        let typed = vec![
            ("product_uom_qty", number("10")),
            ("price_unit", number("85")),
        ];
        let seen = edit(tx, &quotation, &line, typed).await;
        assert_eq!(seen, [dec("85"), dec("850")]);
        write(tx, &line, quantity("12")).await.unwrap();
        assert_eq!(price(tx, &line).await, dec("85"));
        // a stale proposal is worked out again, and the technical price alone is refused
        let stale = quantity("1")
            .set_cell("price_unit", cell("70"))
            .set_cell("technical_price_unit", cell("70"));
        write(tx, &line, stale).await.unwrap();
        assert_eq!(price(tx, &line).await, dec("100"));
        refused(
            write(
                tx,
                &line,
                RawVals::new().set_cell("technical_price_unit", cell("70")),
            )
            .await,
            ErrorKind::Validation,
            "is computed from the order and its lines and cannot be written.",
        );
    });
}
