// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a new vendor, currency or deadline changes on the saved lines of a purchase order.

use std::collections::BTreeMap;

use super::*;
use erp_orm::web::{Spec, SpecItem};
use erp_sdk::ValueMap;

const DAY: i64 = 86_400_000_000;

struct World {
    _db: TestDb,
    orm: Orm,
    main: i64,
    buyer: UserId,
    k: Catalog,
}

async fn world() -> World {
    let (db, orm) = installed(&["purchase"]).await;
    let mut tx = erp_testkit::begin_audited_fixture(&orm, SUPERUSER_ID)
        .await
        .unwrap();
    let main = xmlid(&mut tx, "base", "main_company").await;
    let system = xmlid(&mut tx, "base", "group_system").await;
    let buyer_group = xmlid(&mut tx, "purchase", "group_purchase_user").await;
    user(&mut tx, "purchase-admin", &[system], &[main]).await;
    let buyer = user(&mut tx, "buyer", &[buyer_group], &[main]).await;
    let k = catalog(&mut tx, main).await;
    tx.install_audit_schema().await.unwrap();
    tx.commit().await.unwrap();
    World {
        _db: db,
        orm,
        main,
        buyer,
        k,
    }
}

async fn made(tx: &mut Transaction, main: i64, model: &str, vals: RawVals) -> i64 {
    let env = tx.env().with_company(main).unwrap();
    let model = env.records(model).unwrap();
    model.create(tx, vec![vals]).await.unwrap().ids()[0]
}

fn decimal(value: &str) -> Cell {
    Cell::Decimal(dec(value))
}

fn number(value: &str) -> Value {
    Value::Decimal(dec(value))
}

fn quantity(value: &str) -> RawVals {
    RawVals::new().set_cell("product_qty", decimal(value))
}

/// A draft of `lines` for the vendor of the catalog.
async fn draft(tx: &mut Transaction, w: &World, lines: Vec<RawVals>) -> (Records, Vec<Records>) {
    let vals = RawVals::new()
        .set_cell("partner_id", Cell::Id(w.k.vendor))
        .set_commands(
            "order_line",
            lines.into_iter().map(Command::Create).collect::<Vec<_>>(),
        );
    let po = order(tx, &[w.main], vals).await;
    let lines = lines_of(tx, &[w.main], &po).await;
    (po, lines)
}

/// Price, discount and untaxed amount.
async fn priced(tx: &mut Transaction, line: &Records) -> [Decimal; 3] {
    [
        num(tx, line, "price_unit").await,
        num(tx, line, "discount").await,
        num(tx, line, "price_subtotal").await,
    ]
}

fn p(price: &str, discount: &str, subtotal: &str) -> [Decimal; 3] {
    [price, discount, subtotal].map(|value| dec(value).normalize())
}

/// The values the order form shows on its saved lines after `field` changes to `value`.
async fn preview(
    tx: &mut Transaction,
    po: &Records,
    field: &str,
    value: Value,
) -> BTreeMap<i64, ValueMap> {
    let line = Spec::new()
        .field("price_unit")
        .field("discount")
        .field("date_planned")
        .field("price_subtotal")
        .field("tax_ids");
    let spec = Spec::new()
        .field("amount_total")
        .with("order_line", SpecItem::fields(line));
    let answer = po
        .onchange(
            tx,
            ValueMap::from([(field.into(), value)]),
            vec![field.into()],
            spec,
        )
        .await
        .unwrap();
    let Value::Map(answer) = answer else {
        panic!("invalid onchange answer")
    };
    let Value::Map(set) = &answer["value"] else {
        panic!("the onchange answers no values")
    };
    let mut shown = BTreeMap::new();
    if let Some(Value::List(commands)) = set.get("order_line") {
        for command in commands.iter() {
            if let Value::List(command) = command
                && let [Value::Int(1), Value::Int(id), Value::Map(values)] = &command[..]
            {
                shown.insert(*id, (**values).clone());
            }
        }
    }
    shown
}

async fn arrival(tx: &mut Transaction, line: &Records) -> i64 {
    match cell(tx, line, "date_planned").await {
        Cell::DateTime(at) => at.micros(),
        other => panic!("expected arrival {other:?}"),
    }
}

#[test]
fn a_new_currency_or_deadline_prices_saved_lines_again() {
    run(async {
        let w = world().await;
        let mut tx = w.orm.begin(SUPERUSER_ID).await.unwrap();
        let eur = xmlid(&mut tx, "base", "EUR").await;
        tx.env()
            .records("res.currency")
            .unwrap()
            .browse([eur])
            .unwrap()
            .write(&mut tx, RawVals::new().set_cell("active", Cell::Bool(true)))
            .await
            .unwrap();
        // one unit of the company currency buys two euros
        made(
            &mut tx,
            w.main,
            "res.currency.rate",
            RawVals::new()
                .set_cell("currency_id", Cell::Id(eur))
                .set_cell("company_id", Cell::Id(w.main))
                .set_cell("name", Cell::Date(Date::from_ymd(2018, 1, 1).unwrap()))
                .set_cell("rate", decimal("2")),
        )
        .await;
        tx.commit().await.unwrap();
        drop(tx);

        let mut tx = w.orm.begin(w.buyer).await.unwrap();
        let tx = &mut tx;
        let (po, found) = draft(
            tx,
            &w,
            vec![
                line_vals(w.k.nut).set_cell("product_qty", decimal("12")),
                line_vals(w.k.bolt)
                    .set_cell("product_qty", decimal("4"))
                    .set_cell("price_unit", decimal("7"))
                    .set_cell("technical_price_unit", decimal("0"))
                    .set_cell("discount", decimal("5")),
            ],
        )
        .await;
        let (nut, hand) = (&found[0], &found[1]);
        let arrivals = [arrival(tx, nut).await, arrival(tx, hand).await];
        let shown = preview(tx, &po, "currency_id", Value::Int(eur)).await;
        assert_eq!(shown[&nut.ids()[0]]["price_unit"], number("6"));
        write(
            tx,
            &po,
            RawVals::new().set_cell("currency_id", Cell::Id(eur)),
        )
        .await
        .unwrap();
        // 12 x 6 less 10 %, and 4 x 7 less 5 % with 10 % tax
        assert_eq!(priced(tx, nut).await, p("6", "10", "64.8"));
        assert_eq!(priced(tx, hand).await, p("7", "5", "26.6"));
        assert_eq!(num(tx, &po, "amount_total").await, dec("94.06"));
        assert_eq!(num(tx, &po, "amount_total_cc").await, dec("47.03"));
        assert_eq!(arrival(tx, nut).await, arrivals[0]);

        // ten days later: both arrivals move, a date given in the same write wins
        let Cell::DateTime(deadline) = cell(tx, &po, "date_order").await else {
            panic!("no deadline")
        };
        let later = |days: i64| DateTime::from_micros(deadline.micros() + days * DAY);
        let shown = preview(tx, &po, "date_order", Value::DateTime(later(10))).await;
        write(
            tx,
            &po,
            RawVals::new().set_cell("date_order", Cell::DateTime(later(10))),
        )
        .await
        .unwrap();
        for (line, was) in [(nut, arrivals[0]), (hand, arrivals[1])] {
            assert_eq!(arrival(tx, line).await, was + 10 * DAY);
            assert_eq!(
                shown[&line.ids()[0]]["date_planned"],
                Value::DateTime(DateTime::from_micros(was + 10 * DAY))
            );
        }
        assert_eq!(priced(tx, hand).await, p("7", "5", "26.6"));
        let promised = Cell::DateTime(later(30));
        write(
            tx,
            &po,
            RawVals::new()
                .set_cell("date_order", Cell::DateTime(later(20)))
                .set_commands(
                    "order_line",
                    [
                        Command::Update(
                            RecId::from_real(nut.ids()[0]).unwrap(),
                            quantity("5").set_cell("date_planned", promised.clone()),
                        ),
                        Command::Create(
                            line_vals(w.k.nut).set_cell("date_planned", promised.clone()),
                        ),
                    ],
                ),
        )
        .await
        .unwrap();
        assert_eq!(priced(tx, nut).await, p("8", "0", "40"));
        let all = lines_of(tx, &[w.main], &po).await;
        assert_eq!(all.len(), 3);
        for line in [nut, &all[2]] {
            assert_eq!(cell(tx, line, "date_planned").await, promised);
        }
        // the same deadline again is no change
        write(
            tx,
            &po,
            RawVals::new().set_cell("date_order", Cell::DateTime(later(20))),
        )
        .await
        .unwrap();
        assert_eq!(cell(tx, nut, "date_planned").await, promised);
    });
}

#[test]
fn a_new_vendor_brings_its_taxes_discount_and_arrival() {
    run(async {
        let w = world().await;
        let mut tx = w.orm.begin(SUPERUSER_ID).await.unwrap();
        let tax_of = async |tx: &mut Transaction, name: &str, amount: &str| -> RecId {
            let source = tx
                .env()
                .records("account.tax")
                .unwrap()
                .browse([w.k.tax.get()])
                .unwrap();
            let mut vals = RawVals::new()
                .set_cell("name", text(name))
                .set_cell("amount", decimal(amount));
            for field in [
                "amount_type",
                "type_tax_use",
                "company_id",
                "country_id",
                "tax_group_id",
            ] {
                vals.insert(field.into(), cell(tx, &source, field).await);
            }
            RecId::from_real(made(tx, w.main, "account.tax", vals).await).unwrap()
        };
        let import = tax_of(&mut tx, "Import 1%", "1").await;
        let chosen = tax_of(&mut tx, "Chosen 5%", "5").await;
        let position = made(
            &mut tx,
            w.main,
            "account.fiscal.position",
            RawVals::new()
                .set_cell("name", text("Import"))
                .set_commands(
                    "tax_mapping_ids",
                    [Command::Create(
                        RawVals::new()
                            .set_cell("tax_src_id", Cell::Id(w.k.tax.get()))
                            .set_cell("tax_dest_id", Cell::Id(import.get())),
                    )],
                ),
        )
        .await;
        let abroad = made(
            &mut tx,
            w.main,
            "res.partner",
            RawVals::new()
                .set_cell("name", text("Vendor abroad"))
                .set_cell("property_account_position_id", Cell::Id(position)),
        )
        .await;
        made(
            &mut tx,
            w.main,
            "product.supplierinfo",
            RawVals::new()
                .set_cell("partner_id", Cell::Id(abroad))
                .set_cell("product_id", Cell::Id(w.k.bolt))
                .set_cell("price", decimal("20"))
                .set_cell("discount", decimal("25"))
                .set_cell("delay", Cell::Int(9)),
        )
        .await;
        tx.commit().await.unwrap();
        drop(tx);

        let mut tx = w.orm.begin(w.buyer).await.unwrap();
        let tx = &mut tx;
        let bolts = || line_vals(w.k.bolt).set_cell("product_qty", decimal("4"));
        let (po, found) = draft(
            tx,
            &w,
            vec![
                bolts(),
                bolts().set_commands("tax_ids", [Command::Set(vec![chosen])]),
            ],
        )
        .await;
        let taxes = |tax: RecId| Cell::Ids(vec![tax].into());
        let start = arrival(tx, &found[0]).await;
        let shown = preview(tx, &po, "partner_id", Value::Int(abroad)).await;
        let vendor = |id: i64| RawVals::new().set_cell("partner_id", Cell::Id(id));
        write(tx, &po, vendor(abroad)).await.unwrap();
        assert_eq!(cell(tx, &found[0], "tax_ids").await, taxes(import));
        assert_eq!(
            cell(tx, &found[1], "tax_ids").await,
            taxes(chosen),
            "taxes chosen by hand stay"
        );
        for line in &found {
            assert_eq!(priced(tx, line).await, p("20", "25", "60"));
            assert_eq!(arrival(tx, line).await, start + 9 * DAY);
            let shown = &shown[&line.ids()[0]];
            assert_eq!(shown["price_subtotal"], number("60"));
            assert_eq!(
                shown["date_planned"],
                Value::DateTime(DateTime::from_micros(start + 9 * DAY))
            );
        }
        assert!(shown[&found[0].ids()[0]].contains_key("tax_ids"));
        assert!(!shown[&found[1].ids()[0]].contains_key("tax_ids"));
        // 1 % and 5 % of 60
        assert_eq!(num(tx, &po, "amount_tax").await, dec("3.6"));
        write(tx, &po, vendor(w.k.vendor)).await.unwrap();
        assert_eq!(cell(tx, &found[0], "tax_ids").await, taxes(w.k.tax));
        assert_eq!(priced(tx, &found[0]).await, p("2.5", "0", "10"));
        assert_eq!(arrival(tx, &found[0]).await, start);
    });
}
