// SPDX-License-Identifier: MIT OR Apache-2.0
//! Balances that company closures, corrections and cancellations change after the fact.
use super::*;
use erp_sdk::UserId;

struct Leave {
    db: TestDb,
    orm: Orm,
    company: i64,
    admin: i64,
    worker: i64,
    officer: i64,
    person: i64,
    annual: i64,
}

impl Leave {
    /// The worker follows the office schedule of eight hours from Monday to Friday.
    async fn new() -> Self {
        let (db, orm) = installed("erp-suite-hr:hr_leave:v1", "hr_leave").await;
        let (company, worker, officer, _, person) = attendance::people(&db, &orm).await;
        let admin = db
            .client()
            .await
            .unwrap()
            .query_one(
                "SELECT id::bigint FROM res_users WHERE login='att-admin'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let annual = xid(&db, "hr_leave", "type_annual").await;
        let office = xid(&db, "hr_leave", "office_schedule").await;
        let leave = Self {
            db,
            orm,
            company,
            admin,
            worker,
            officer,
            person,
            annual,
        };
        let mut tx = leave.begin(admin).await;
        schedule(&mut tx, person, office).await;
        tx.commit().await.unwrap();
        leave
    }
    async fn begin(&self, user: i64) -> Transaction {
        self.orm.begin(UserId::new(user).unwrap()).await.unwrap()
    }
    async fn kind(&self, tx: &mut Transaction, name: &str) -> i64 {
        let vals = named(name).set_cell("company_id", Cell::Id(self.company));
        create(tx, "hr.leave.type", vals).await
    }
    async fn grant(&self, tx: &mut Transaction, kind: i64, vals: RawVals) -> i64 {
        let vals = vals
            .set_cell("name", Cell::Str("Grant".into()))
            .set_cell("employee_id", Cell::Id(self.person))
            .set_cell("company_id", Cell::Id(self.company))
            .set_cell("type_id", Cell::Id(kind));
        create(tx, "hr.leave.allocation", vals).await
    }
    async fn import(&self, tx: &mut Transaction, source: &str, kind: i64) {
        let vals = named("Calendar")
            .set_cell("company_id", Cell::Id(self.company))
            .set_cell("source", Cell::Str(source.into()))
            .set_cell("policy", Cell::Str("deduct".into()))
            .set_cell("type_id", Cell::Id(kind));
        let wizard = create(tx, "hr.leave.import", vals).await;
        for step in ["action_preview", "action_import"] {
            call(tx, "hr.leave.import", wizard, step).await.unwrap();
        }
    }
    async fn balance_at(&self, tx: &mut Transaction, day: &str) -> i64 {
        let args = (self.company, self.person, self.annual, day.to_owned());
        let model = tx.env().records("hr.leave.history.activation").unwrap();
        model.call(tx, "balance_at", args).await.unwrap()
    }
    /// The minutes that My leave shows to the worker today.
    async fn my_balance(&self, kind: i64) -> i64 {
        let mut tx = self.begin(self.worker).await;
        let model = tx.env().records("hr.leave.request").unwrap();
        let Value::Json(shown) = model
            .call::<_, Value>(&mut tx, "my_balances", ())
            .await
            .unwrap()
        else {
            panic!("expected balances")
        };
        tx.rollback().await.unwrap();
        let row = shown["balances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == kind)
            .unwrap();
        assert!(row.get("issue").is_none(), "{row}");
        row["minutes"].as_i64().unwrap()
    }
}

fn once(first: Date, minutes: i32) -> RawVals {
    RawVals::new()
        .set_cell("start_on", Cell::Date(first))
        .set_cell("minutes", Cell::Int(minutes))
}
fn monthly(first: Date, minutes: i32) -> RawVals {
    once(first, minutes).set_cell("frequency", Cell::Str("monthly".into()))
}
async fn schedule(tx: &mut Transaction, person: i64, schedule: i64) {
    let vals = RawVals::new().set_cell("work_schedule_id", Cell::Id(schedule));
    records(tx, "hr.employee", person)
        .write(tx, vals)
        .await
        .unwrap();
}
async fn request(tx: &mut Transaction, person: i64, kind: i64, first: Date, last: Date) -> i64 {
    let vals = named("Leave")
        .set_cell("employee_id", Cell::Id(person))
        .set_cell("type_id", Cell::Id(kind))
        .set_cell("start_on", Cell::Date(first))
        .set_cell("end_on", Cell::Date(last));
    create(tx, "hr.leave.request", vals).await
}

#[test]
fn collective_leave_may_run_ahead_of_the_accrual_without_blocking_the_leave_type() {
    run(|| async {
        let leave = Leave::new().await;
        let mut tx = leave.begin(leave.admin).await;
        let accrual = monthly(date(2027, 1, 1), 480);
        leave.grant(&mut tx, leave.annual, accrual).await;
        leave.import(&mut tx, "id27", leave.annual).await;
        for (day, minutes) in [
            ("2027-03-12", 0),
            ("2027-03-15", -480),
            ("2027-03-25", -960),
            ("2027-04-01", -480),
            ("2027-05-01", 0),
            ("2027-12-31", 1920),
        ] {
            assert_eq!(leave.balance_at(&mut tx, day).await, minutes, "{day}");
        }
        // The 2026 calendar closes eight working days that one granted day does not cover.
        let short = leave.kind(&mut tx, "Short allocation").await;
        leave
            .grant(&mut tx, short, once(date(2026, 1, 1), 480))
            .await;
        leave.import(&mut tx, "id26", short).await;
        tx.commit().await.unwrap();
        drop(tx);
        assert_eq!(leave.my_balance(short).await, 480 - 8 * 480);

        let mut tx = leave.begin(leave.worker).await;
        let day = date(2027, 3, 16);
        let early = request(&mut tx, leave.person, leave.annual, day, day).await;
        let refused = call(&mut tx, "hr.leave.request", early, "action_submit")
            .await
            .unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::Validation);
        assert!(
            refused
                .message()
                .contains("short by 960 minutes on 2027-03-16"),
            "{refused}"
        );
        let day = date(2027, 8, 2);
        let covered = request(&mut tx, leave.person, leave.annual, day, day).await;
        call(&mut tx, "hr.leave.request", covered, "action_submit")
            .await
            .unwrap();
        tx.rollback().await.unwrap();
    });
}
