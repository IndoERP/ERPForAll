// SPDX-License-Identifier: MIT OR Apache-2.0
//! Who a batch pays, and how much, in a rupiah company with ordinary wage and input rules.
use super::{Records, create, named};
use erp_fields::{Cell, Date, Decimal, Value};
use erp_orm::{Context, Orm, RawVals, SUPERUSER_ID, Transaction};
use erp_sdk::prelude::Domain;

fn day(month: u32, day: u32) -> Date {
    Date::from_ymd(2026, month, day).unwrap()
}

/// The company of the scenarios and its salary structure.
struct Office {
    company: i64,
    structure: i64,
}

impl Office {
    async fn person(&self, tx: &mut Transaction, name: &str) -> Records {
        create(tx, "hr.employee", named(name, self.company)).await
    }

    async fn contract(
        &self,
        tx: &mut Transaction,
        person: &Records,
        from: Date,
        to: Option<Date>,
        wage: i64,
    ) -> Records {
        let mut vals = RawVals::new()
            .set_cell("name", Cell::Str(format!("Contract {from}").into()))
            .set_cell("employee_id", Cell::Id(person.int().unwrap()))
            .set_cell("date_start", Cell::Date(from))
            .set_cell("payroll_structure_id", Cell::Id(self.structure))
            .set_cell("wage", Cell::Decimal(Decimal::from(wage)));
        if let Some(to) = to {
            vals = vals.set_cell("date_end", Cell::Date(to));
        }
        create(tx, "hr.employee.version", vals).await
    }

    async fn batch(&self, tx: &mut Transaction, kind: &str, from: Date, to: Date) -> Records {
        create(
            tx,
            "hr.payslip.run",
            named(&format!("{kind} {from}"), self.company)
                .set_cell("kind", Cell::Str(kind.into()))
                .set_cell("date_from", Cell::Date(from))
                .set_cell("date_to", Cell::Date(to)),
        )
        .await
    }

    async fn input(&self, tx: &mut Transaction, batch: &Records, person: &Records, amount: i64) {
        create(
            tx,
            "hr.payslip.input",
            RawVals::new()
                .set_cell("company_id", Cell::Id(self.company))
                .set_cell("run_id", Cell::Id(batch.int().unwrap()))
                .set_cell("employee_id", Cell::Id(person.int().unwrap()))
                .set_cell("code", Cell::Str("CORRECTION".into()))
                .set_cell("amount", Cell::Decimal(Decimal::from(amount))),
        )
        .await;
    }
}

async fn compute(tx: &mut Transaction, batch: &Records) {
    batch.call::<_, ()>(tx, "action_compute", ()).await.unwrap();
}

/// The message of a refused computation; the batch stays a draft.
async fn refused(tx: &mut Transaction, batch: &Records) -> String {
    tx.savepoint(async |tx| batch.call::<_, ()>(tx, "action_compute", ()).await)
        .await
        .unwrap_err()
        .to_string()
}

/// The net amount of every slip of `person` in the batch, in the order of the contracts.
async fn paid(tx: &mut Transaction, batch: &Records, person: &Records) -> Vec<Decimal> {
    let slips = batch
        .related(tx, "slip_ids")
        .await
        .unwrap()
        .read(tx, &["employee_id", "date_from", "net_amount"])
        .await
        .unwrap();
    let mut paid = Vec::new();
    for slip in slips {
        let Some(Value::Decimal(net)) = slip.get("net_amount") else {
            panic!("no net amount")
        };
        let owner = match slip.get("employee_id") {
            Some(Value::Int(id)) => *id,
            Some(Value::List(pair)) => match pair.first() {
                Some(Value::Int(id)) => *id,
                other => panic!("no employee: {other:?}"),
            },
            other => panic!("no employee: {other:?}"),
        };
        let Some(Value::Date(from)) = slip.get("date_from") else {
            panic!("no start")
        };
        if owner == person.int().unwrap() {
            paid.push((*from, *net));
        }
    }
    paid.sort_by_key(|(from, _)| *from);
    paid.into_iter().map(|(_, net)| net).collect()
}

async fn rule(
    tx: &mut Transaction,
    company: i64,
    structure: i64,
    code: &str,
    kind: &str,
    more: RawVals,
) {
    create(
        tx,
        "hr.salary.rule",
        more.set_cell("name", Cell::Str(code.into()))
            .set_cell("company_id", Cell::Id(company))
            .set_cell("structure_id", Cell::Id(structure))
            .set_cell("code", Cell::Str(code.into()))
            .set_cell("kind", Cell::Str(kind.into())),
    )
    .await;
}

/// The bank file dialog for `batch`, not yet generated.
async fn bank_file(tx: &mut Transaction, batch: &Records, channel: &str) -> Records {
    create(
        tx,
        "hr.payroll.bank.export",
        RawVals::new()
            .set_cell("run_id", Cell::Id(batch.int().unwrap()))
            .set_cell("channel", Cell::Str(channel.into()))
            .set_cell("file_id", Cell::Str("QATEST".into()))
            .set_cell("debit_account", Cell::Str("1234567890".into()))
            .set_cell("payment_date", Cell::Date(day(12, 28))),
    )
    .await
}

/// Generate the file: the number of payments, the total and the text.
async fn generate(tx: &mut Transaction, dialog: &Records) -> (Cell, Cell, String) {
    dialog
        .call::<_, Value>(tx, "action_generate", ())
        .await
        .unwrap();
    let Cell::Bytes(content) = dialog.cell(tx, "content").await.unwrap() else {
        panic!("no bank file")
    };
    (
        dialog.cell(tx, "recipients").await.unwrap(),
        dialog.cell(tx, "total").await.unwrap(),
        String::from_utf8(content.to_vec()).unwrap(),
    )
}

/// Everything here happens in a company of its own and is rolled back.
pub async fn check(orm: &Orm, currency: i64) {
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let company = create(
        &mut tx,
        "res.company",
        RawVals::new()
            .set_cell("name", Cell::Str("Payroll office".into()))
            .set_cell("currency_id", Cell::Id(currency)),
    )
    .await
    .int()
    .unwrap();
    tx.commit().await.unwrap();
    drop(tx);

    let mut tx = orm
        .begin_with(SUPERUSER_ID, Context::new().with_company_id(company))
        .await
        .unwrap();
    let tx = &mut tx;
    let structure = create(tx, "hr.payroll.structure", named("Monthly", company))
        .await
        .int()
        .unwrap();
    for (code, kind) in [("BASIC", "wage"), ("CORRECTION", "input")] {
        rule(tx, company, structure, code, kind, RawVals::new()).await;
    }
    let office = Office { company, structure };
    let leaver = office.person(tx, "June leaver").await;
    let colleague = office.person(tx, "Colleague").await;
    for person in [&leaver, &colleague] {
        office
            .contract(tx, person, day(1, 1), None, 9_000_000)
            .await;
    }
    an_adjustment_pays_only_its_inputs(tx, &office, &leaver, &colleague).await;
    departed_employees_are_paid_until_the_last_day(tx, &office, &leaver, &colleague).await;
    a_new_contract_stays_on_the_payroll(tx, &office).await;
    a_partial_month_is_paid_in_whole_rupiah(tx, &office).await;
    the_bank_file_names_everybody_it_leaves_out(tx, &office).await;
    tx.rollback().await.unwrap();
}

/// After the regular month an adjustment pays its input to the one employee that has it: not the
/// wage, the fixed amounts and the percentages of the wage again, and nobody else.
async fn an_adjustment_pays_only_its_inputs(
    tx: &mut Transaction,
    office: &Office,
    first: &Records,
    second: &Records,
) {
    let april = |vals: RawVals| {
        vals.set_cell("effective_from", Cell::Date(day(4, 1)))
            .set_cell("effective_to", Cell::Date(day(4, 30)))
    };
    let amount = |field: &'static str, value: i64| {
        april(RawVals::new().set_cell(field, Cell::Decimal(Decimal::from(value))))
    };
    for (code, kind, vals) in [
        ("MEAL", "fixed", amount("amount", 100_000)),
        ("HOUSING", "percentage", amount("rate", 10)),
        (
            "OVERTIME",
            "input",
            april(RawVals::new().set_cell("required_input", Cell::Bool(true))),
        ),
        // the formula in docs/payroll.md
        (
            "ALLOWANCE",
            "luau",
            april(RawVals::new().set_cell(
                "formula",
                Cell::Str(r#"return run_kind == "thr" and wage or "0""#.into()),
            )),
        ),
    ] {
        rule(tx, office.company, office.structure, code, kind, vals).await;
    }
    let regular = office.batch(tx, "regular", day(4, 1), day(4, 30)).await;
    let error = refused(tx, &regular).await;
    assert!(error.contains("OVERTIME"), "{error}");
    for person in [first, second] {
        create(
            tx,
            "hr.payslip.input",
            RawVals::new()
                .set_cell("company_id", Cell::Id(office.company))
                .set_cell("run_id", Cell::Id(regular.int().unwrap()))
                .set_cell("employee_id", Cell::Id(person.int().unwrap()))
                .set_cell("code", Cell::Str("OVERTIME".into()))
                .set_cell("amount", Cell::Decimal(Decimal::ZERO)),
        )
        .await;
    }
    compute(tx, &regular).await;
    for person in [first, second] {
        assert_eq!(
            paid(tx, &regular, person).await,
            [Decimal::from(10_000_000)]
        );
    }
    regular
        .call::<_, ()>(tx, "action_approve", ())
        .await
        .unwrap();

    let allowance = office.batch(tx, "thr", day(4, 1), day(4, 30)).await;
    compute(tx, &allowance).await;
    for person in [first, second] {
        assert_eq!(
            paid(tx, &allowance, person).await,
            [Decimal::from(9_000_000)]
        );
    }

    let correction = office.batch(tx, "adjustment", day(4, 1), day(4, 30)).await;
    let error = refused(tx, &correction).await;
    assert!(error.contains("Add a payroll input"), "{error}");
    office.input(tx, &correction, second, 500_000).await;
    compute(tx, &correction).await;
    assert!(paid(tx, &correction, first).await.is_empty());
    assert_eq!(
        paid(tx, &correction, second).await,
        [Decimal::from(500_000)]
    );
}

/// A departure on 10 June pays 10 of 30 days in June and nothing in July. An archived employee
/// whose contract is still open stops the batch instead of being paid.
async fn departed_employees_are_paid_until_the_last_day(
    tx: &mut Transaction,
    office: &Office,
    leaver: &Records,
    colleague: &Records,
) {
    let june = office.batch(tx, "regular", day(6, 1), day(6, 30)).await;
    leaver
        .write(tx, RawVals::new().set_cell("active", Cell::Bool(false)))
        .await
        .unwrap();
    let error = refused(tx, &june).await;
    assert!(
        error.contains("June leaver") && error.contains("End Date") && !error.contains("Colleague"),
        "{error}"
    );

    let reason = tx
        .env()
        .records("hr.departure.reason")
        .unwrap()
        .search(tx, &Domain::TRUE)
        .await
        .unwrap()
        .ids()[0];
    let dialog = create(
        tx,
        "hr.departure.wizard",
        RawVals::new()
            .set_cell("employee_id", Cell::Id(leaver.int().unwrap()))
            .set_cell("departure_reason_id", Cell::Id(reason))
            .set_cell("departure_date", Cell::Date(day(6, 10))),
    )
    .await;
    dialog
        .call::<_, Value>(tx, "action_register_departure", ())
        .await
        .unwrap();
    compute(tx, &june).await;
    assert_eq!(paid(tx, &june, leaver).await, [Decimal::from(3_000_000)]);
    assert_eq!(paid(tx, &june, colleague).await, [Decimal::from(9_000_000)]);
    let july = office.batch(tx, "regular", day(7, 1), day(7, 31)).await;
    compute(tx, &july).await;
    assert!(paid(tx, &july, leaver).await.is_empty());
    assert_eq!(paid(tx, &july, colleague).await, [Decimal::from(9_000_000)]);
}

/// A raise from 16 September: the new contract takes the salary structure over, so the month pays
/// 15 days of each wage. Without a structure the batch stops and names the employee.
async fn a_new_contract_stays_on_the_payroll(tx: &mut Transaction, office: &Office) {
    let raised = office.person(tx, "Raised in September").await;
    office
        .contract(tx, &raised, day(1, 1), Some(day(9, 15)), 10_000_000)
        .await;
    let contract = create(
        tx,
        "hr.employee.version",
        RawVals::new()
            .set_cell("name", Cell::Str("Raise".into()))
            .set_cell("employee_id", Cell::Id(raised.int().unwrap()))
            .set_cell("date_start", Cell::Date(day(9, 16)))
            .set_cell("wage", Cell::Decimal(Decimal::from(12_000_000))),
    )
    .await;
    let structure = Cell::Id(office.structure);
    assert_eq!(
        contract.cell(tx, "payroll_structure_id").await.unwrap(),
        structure
    );
    contract
        .write(
            tx,
            RawVals::new().set_cell("payroll_structure_id", Cell::Null),
        )
        .await
        .unwrap();
    // a contractor who never was on the payroll does not stop it
    let contractor = office.person(tx, "Contractor").await;
    let outside = office
        .contract(tx, &contractor, day(1, 1), None, 1_000_000)
        .await;
    outside
        .write(
            tx,
            RawVals::new().set_cell("payroll_structure_id", Cell::Null),
        )
        .await
        .unwrap();
    let september = office.batch(tx, "regular", day(9, 1), day(9, 30)).await;
    let error = refused(tx, &september).await;
    assert!(
        error.contains("Raised in September") && !error.contains("Contractor"),
        "{error}"
    );
    contract
        .write(
            tx,
            RawVals::new().set_cell("payroll_structure_id", structure),
        )
        .await
        .unwrap();
    compute(tx, &september).await;
    assert_eq!(
        paid(tx, &september, &raised).await,
        [Decimal::from(5_000_000), Decimal::from(6_000_000)]
    );
    assert!(paid(tx, &september, &contractor).await.is_empty());
}

/// 17 of 30 days of 10,000,000 is 5,666,666.67: the slip pays 5,666,667, and the bank file pays
/// the same. A slip with a fraction from before does not block the file of its batch.
async fn a_partial_month_is_paid_in_whole_rupiah(tx: &mut Transaction, office: &Office) {
    let account = |vals: RawVals, number: &str| {
        vals.set_cell("bank_account_number", Cell::Str(number.into()))
            .set_cell("payroll_bank_channel", Cell::Str("bsi".into()))
            .set_cell("payroll_bank_code", Cell::Str("451".into()))
    };
    let mut people = Vec::new();
    for (name, number, from) in [
        ("Full month", "001111111111", day(11, 1)),
        ("Mid month", "002222222222", day(11, 14)),
    ] {
        let person = create(
            tx,
            "hr.employee",
            account(named(name, office.company), number),
        )
        .await;
        office
            .contract(tx, &person, from, Some(day(11, 30)), 10_000_000)
            .await;
        people.push(person);
    }
    let november = office.batch(tx, "regular", day(11, 1), day(11, 30)).await;
    compute(tx, &november).await;
    assert_eq!(
        paid(tx, &november, &people[0]).await,
        [Decimal::from(10_000_000)]
    );
    assert_eq!(
        paid(tx, &november, &people[1]).await,
        [Decimal::from(5_666_667)]
    );
    november
        .call::<_, ()>(tx, "action_approve", ())
        .await
        .unwrap();
    let dialog = bank_file(tx, &november, "bsi").await;
    let (recipients, total, content) = generate(tx, &dialog).await;
    assert_eq!(recipients, Cell::Int(2));
    assert_eq!(total, Cell::Decimal(Decimal::from(15_666_667)));
    assert!(
        content.contains("D|002222222222|IDR|5666667|PAY-"),
        "{content}"
    );
    // the sealed program cannot write a clear amount
    if env!("CARGO_CRATE_NAME") == "payroll" {
        tx.execute(
            "UPDATE hr_payslip SET net_amount=5666666.67 WHERE run_id=$1 AND employee_id=$2",
            &[&november.int().unwrap(), &people[1].int().unwrap()],
        )
        .await
        .unwrap();
        tx.invalidate_all().await.unwrap();
        let (_, total, same) = generate(tx, &dialog).await;
        assert_eq!(total, Cell::Decimal(Decimal::from(15_666_667)));
        assert_eq!(same, content);
        tx.execute(
            "UPDATE hr_payslip SET net_amount=0.4 WHERE run_id=$1 AND employee_id=$2",
            &[&november.int().unwrap(), &people[0].int().unwrap()],
        )
        .await
        .unwrap();
        tx.invalidate_all().await.unwrap();
        let (recipients, total, _) = generate(tx, &dialog).await;
        assert_eq!(recipients, Cell::Int(1));
        assert_eq!(total, Cell::Decimal(Decimal::from(5_666_667)));
    }
}

/// One employee to recover money from and one without a bank channel do not stop the file of the
/// others: the dialog names both with their amounts. Finance completes the missing channel once,
/// and can then pay only that employee.
async fn the_bank_file_names_everybody_it_leaves_out(tx: &mut Transaction, office: &Office) {
    let account = |vals: RawVals, number: &str| {
        vals.set_cell("bank_account_number", Cell::Str(number.into()))
            .set_cell("payroll_bank_channel", Cell::Str("mandiri".into()))
            .set_cell("payroll_bank_code", Cell::Str("008".into()))
    };
    let batch = office
        .batch(tx, "adjustment", day(12, 1), day(12, 31))
        .await;
    let mut people = Vec::new();
    for (name, number, amount) in [
        ("Overpaid", Some("003333333333"), -500_000),
        ("Underpaid", Some("004444444444"), 300_000),
        ("New hire", None, 200_000),
    ] {
        let mut vals = named(name, office.company);
        if let Some(number) = number {
            vals = account(vals, number);
        }
        let person = create(tx, "hr.employee", vals).await;
        office
            .contract(tx, &person, day(1, 1), None, 1_000_000)
            .await;
        office.input(tx, &batch, &person, amount).await;
        people.push(person);
    }
    compute(tx, &batch).await;
    batch.call::<_, ()>(tx, "action_approve", ()).await.unwrap();

    let dialog = bank_file(tx, &batch, "mandiri").await;
    let (recipients, total, content) = generate(tx, &dialog).await;
    assert_eq!(recipients, Cell::Int(1));
    assert_eq!(total, Cell::Decimal(Decimal::from(300_000)));
    assert!(content.contains("004444444444,Underpaid,"), "{content}");
    assert_eq!(
        dialog.cell(tx, "left_out").await.unwrap(),
        Cell::Str(
            "Overpaid: -500000 (to recover from the employee)\nNew hire: 200000 (no bank channel)"
                .into()
        )
    );

    let new_hire = Cell::Id(people[2].int().unwrap());
    let details = |number: &str| {
        RawVals::new()
            .set_cell("confirm_missing", Cell::Bool(true))
            .set_cell("beneficiary_employee_id", new_hire.clone())
            .set_cell("beneficiary_channel", Cell::Str("mandiri".into()))
            .set_cell("beneficiary_name", Cell::Str("New hire".into()))
            .set_cell("beneficiary_bank", Cell::Str("008".into()))
            .set_cell("beneficiary_account", Cell::Str(number.into()))
            .set_cell("only_employee_id", new_hire.clone())
    };
    dialog.write(tx, details("005555555555")).await.unwrap();
    for _ in 0..2 {
        dialog
            .call::<_, Value>(tx, "action_confirm_beneficiary", ())
            .await
            .unwrap();
    }
    let (recipients, total, content) = generate(tx, &dialog).await;
    assert_eq!(recipients, Cell::Int(1));
    assert_eq!(total, Cell::Decimal(Decimal::from(200_000)));
    assert!(content.contains("005555555555,New hire,"), "{content}");
    assert_eq!(dialog.cell(tx, "left_out").await.unwrap(), Cell::Null);

    dialog.write(tx, details("006666666666")).await.unwrap();
    let error = tx
        .savepoint(async |tx| {
            dialog
                .call::<_, Value>(tx, "action_confirm_beneficiary", ())
                .await
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("already frozen"), "{error}");
    dialog
        .write(tx, RawVals::new().set_cell("only_employee_id", Cell::Null))
        .await
        .unwrap();
    let (recipients, total, _) = generate(tx, &dialog).await;
    assert_eq!(recipients, Cell::Int(2));
    assert_eq!(total, Cell::Decimal(Decimal::from(500_000)));
}
