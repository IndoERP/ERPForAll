// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the Indonesian rules pay, withhold and declare. Each scenario runs in a company of its own.
use super::*;
use erp_orm::Orm;
use erp_sdk::Domain;
use serde_json::json;

fn day(year: i32, month: u32, day: u32) -> Date {
    Date::from_ymd(year, month, day).unwrap()
}
fn last_day(month: u32) -> u32 {
    let next = if month == 12 {
        day(2027, 1, 1)
    } else {
        day(2026, month + 1, 1)
    };
    Date::from_days(next.days() - 1).ymd().2
}
fn rupiah(amount: i64) -> Cell {
    Cell::Decimal(Decimal::from(amount))
}

/// A company with the Indonesian rules on one salary structure, inside a transaction that is
/// never committed.
struct Office {
    tx: Transaction,
    company: i64,
    structure: i64,
}

impl Office {
    async fn open(orm: &Orm, company: i64) -> Self {
        let mut tx = erp_testkit::begin_audited_fixture_with(
            orm,
            erp_orm::BeginOptions::new(SUPERUSER_ID)
                .context(Context::new().with_company_id(company)),
        )
        .await
        .unwrap();
        let structure = create(&mut tx, "hr.payroll.structure", named("Indonesia", company)).await;
        structure
            .call::<_, bool>(&mut tx, "action_install_indonesia_rules", ())
            .await
            .unwrap();
        Self {
            tx,
            company,
            structure: structure.int().unwrap(),
        }
    }

    async fn employee(&mut self, name: &str) -> i64 {
        create(&mut self.tx, "hr.employee", named(name, self.company))
            .await
            .int()
            .unwrap()
    }

    /// A contract of 10,000,000 a month for a permanent K/0 employee, except for what `vals` says.
    async fn contract(&mut self, employee: i64, from: Date, vals: RawVals) -> Records {
        let mut contract = vals
            .set_cell("employee_id", Cell::Id(employee))
            .set_cell("name", Cell::Str(format!("Contract {from}").into()))
            .set_cell("date_start", Cell::Date(from));
        for (field, value) in [
            ("payroll_structure_id", Cell::Id(self.structure)),
            ("id_tax_recipient", Cell::Str("employee".into())),
            ("id_ptkp", Cell::Str("K/0".into())),
            ("id_jkk_risk", Cell::Str("none".into())),
            ("id_payroll_tin", Cell::Str("0000000000000001".into())),
            ("wage", rupiah(10_000_000)),
        ] {
            if !contract.contains(field) {
                contract = contract.set_cell(field, value);
            }
        }
        create(&mut self.tx, "hr.employee.version", contract).await
    }

    /// A draft batch with the inputs of its employees.
    async fn batch(
        &mut self,
        kind: &str,
        from: Date,
        to: Date,
        inputs: &[(i64, &str, i64)],
    ) -> Records {
        let batch = create(
            &mut self.tx,
            "hr.payslip.run",
            named(&format!("{kind} {from}"), self.company)
                .set_cell("kind", Cell::Str(kind.into()))
                .set_cell("structure_id", Cell::Id(self.structure))
                .set_cell("date_from", Cell::Date(from))
                .set_cell("date_to", Cell::Date(to)),
        )
        .await;
        for (employee, code, amount) in inputs {
            self.input(&batch, *employee, None, code, *amount).await;
        }
        batch
    }

    async fn input(
        &mut self,
        batch: &Records,
        employee: i64,
        contract: Option<&Records>,
        code: &str,
        amount: i64,
    ) {
        let mut vals = RawVals::new()
            .set_cell("company_id", Cell::Id(self.company))
            .set_cell("run_id", Cell::Id(batch.int().unwrap()))
            .set_cell("employee_id", Cell::Id(employee))
            .set_cell("code", Cell::Str(code.into()))
            .set_cell("amount", rupiah(amount));
        if let Some(contract) = contract {
            vals = vals.set_cell("contract_id", Cell::Id(contract.int().unwrap()));
        }
        create(&mut self.tx, "hr.payslip.input", vals).await;
    }

    async fn compute(&mut self, batch: &Records) {
        batch
            .call::<_, ()>(&mut self.tx, "action_compute", ())
            .await
            .unwrap();
    }

    /// The message of a refused computation; the batch stays a draft.
    async fn refused(&mut self, batch: &Records) -> String {
        self.tx
            .savepoint(async |tx| batch.call::<_, ()>(tx, "action_compute", ()).await)
            .await
            .unwrap_err()
            .to_string()
    }

    async fn approve(&mut self, batch: &Records) {
        self.compute(batch).await;
        batch
            .call::<_, ()>(&mut self.tx, "action_approve", ())
            .await
            .unwrap();
    }

    /// The regular payroll of a whole month of 2026, a draft.
    async fn month(&mut self, month: u32, inputs: &[(i64, &str, i64)]) -> Records {
        let (from, to) = (day(2026, month, 1), day(2026, month, last_day(month)));
        self.batch("regular", from, to, inputs).await
    }

    async fn approve_months(&mut self, months: std::ops::RangeInclusive<u32>) {
        for month in months {
            let batch = self.month(month, &[]).await;
            self.approve(&batch).await;
        }
    }

    /// The amount of a rule and what its calculation keeps, for each contract of the employee in
    /// the batch, by start date.
    async fn lines(
        &mut self,
        batch: &Records,
        employee: i64,
        code: &str,
    ) -> Vec<(i64, serde_json::Value)> {
        let domain = json!([
            ["slip_id.run_id", "=", batch.int().unwrap()],
            ["slip_id.employee_id", "=", employee],
            ["code", "=", code]
        ]);
        let found = self
            .tx
            .env()
            .records("hr.payslip.line")
            .unwrap()
            .search(&mut self.tx, &Domain::from_json(&domain).unwrap())
            .await
            .unwrap();
        let mut lines = Vec::new();
        for line in found.iter() {
            let slip = line.related(&mut self.tx, "slip_id").await.unwrap();
            let Cell::Date(from) = slip.cell(&mut self.tx, "date_from").await.unwrap() else {
                panic!("{code}: no start")
            };
            let Cell::Decimal(amount) = line.cell(&mut self.tx, "amount").await.unwrap() else {
                panic!("{code}: no amount")
            };
            let Cell::Str(snapshot) = line.cell(&mut self.tx, "calculation").await.unwrap() else {
                panic!("{code}: no calculation")
            };
            let snapshot: serde_json::Value = serde_json::from_str(&snapshot).unwrap();
            let amount = i64::try_from(amount).unwrap();
            lines.push((from, amount, snapshot["localized"].clone()));
        }
        lines.sort_by_key(|(from, ..)| *from);
        lines
            .into_iter()
            .map(|(_, amount, kept)| (amount, kept))
            .collect()
    }

    async fn amounts(&mut self, batch: &Records, employee: i64, code: &str) -> Vec<i64> {
        let lines = self.lines(batch, employee, code).await;
        lines.into_iter().map(|(amount, _)| amount).collect()
    }

    /// The text of a declaration of an approved batch, or the message of its refusal.
    async fn export(
        &mut self,
        batch: &Records,
        channel: &str,
        supplements: serde_json::Value,
    ) -> Result<String, String> {
        let text = |value: &str| Cell::Str(value.into());
        let form = create(
            &mut self.tx,
            "hr.payroll.id.export",
            RawVals::new()
                .set_cell("run_id", Cell::Id(batch.int().unwrap()))
                .set_cell("channel", text(channel))
                .set_cell("reporting_date", Cell::Date(day(2026, 12, 31)))
                .set_cell("supplements", text(&supplements.to_string()))
                .set_cell("business_id", text("0000000000000001000000"))
                .set_cell("taxpayer_id", text("0000000000000001"))
                .set_cell("bpjs_employer", text("TEST001")),
        )
        .await;
        let action = self
            .tx
            .savepoint(async |tx| form.call::<_, Value>(tx, "action_download", ()).await)
            .await
            .map_err(|error| error.to_string())?;
        let Value::Str(url) = action.dict().unwrap().get("url").unwrap() else {
            panic!("no file")
        };
        let file = url.trim_start_matches("/erp/content/");
        let file = file.split('?').next().unwrap().parse().unwrap();
        let bytes = erp_sdk::attachments::read(&mut self.tx, file, 64 * 1024)
            .await
            .unwrap();
        Ok(String::from_utf8(bytes.to_vec()).unwrap())
    }
}

/// A company for each scenario, in rupiah.
async fn companies(count: usize) -> (TestDb, Orm, Vec<i64>) {
    let (db, orm, mut tx, main) = installed_company(false).await;
    let main = tx.env().records("res.company").unwrap().browse([main]);
    let currency = main.unwrap().cell(&mut tx, "currency_id").await.unwrap();
    let mut companies = Vec::new();
    for number in 1..=count {
        let vals = RawVals::new()
            .set_cell("name", Cell::Str(format!("Office {number}").into()))
            .set_cell("currency_id", currency.clone());
        companies.push(create(&mut tx, "res.company", vals).await.int().unwrap());
    }
    tx.commit().await.unwrap();
    (db, orm, companies)
}

/// Two employees miss the same setting and one misses another: one message names all three.
async fn a_setup_error_names_its_employees(mut office: Office) {
    for (name, vals) in [
        ("Complete", RawVals::new()),
        ("First in JKN", RawVals::new().set_cell("id_jkn", Cell::Bool(true))),
        ("Second in JKN", RawVals::new().set_cell("id_jkn", Cell::Bool(true))),
    ] {
        let person = office.employee(name).await;
        office.contract(person, day(2026, 1, 1), vals).await;
    }
    let march = office.month(3, &[]).await;
    let error = office.refused(&march).await;
    assert!(
        error.contains("First in JKN, Second in JKN: Set the regional minimum wage")
            && !error.contains("Complete"),
        "{error}"
    );
}

/// A bonus dated 28 March joins the salary that was approved for the whole of March: 9% of
/// 20,000,000 is due, less the 200,000 on the salary. A batch of 20 December after the salary of
/// December leaves the settled year as it is.
async fn approvals_of_the_month_count_whatever_their_dates(mut office: Office) {
    let position = |person: i64| json!({ person.to_string(): { "Position": "Staff" } });
    let person = office.employee("March bonus").await;
    let march_only =
        RawVals::new().set_cell("date_end", Cell::Date(day(2026, 3, 31)));
    office.contract(person, day(2026, 3, 1), march_only).await;
    let salary = office.month(3, &[]).await;
    office.approve(&salary).await;
    let on = day(2026, 3, 28);
    let bonus = office
        .batch("adjustment", on, on, &[(person, "ID_VARIABLE", 10_000_000)])
        .await;
    office.approve(&bonus).await;
    let (tax, kept) = office.lines(&bonus, person, "ID_PPH21").await.remove(0);
    assert_eq!(tax, -1_600_000);
    assert_eq!(kept["already_withheld"], 200_000);
    for (batch, gross) in [(&bonus, 20_000_000), (&salary, 10_000_000)] {
        let file = office.export(batch, "bpmp", position(person)).await.unwrap();
        assert!(file.contains(&format!("<Gross>{gross}</Gross>")), "{file}");
    }

    let person = office.employee("November starter").await;
    let wage = RawVals::new().set_cell("wage", rupiah(100_000_000));
    office.contract(person, day(2026, 11, 1), wage).await;
    office.approve_months(11..=12).await;
    let allowance = office
        .batch(
            "thr",
            day(2026, 12, 1),
            day(2026, 12, 20),
            &[(person, "ID_THR_ELIGIBLE", 0)],
        )
        .await;
    office.compute(&allowance).await;
    assert_eq!(office.amounts(&allowance, person, "ID_PPH21").await, [0]);
}

/// The fields that a BPA1 needs for one employee whose whole pay is salary.
fn salary_only(employee: i64, gross: i64) -> serde_json::Value {
    json!({ employee.to_string(): {
        "Position": "Staff", "SalaryPensionJhtTht": gross, "OtherBenefit": 0,
        "IncomeTaxBenefit": 0, "Honorarium": 0, "InsurancePaidByEmployer": 0, "Natura": 0,
        "TantiemBonusThr": 0, "PensionContributionJhtThtFee": 0, "Zakat": 0
    }})
}

/// The settlement of a permanent employee leaves out the fees of the months before, which were
/// taxed and filed on BP21, also when service counts from the first fee.
async fn each_recipient_type_is_settled_on_its_own(mut office: Office) {
    let kind = |recipient: &str| {
        RawVals::new()
            .set_cell("id_tax_recipient", Cell::Str(recipient.into()))
            .set_cell("id_ptkp", Cell::Str("TK/0".into()))
    };
    let person = office.employee("Permanent since June").await;
    let until = |vals: RawVals, month, last| {
        vals.set_cell("date_end", Cell::Date(day(2026, month, last)))
    };
    office
        .contract(person, day(2026, 4, 1), until(kind("professional"), 5, 31))
        .await;
    let since_april = kind("employee").set_cell("id_service_start", Cell::Date(day(2026, 4, 1)));
    office.contract(person, day(2026, 6, 1), since_april).await;
    let switched = office.employee("Permanent since 16 June").await;
    office
        .contract(switched, day(2026, 6, 1), until(kind("professional"), 6, 15))
        .await;
    office
        .contract(switched, day(2026, 6, 16), until(kind("employee"), 6, 30))
        .await;
    office.approve_months(4..=5).await;
    let june = office.month(6, &[]).await;
    office.approve(&june).await;
    // half a month as each type: 5% on half of the fee, and no TER below 5,400,000
    assert_eq!(
        office.amounts(&june, switched, "ID_PPH21").await,
        [-125_000, 0]
    );
    let extra = json!({
        person.to_string(): { "Position": "Staff" },
        switched.to_string(): {
            "Position": "Staff", "TaxObjectCode": "21-100-07", "Rate": "5", "Document": "Other",
            "DocumentNumber": "FEE/06", "DocumentDate": "2026-06-30",
            "IDPlaceOfBusinessActivityOfIncomeRecipient": "0000000000000001000000"
        }
    });
    let salaries = office.export(&june, "bpmp", extra.clone()).await.unwrap();
    assert_eq!(salaries.matches("<MmPayroll>").count(), 2, "{salaries}");
    let fees = office.export(&june, "bp21", extra).await.unwrap();
    assert_eq!(fees.matches("<Bp21>").count(), 1, "{fees}");
    for file in [salaries, fees] {
        assert!(file.contains("<Gross>5000000</Gross>"), "{file}");
    }

    office.approve_months(7..=11).await;
    let december = office.month(12, &[]).await;
    office.approve(&december).await;
    let (tax, kept) = office.lines(&december, person, "ID_PPH21").await.remove(0);
    assert_eq!(kept["annual_gross"], 70_000_000);
    assert_eq!(kept["employment_months"], 7);
    assert_eq!(kept["annual_due"], 625_000);
    assert_eq!(tax, 575_000);
    let file = office
        .export(&december, "bpa1", salary_only(person, 70_000_000))
        .await
        .unwrap();
    assert!(
        file.contains("<TaxPeriodMonthStart>6</TaxPeriodMonthStart>"),
        "{file}"
    );
}

async fn yearly_tax() {
    let (_db, orm, companies) = companies(2).await;
    let mut open = companies.into_iter();
    let mut office = async || Office::open(&orm, open.next().unwrap()).await;
    approvals_of_the_month_count_whatever_their_dates(office().await).await;
    each_recipient_type_is_settled_on_its_own(office().await).await;
}
#[test]
fn income_tax_is_settled_on_the_whole_month_and_year() {
    run_db(yearly_tax);
}

async fn entitlements() {
    let (_db, orm, companies) = companies(1).await;
    let mut open = companies.into_iter();
    let mut office = async || Office::open(&orm, open.next().unwrap()).await;
    a_setup_error_names_its_employees(office().await).await;
}
#[test]
fn entitlements_and_contributions_follow_the_contract_dates() {
    run_db(entitlements);
}
