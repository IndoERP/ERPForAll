// SPDX-License-Identifier: MIT OR Apache-2.0
//! The same non-recoverable tax from purchase order to inventory clearing and credit.
use super::*;

async fn purchase_tax(tx: &mut Transaction, b: &Buyer, capitalize: bool) -> Records {
    let country = xid(tx, "base", "id").await;
    let group = create(
        tx,
        "account.tax.group",
        RawVals::new()
            .set_cell("name", text("Purchase tax"))
            .set_cell("country_id", Cell::Id(country))
            .set_cell("company_id", Cell::Id(b.f.company)),
    )
    .await;
    let mut vals = RawVals::new()
        .set_cell("name", text("Purchase 11%"))
        .set_cell("amount_type", text("percent"))
        .set_cell("amount", Cell::Decimal(11.into()))
        .set_cell("type_tax_use", text("purchase"))
        .set_cell("country_id", Cell::Id(country))
        .set_cell("tax_group_id", Cell::Id(group.int().unwrap()))
        .set_cell("company_id", Cell::Id(b.f.company));
    if capitalize {
        vals = vals.set_cell("capitalize_stock_tax", Cell::Bool(true));
    }
    let tax = create(tx, "account.tax", vals).await;
    tx.env()
        .records("product.product")
        .unwrap()
        .browse([b.f.item])
        .unwrap()
        .write(
            tx,
            RawVals::new().set_commands(
                "supplier_taxes_id",
                [Command::Set(vec![
                    RecId::from_real(tax.int().unwrap()).unwrap(),
                ])],
            ),
        )
        .await
        .unwrap();
    tax
}

async fn tax_accounts(tx: &mut Transaction, tax: &Records, account: i64) {
    for line in tax
        .related(tx, "repartition_line_ids")
        .await
        .unwrap()
        .iter()
    {
        if line.cell(tx, "repartition_type").await.unwrap() == text("tax") {
            line.write(tx, RawVals::new().set_cell("account_id", Cell::Id(account)))
                .await
                .unwrap();
        }
    }
}

#[test]
fn non_recoverable_tax_follows_goods_to_stock_and_back_but_leaves_services_in_expense() {
    run(|| async {
        let (_db, b, mut tx) = Buyer::setup().await;
        let tax = purchase_tax(&mut tx, &b, true).await;
        let (order, receipt) = b.order(&mut tx, 8).await;
        receipt
            .call::<_, ()>(&mut tx, "button_validate", ())
            .await
            .unwrap();
        assert_eq!(posted(&mut tx, b.stock).await, whole(888_000));
        assert_eq!(posted(&mut tx, b.clearing).await, whole(-888_000));
        // A pending bill must use the setting that the receipt used.
        let err = tx
            .savepoint(async |tx| {
                tax.write(
                    tx,
                    RawVals::new().set_cell("capitalize_stock_tax", Cell::Bool(false)),
                )
                .await
            })
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("tax in use"), "{err}");

        let service = create(
            &mut tx,
            "product.product",
            RawVals::new()
                .set_cell("name", text("Handling"))
                .set_cell("type", text("service"))
                .set_cell("purchase_method", text("purchase")),
        )
        .await;
        // The order line and service share both tax and expense account.
        let bill = b
            .bill_with_service(
                &mut tx,
                &order,
                service.int().unwrap(),
                b.expense,
                tax.int().unwrap(),
                false,
            )
            .await;
        b.balances(
            &mut tx,
            [
                ("stock", b.stock, 888_000),
                ("goods received", b.clearing, 0),
                ("only the service and its tax", b.expense, 111_000),
                ("cost of sales", b.cost, 0),
            ],
        )
        .await;
        let hint = b.settled(&mut tx, &bill).await;
        assert!(!hint.contains("landed cost"), "{hint}");

        b.give_back(&mut tx, &receipt, 4).await;
        b.credit_only(&mut tx, &bill, &[(b.f.item, 4)]).await;
        b.balances(
            &mut tx,
            [
                ("stock", b.stock, 444_000),
                ("goods received", b.clearing, 0),
                ("only the service and its tax", b.expense, 111_000),
                ("cost of sales", b.cost, 0),
            ],
        )
        .await;
    });
}

#[test]
fn a_price_correction_includes_the_difference_in_inventory_tax_exactly_once() {
    run(|| async {
        let (_db, b, mut tx) = Buyer::setup().await;
        let tax = purchase_tax(&mut tx, &b, true).await;
        tax_accounts(&mut tx, &tax, b.expense).await;
        let (order, receipt) = b.order(&mut tx, 2).await;
        receipt
            .call::<_, ()>(&mut tx, "button_validate", ())
            .await
            .unwrap();
        let bill = b.bill(&mut tx, &order, 110_000).await;
        b.balances(
            &mut tx,
            [
                ("receipt", b.stock, 222_000),
                ("price and tax difference", b.clearing, 22_200),
                ("tax expense", b.expense, 0),
                ("cost of sales", b.cost, 0),
            ],
        )
        .await;
        let request = b.review(&mut tx, &bill).await;
        b.approve(&mut tx, &request).await;
        b.balances(
            &mut tx,
            [
                ("stock", b.stock, 244_200),
                ("goods received", b.clearing, 0),
                ("tax expense", b.expense, 0),
                ("cost of sales", b.cost, 0),
            ],
        )
        .await;
        let hint = b.settled(&mut tx, &bill).await;
        assert!(!hint.contains("landed cost"), "{hint}");
    });
}

#[test]
fn recoverable_tax_keeps_its_own_account_and_cannot_enter_inventory() {
    run(|| async {
        let (_db, b, mut tx) = Buyer::setup().await;
        let tax = purchase_tax(&mut tx, &b, false).await;
        let input = account(&mut tx, b.f.company, "130009", "asset_current").await;
        tax_accounts(&mut tx, &tax, input).await;
        let err = tx
            .savepoint(async |tx| {
                tax.write(
                    tx,
                    RawVals::new().set_cell("capitalize_stock_tax", Cell::Bool(true)),
                )
                .await
            })
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("fully non-recoverable"), "{err}");
        let (order, receipt) = b.order(&mut tx, 8).await;
        receipt
            .call::<_, ()>(&mut tx, "button_validate", ())
            .await
            .unwrap();
        b.bill(&mut tx, &order, UNIT_PRICE).await;
        b.balances(
            &mut tx,
            [
                ("stock", b.stock, 800_000),
                ("goods received", b.clearing, 0),
                ("recoverable tax", input, 88_000),
                ("tax expense", b.expense, 0),
            ],
        )
        .await;
    });
}
