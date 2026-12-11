// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Deferral Scheduler addon on a full install: the user it ships, the hourly job run as that
//! user under the installed access rules, the company switch that keeps the scheduler's companies
//! in step, and a refused schedule that does not hold the others back.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use erp_addon_account::fiscal::calendar::FiscalYearEnd;
use erp_addon_account::fiscal::ensure_periods_with;
use erp_addon_account::fiscal::settings::FiscalCalendar;
use erp_modules::system::{InitOptions, ModuleSystem};
use erp_modules::{AddonIndex, ModuleName};
use erp_sdk::jobs::{StepArgs, StepOutcome};
use erp_sdk::prelude::*;
use erp_sdk::serde_json::Value as Json;
use erp_sdk::{BeginOptions, Command, Context, Orm, SUPERUSER_ID};
use erp_testkit::{TemplateDb, TestDb};

const KIND: &str = "account_deferral_scheduler.post_due";

/// Runs a test future on a thread with a 16 MiB stack (the install overflows the default one).
fn big_stack<F: std::future::Future<Output = ()> + 'static>(test: fn() -> F) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(test());
        })
        .unwrap()
        .join()
        .unwrap();
}

fn addons_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons")
}

fn system(pool: erp_testkit::deadpool_postgres::Pool) -> ModuleSystem {
    let mut index = AddonIndex::new(true);
    index.add_dev_path(addons_dir().canonicalize().unwrap());
    let identities = index
        .discover_entries()
        .unwrap()
        .into_iter()
        .map(|(name, entry)| {
            let snapshot = erp_modules::artifact_identity::ArtifactSnapshot::capture(
                name.as_str(),
                Path::new(entry.source_location()),
            )
            .unwrap();
            (name, snapshot.digest().to_owned())
        })
        .collect();
    ModuleSystem::builder(pool, index)
        .view_types(erp_addon_web::view_type_contributions())
        .native_artifact_identities(identities)
        .code([
            &erp_addon_base::ADDON,
            &erp_addon_web::ADDON,
            &erp_addon_uom::ADDON,
            &erp_addon_product::ADDON,
            &erp_addon_analytic::ADDON,
            &erp_addon_account::ADDON,
            &erp_addon_account_deferral_scheduler::ADDON,
        ])
        .require_sql_objects([&erp_addon_account::reconcile::history_guard::MANIFEST])
        .require_sql_uninstall_guards([&erp_addon_account::reconcile::history_guard::UNINSTALL])
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .require_core_tables(erp_security::auth::core_tables())
        .build()
        .unwrap()
}

async fn xml_id(tx: &mut Transaction, module: &str, name: &str) -> i64 {
    tx.query(
        "SELECT res_id::int8 FROM ir_model_data WHERE module = $1 AND name = $2",
        &[&module, &name],
    )
    .await
    .unwrap()[0]
        .get(0)
}

fn text(value: &str) -> Cell {
    Cell::Str(value.into())
}

fn rec(id: i64) -> RecId {
    RecId::from_real(id).unwrap()
}

/// A database bootstrap creates its administrator before an addon that ships a service account
/// installs, and no user can be created while there is none. The template needs the same order.
async fn bootstrap_administrator(orm: &Orm) {
    let mut tx = erp_testkit::begin_audited_fixture(orm, SUPERUSER_ID)
        .await
        .unwrap();
    let company = xml_id(&mut tx, "base", "main_company").await;
    let administrators = xml_id(&mut tx, "base", "group_system").await;
    let name = "Accounting fixture administrator";
    let partner = tx
        .env()
        .records("res.partner")
        .unwrap()
        .create(&mut tx, vec![RawVals::new().set_cell("name", text(name))])
        .await
        .unwrap()
        .ids()[0];
    tx.env()
        .records("res.users")
        .unwrap()
        .create(
            &mut tx,
            vec![
                RawVals::new()
                    .set_cell("name", text(name))
                    .set_cell("login", text("accounting-fixture-admin@example.invalid"))
                    .set_cell("partner_id", Cell::Id(partner))
                    .set_cell("company_id", Cell::Id(company))
                    .set_commands("company_ids", vec![Command::link(rec(company))])
                    .set_commands("group_ids", vec![Command::link(rec(administrators))]),
            ],
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// A fresh database with Accounting and the Deferral Scheduler installed.
async fn install() -> (TestDb, Orm) {
    // the job kind must be linked into this binary for the install to schedule it
    assert_eq!(erp_addon_account_deferral_scheduler::job_kinds().len(), 1);
    let db = TemplateDb::builder("erp-suite-account:deferral-scheduler:v1")
        .pool_size(8)
        .clone_or_init(|pool| async move {
            let system = system(pool);
            let init = Box::pin(system.initialize(InitOptions::new().with_skip_auto_install(true)))
                .await
                .map_err(|e| e.to_string())?;
            if !init.post_commit.is_clean() {
                return Err(format!("initialize: {:?}", init.post_commit));
            }
            bootstrap_administrator(&init.orm).await;
            let installed = Box::pin(system.button_immediate_install(
                &system.system_env(Context::new()),
                &[ModuleName::new("account_deferral_scheduler").unwrap()],
            ))
            .await
            .map_err(|e| e.to_string())?;
            if !installed.post_commit.is_clean() {
                return Err(format!("install: {:?}", installed.post_commit));
            }
            Ok::<(), String>(())
        })
        .await
        .unwrap();
    let loaded = Box::pin(system(db.pool().clone()).load()).await.unwrap();
    (db, loaded.orm)
}

/// An ORM on the same database that asks the installed access policy, so the job runs with the
/// scheduler's own rights.
async fn policy_orm(db: &TestDb, installed: &Orm) -> Orm {
    let source = erp_security::source::PolicySource::build(
        Arc::clone(installed.registry()),
        db.pool().clone(),
    )
    .await
    .unwrap();
    Orm::builder(Arc::clone(installed.registry()), db.pool().clone())
        .generation_attachment(erp_orm::GenerationAttachment::new(
            Arc::clone(installed.registry()),
            installed
                .env(SUPERUSER_ID, Context::new())
                .generation_attachment::<erp_views::PublishedViewTypes>()
                .unwrap(),
        ))
        .require_core_tables(erp_security::auth::core_tables())
        .require_core_tables(erp_addon_base::partner_hierarchy::core_tables())
        .resolver(erp_security::resolver::Resolver::for_registry(installed.registry()).unwrap())
        .policy(Arc::new(source) as Arc<dyn erp_orm::PolicyProvider>)
        .impls(erp_modules::base_models::IMPLS.iter().copied())
        .constraints(erp_modules::base_models::CONSTRAINTS.iter().copied())
        .unlink_hook(erp_data::model_data::UNLINK_HOOK)
        .build()
        .unwrap()
}

/// Another root company with the main company's currency.
async fn company(tx: &mut Transaction, main: i64, name: &str) -> i64 {
    let currency: i64 = tx
        .query(
            "SELECT currency_id::int8 FROM res_company WHERE id = $1",
            &[&main],
        )
        .await
        .unwrap()[0]
        .get(0);
    tx.env()
        .records("res.company")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", text(name))
                    .set_cell("currency_id", Cell::Id(currency)),
            ],
        )
        .await
        .unwrap()
        .ids()[0]
}

/// Monthly periods of 2024 for `company`, committed.
async fn periods(orm: &Orm, company: i64) {
    ensure_periods_with(
        orm,
        BeginOptions::new(SUPERUSER_ID),
        &FiscalCalendar::new(FiscalYearEnd::new(31, 12).unwrap(), 12).unwrap(),
        company,
        Date::from_ymd(2024, 1, 1).unwrap(),
        Date::from_ymd(2024, 12, 31).unwrap(),
    )
    .await
    .unwrap();
}

/// A general journal, written directly so its numbering is fixed.
async fn journal(tx: &mut Transaction, company: i64, code: &str) -> i64 {
    tx.query(
        "INSERT INTO account_journal (name, code, active, type, company_id, sequence, \
         refund_sequence, payment_sequence, sequence_reset, sequence_padding, color, \
         show_on_dashboard) \
         VALUES (jsonb_build_object('en_US', $2::text), $2::text, true, 'general', $1, 10, \
         false, false, 'month', 4, 0, true) RETURNING id::int8",
        &[&company, &code],
    )
    .await
    .unwrap()[0]
        .get(0)
}

async fn account(tx: &mut Transaction, company: i64, code: &str, kind: &str) -> i64 {
    tx.env()
        .with_company(company)
        .unwrap()
        .records("account.account")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", text(code))
                    .set_cell("code", text(code))
                    .set_cell("account_type", text(kind)),
            ],
        )
        .await
        .unwrap()
        .ids()[0]
}

struct Books {
    company: i64,
    journal: i64,
    prepaid: i64,
    expense: i64,
}

async fn books(tx: &mut Transaction, company: i64) -> Books {
    Books {
        company,
        journal: journal(tx, company, "DEF").await,
        prepaid: account(tx, company, "141200", "asset_current").await,
        expense: account(tx, company, "600000", "expense").await,
    }
}

/// A started schedule of three periods of 100 in total, the first one due at `start`.
async fn running(tx: &mut Transaction, b: &Books, journal: i64, start: Date) -> Records {
    let created = tx
        .env()
        .with_company(b.company)
        .unwrap()
        .records("account.recurring.entry")
        .unwrap()
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("name", text("Prepaid rent"))
                    .set_cell("entry_kind", text("deferred_expense"))
                    .set_cell("company_id", Cell::Id(b.company))
                    .set_cell("journal_id", Cell::Id(journal))
                    .set_cell("debit_account_id", Cell::Id(b.expense))
                    .set_cell("credit_account_id", Cell::Id(b.prepaid))
                    .set_cell("start_date", Cell::Date(start))
                    .set_cell("total_periods", Cell::Int(3))
                    .set_cell("total_amount", Cell::Decimal("100".parse().unwrap())),
            ],
        )
        .await
        .unwrap();
    created.call::<_, ()>(tx, "action_start", ()).await.unwrap();
    created
}

async fn auto_post(tx: &mut Transaction, company: i64, on: bool) {
    tx.env()
        .records("res.company")
        .unwrap()
        .browse([company])
        .unwrap()
        .write(
            tx,
            RawVals::new().set_cell("deferral_auto_post", Cell::Bool(on)),
        )
        .await
        .unwrap();
}

async fn member(tx: &mut Transaction, user: i64, company: i64) -> bool {
    !tx.query(
        "SELECT 1 FROM res_company_users_rel WHERE user_id = $1 AND cid = $2",
        &[&user, &company],
    )
    .await
    .unwrap()
    .is_empty()
}

/// `(state, posted periods, reason of the last refusal)` of the schedule.
async fn progress(tx: &mut Transaction, schedule: &Records) -> (String, i32, Option<String>) {
    let rows = tx
        .query(
            "SELECT state::text, COALESCE(posted_periods, 0), post_error \
             FROM account_recurring_entry WHERE id = $1",
            &[&schedule.ids()[0]],
        )
        .await
        .unwrap();
    (rows[0].get(0), rows[0].get(1), rows[0].get(2))
}

/// One step of the job as `worker`, continuing from `progress`.
async fn step(tx: &mut Transaction, progress: Option<Json>) -> StepOutcome {
    let args = StepArgs {
        payload: Json::Null,
        progress,
        attempt: 1,
    };
    tx.env()
        .records("account.recurring.entry")
        .unwrap()
        .call(tx, "_post_due", (args,))
        .await
        .unwrap()
}

fn counts(outcome: &StepOutcome) -> (u64, Option<i64>, Option<i64>) {
    (
        outcome.processed,
        outcome.progress["posted"].as_i64(),
        outcome.progress["failed"].as_i64(),
    )
}

async fn set_journal_active(tx: &mut Transaction, journal: i64, active: bool) {
    tx.execute(
        "UPDATE account_journal SET active = $2 WHERE id = $1",
        &[&journal, &active],
    )
    .await
    .unwrap();
}

async fn as_worker(db: &TestDb, orm: &Orm, worker: i64) -> Transaction {
    policy_orm(db, orm)
        .await
        .begin(erp_orm::UserId::new(worker).unwrap())
        .await
        .unwrap()
}

#[test]
fn the_shipped_scheduler_posts_the_due_periods_of_the_companies_that_opted_in() {
    big_stack(opted_in_body);
}

async fn opted_in_body() {
    let (db, orm) = install().await;
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let main = xml_id(&mut tx, "base", "main_company").await;
    let worker = xml_id(&mut tx, "account_deferral_scheduler", "user_scheduler").await;
    // installing the addon gave the hourly job its one row, to run as the shipped user
    let scheduled = tx
        .query("SELECT 1 FROM erp_job WHERE kind = $1", &[&KIND])
        .await
        .unwrap();
    assert_eq!(scheduled.len(), 1);
    let on = company(&mut tx, main, "Posts by itself").await;
    let off = company(&mut tx, main, "Posts by hand").await;
    tx.commit().await.unwrap();
    periods(&orm, on).await;
    periods(&orm, off).await;

    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    // opting in makes the company one of the scheduler's, opting out takes it back
    assert!(!member(&mut tx, worker, on).await);
    auto_post(&mut tx, on, true).await;
    assert!(member(&mut tx, worker, on).await);
    auto_post(&mut tx, on, false).await;
    assert!(!member(&mut tx, worker, on).await);
    auto_post(&mut tx, on, true).await;
    // the scheduler's own company stays its own
    auto_post(&mut tx, main, true).await;
    auto_post(&mut tx, main, false).await;
    assert!(member(&mut tx, worker, main).await);

    let (on, off) = (books(&mut tx, on).await, books(&mut tx, off).await);
    let start = Date::from_ymd(2024, 1, 31).unwrap();
    let due = running(&mut tx, &on, on.journal, start).await;
    let later = running(
        &mut tx,
        &on,
        on.journal,
        Date::from_ymd(2099, 1, 31).unwrap(),
    )
    .await;
    let spare = journal(&mut tx, on.company, "OLD").await;
    let stuck = running(&mut tx, &on, spare, start).await;
    set_journal_active(&mut tx, spare, false).await;
    let by_hand = running(&mut tx, &off, off.journal, start).await;
    tx.install_audit_schema().await.unwrap();
    tx.commit().await.unwrap();

    let mut job = as_worker(&db, &orm, worker).await;
    // three periods of `due`, and one attempt on `stuck` that keeps its reason
    let first = step(&mut job, None).await;
    assert!(first.finished);
    assert_eq!(
        counts(&first),
        (4, Some(3), Some(1)),
        "{:?}",
        progress(&mut job, &stuck).await
    );
    assert_eq!(progress(&mut job, &due).await, ("done".to_owned(), 3, None));
    for untouched in [&later, &by_hand] {
        assert_eq!(
            progress(&mut job, untouched).await,
            ("running".to_owned(), 0, None)
        );
    }
    let (state, posted, reason) = progress(&mut job, &stuck).await;
    assert_eq!((state.as_str(), posted), ("running", 0));
    assert!(reason.is_some_and(|reason| !reason.is_empty()));

    // the reason is the job's: an accountant cannot write it
    let forged = job
        .savepoint(async |tx| {
            stuck
                .with_env(tx.env())
                .write(tx, RawVals::new().set_cell("post_error", text("fine")))
                .await
        })
        .await
        .unwrap_err();
    assert!(forged.message().contains("posting job"), "{forged:?}");

    // nothing else is due: the next run only meets the refusal again
    assert_eq!(counts(&step(&mut job, None).await), (1, Some(0), Some(1)));

    // with its cause gone, the next run posts the schedule and clears the reason
    set_journal_active(&mut job, spare, true).await;
    assert_eq!(counts(&step(&mut job, None).await), (3, Some(3), Some(0)));
    assert_eq!(
        progress(&mut job, &stuck).await,
        ("done".to_owned(), 3, None)
    );
    job.rollback().await.unwrap();
}

#[test]
fn a_step_posts_at_most_its_batch_and_the_next_one_continues() {
    big_stack(batch_body);
}

async fn batch_body() {
    let (db, orm) = install().await;
    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    let main = xml_id(&mut tx, "base", "main_company").await;
    let worker = xml_id(&mut tx, "account_deferral_scheduler", "user_scheduler").await;
    tx.commit().await.unwrap();
    periods(&orm, main).await;

    let mut tx = orm.begin(SUPERUSER_ID).await.unwrap();
    auto_post(&mut tx, main, true).await;
    let changed = tx
        .execute(
            "UPDATE ir_config_parameter SET value = '2' \
             WHERE key = 'account_deferral_scheduler.post_batch'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(changed, 1, "the install creates the parameter's row");
    let b = books(&mut tx, main).await;
    let started = running(&mut tx, &b, b.journal, Date::from_ymd(2024, 1, 31).unwrap()).await;
    tx.install_audit_schema().await.unwrap();
    tx.commit().await.unwrap();

    let mut job = as_worker(&db, &orm, worker).await;
    let first = step(&mut job, None).await;
    assert!(!first.finished);
    assert_eq!(counts(&first), (2, Some(2), Some(0)));
    assert_eq!(progress(&mut job, &started).await.1, 2);

    let second = step(&mut job, Some(first.progress)).await;
    assert!(second.finished);
    assert_eq!(counts(&second), (1, Some(3), Some(0)));
    assert_eq!(
        progress(&mut job, &started).await,
        ("done".to_owned(), 3, None)
    );
    job.rollback().await.unwrap();
}
