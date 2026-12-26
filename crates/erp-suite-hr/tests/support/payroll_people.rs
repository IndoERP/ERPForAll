// SPDX-License-Identifier: MIT OR Apache-2.0
//! Who a batch pays, and how much, in a rupiah company with ordinary wage and input rules.
use super::{Records, create, named};
use erp_fields::{Cell, Date, Decimal, Error, Value};
use erp_orm::{RawVals, Transaction};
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

/// Everything here happens in a company of its own and is rolled back.
pub async fn check(tx: &mut Transaction, currency: i64) {
    let undone = tx
        .savepoint(async |tx| {
            let company = create(
                tx,
                "res.company",
                RawVals::new()
                    .set_cell("name", Cell::Str("Payroll office".into()))
                    .set_cell("currency_id", Cell::Id(currency)),
            )
            .await
            .int()?;
            let structure = create(tx, "hr.payroll.structure", named("Monthly", company))
                .await
                .int()?;
            for (code, kind) in [("BASIC", "wage"), ("CORRECTION", "input")] {
                create(
                    tx,
                    "hr.salary.rule",
                    named(code, company)
                        .set_cell("structure_id", Cell::Id(structure))
                        .set_cell("code", Cell::Str(code.into()))
                        .set_cell("kind", Cell::Str(kind.into())),
                )
                .await;
            }
            let office = Office { company, structure };
            departed_employees_are_paid_until_the_last_day(tx, &office).await;
            Err::<(), _>(Error::user("undo the payroll office"))
        })
        .await
        .unwrap_err();
    assert!(
        undone.to_string().contains("undo the payroll office"),
        "{undone}"
    );
}

/// A departure on 10 June pays 10 of 30 days in June and nothing in July. An archived employee
/// whose contract is still open stops the batch instead of being paid.
async fn departed_employees_are_paid_until_the_last_day(tx: &mut Transaction, office: &Office) {
    let leaver = office.person(tx, "June leaver").await;
    let colleague = office.person(tx, "Colleague").await;
    for person in [&leaver, &colleague] {
        office
            .contract(tx, person, day(1, 1), None, 9_000_000)
            .await;
    }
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
    assert_eq!(paid(tx, &june, &leaver).await, [Decimal::from(3_000_000)]);
    assert_eq!(
        paid(tx, &june, &colleague).await,
        [Decimal::from(9_000_000)]
    );
    let july = office.batch(tx, "regular", day(7, 1), day(7, 31)).await;
    compute(tx, &july).await;
    assert!(paid(tx, &july, &leaver).await.is_empty());
    assert_eq!(
        paid(tx, &july, &colleague).await,
        [Decimal::from(9_000_000)]
    );
}
