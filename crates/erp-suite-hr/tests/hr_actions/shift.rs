// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use erp_fields::DateTime;

fn planned(employee: i64, start: &str, end: &str) -> RawVals {
    named("Warehouse shift")
        .set_cell("employee_id", Cell::Id(employee))
        .set_cell(
            "start_at",
            Cell::DateTime(DateTime::parse_odoo(start).unwrap()),
        )
        .set_cell("end_at", Cell::DateTime(DateTime::parse_odoo(end).unwrap()))
}

#[test]
fn hr_schedules_overnight_and_adjacent_shifts_and_internal_users_can_read_them() {
    run(|| async {
        let (db, orm) = cloned_installed().await;
        let (company, worker, officer, _, employee) = attendance::people(&db, &orm).await;
        let officer = erp_sdk::UserId::new(officer).unwrap();
        let worker = erp_sdk::UserId::new(worker).unwrap();
        let model = "hr.employee.shift";
        let night = planned(employee, "2026-11-29 21:00:00", "2026-11-30 05:00:00");
        let next = planned(employee, "2026-11-30 05:00:00", "2026-11-30 07:00:00");
        let mut tx = orm.begin(officer).await.unwrap();
        let shifts = tx
            .env()
            .records(model)
            .unwrap()
            .create(&mut tx, vec![night.clone(), next])
            .await
            .unwrap();
        let shift = shifts.ids()[0];
        assert_eq!(
            cell(&mut tx, model, shift, "company_id").await,
            Cell::Id(company)
        );
        tx.commit().await.unwrap();
        drop(tx);

        let mut tx = orm.begin(worker).await.unwrap();
        assert_eq!(
            cell(&mut tx, model, shift, "employee_id").await,
            Cell::Id(employee)
        );
        assert_eq!(
            tx.env()
                .records(model)
                .unwrap()
                .create(&mut tx, vec![night])
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::Access
        );
        tx.rollback().await.unwrap();
        drop(tx);

        for dates in [
            ("2026-11-29 20:00:00", "2026-11-30 01:00:00"),
            ("2026-12-01 01:00:00", "2026-12-01 01:00:00"),
            ("2026-12-01 02:00:00", "2026-12-01 01:00:00"),
        ] {
            let mut tx = orm.begin(officer).await.unwrap();
            let err = tx
                .env()
                .records(model)
                .unwrap()
                .create(&mut tx, vec![planned(employee, dates.0, dates.1)])
                .await
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::Validation, "{err}");
            tx.rollback().await.unwrap();
        }
    });
}

#[test]
fn moving_an_employee_moves_the_shift_out_of_the_previous_company_roster() {
    run(|| async {
        let (db, orm) = cloned_installed().await;
        let (company, worker, _, _, _) = attendance::people(&db, &orm).await;
        let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
        let currency = cell(&mut tx, "res.company", company, "currency_id").await;
        let other = create(
            &mut tx,
            "res.company",
            named("New Branch").set_cell("currency_id", currency),
        )
        .await;
        let assignee = create(
            &mut tx,
            "hr.employee",
            employee("Transferred", company, None),
        )
        .await;
        let shift = create(
            &mut tx,
            "hr.employee.shift",
            planned(assignee, "2026-11-29 09:00:00", "2026-11-29 17:00:00"),
        )
        .await;
        records(&tx, "hr.employee", assignee)
            .write(
                &mut tx,
                RawVals::new().set_cell("company_id", Cell::Id(other)),
            )
            .await
            .unwrap();
        assert_eq!(
            cell(&mut tx, "hr.employee.shift", shift, "company_id").await,
            Cell::Id(other)
        );
        tx.commit().await.unwrap();
        drop(tx);
        let mut tx = orm
            .begin(erp_sdk::UserId::new(worker).unwrap())
            .await
            .unwrap();
        let roster = tx
            .env()
            .records("hr.employee.shift")
            .unwrap()
            .search(&mut tx, &erp_sdk::prelude::Domain::TRUE)
            .await
            .unwrap();
        assert!(!roster.ids().contains(&shift));
        tx.rollback().await.unwrap();
    });
}
