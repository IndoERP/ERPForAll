// SPDX-License-Identifier: MIT OR Apache-2.0
//! Concurrent transactions: a task created in or moved into a project while the project changes
//! company, and two re-parentings that would close a subtask cycle together. Each case runs two
//! real transactions on their own connections; one of them must fail with a serialization failure
//! or a deadlock, both retried (and the retry succeeds against the other's result, or refuses the
//! cycle), never commit a task with another company than its project's, or a task among its own
//! ancestors.
//!
//! The fences run after the caller was authorized, so their locks do not come first: two
//! transactions that are both in flight (a company change of several projects and a batch task
//! creation, or two opposite re-parentings) may deadlock instead of failing with 40001. A deadlock
//! maps to the same retried error kind; the cases that wait on an uncommitted transaction assert
//! only that kind, the cases whose other transaction already committed also assert 40001.
//!
//! A transaction holds its pooled connection until it is dropped, also after commit or rollback,
//! and the testkit pool holds four: every transaction is dropped as soon as it ended.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]

mod support;

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use erp_sdk::ErrorKind;
use erp_sdk::prelude::*;
use erp_testkit::Harness;
use support::*;

struct Fixture {
    h: Harness,
    north: i64,
    south: i64,
    /// A project of North with the template stages.
    project: i64,
}

/// Two companies and a project of North, committed.
async fn fixture() -> Fixture {
    let h = harness().await;
    let mut tx = begin(&h).await;
    templates(&mut tx).await;
    let north = company(&mut tx, "North").await;
    let south = company(&mut tx, "South").await;
    let project = project_of(&mut tx, "Moving", Some(north)).await;
    tx.commit().await.unwrap();
    drop(tx);
    Fixture {
        h,
        north,
        south,
        project,
    }
}

/// Create a task and flush it, without a savepoint: a serialization error leaves the
/// transaction to the caller, who rolls it back.
async fn create_task(tx: &mut Transaction, vals: RawVals) -> Result<i64> {
    let created = create(tx, "project.task", vals).await?;
    tx.flush().await?;
    Ok(created.ids()[0])
}

/// Write `vals` on records of `model` and flush, without a savepoint.
async fn write(tx: &mut Transaction, model: &str, ids: &[i64], vals: RawVals) -> Result<()> {
    tx.env()
        .records(model)?
        .browse(ids.iter().copied())?
        .write(tx, vals)
        .await?;
    tx.flush().await
}

fn company_vals(company: i64) -> RawVals {
    RawVals::new().set_cell("company_id", Cell::Id(company))
}

fn parent_vals(parent: i64) -> RawVals {
    RawVals::new().set_cell("parent_id", Cell::Id(parent))
}

/// The other transaction already committed, so no deadlock is possible: a serialization failure.
fn assert_serialization_failure<T: std::fmt::Debug>(result: Result<T>) {
    let error = result.expect_err("the late transaction must fail with a serialization failure");
    assert_eq!(error.kind(), ErrorKind::Concurrency, "{error:?}");
    assert_eq!(error.sqlstate(), Some("40001"), "{error:?}");
}

/// Committed tasks whose company differs from their project's.
async fn mismatched_companies(h: &Harness) -> i64 {
    let mut tx = h.begin().await.unwrap();
    let count = tx
        .query(
            "SELECT count(*) FROM project_task t JOIN project_project p ON p.id = t.project_id \
             WHERE t.company_id IS DISTINCT FROM p.company_id",
            &[],
        )
        .await
        .unwrap()[0]
        .get(0);
    tx.rollback().await.unwrap();
    drop(tx);
    count
}

/// Committed tasks found among their own ancestors.
async fn tasks_in_a_cycle(h: &Harness) -> i64 {
    let mut tx = h.begin().await.unwrap();
    let count = tx
        .query(
            "WITH RECURSIVE walk(start, node, depth) AS ( \
               SELECT id, parent_id, 1 FROM project_task WHERE parent_id IS NOT NULL \
               UNION ALL \
               SELECT w.start, t.parent_id, w.depth + 1 FROM walk w \
               JOIN project_task t ON t.id = w.node \
               WHERE t.parent_id IS NOT NULL AND w.node <> w.start AND w.depth < 100 \
             ) SELECT count(DISTINCT start) FROM walk WHERE node = start",
            &[],
        )
        .await
        .unwrap()[0]
        .get(0);
    tx.rollback().await.unwrap();
    drop(tx);
    count
}

async fn committed_company(h: &Harness, task: i64) -> Cell {
    let mut tx = h.begin().await.unwrap();
    let company = cell(&mut tx, "project.task", task, "company_id").await;
    tx.rollback().await.unwrap();
    drop(tx);
    company
}

#[tokio::test]
async fn a_task_created_from_a_stale_snapshot_of_a_moved_project_must_retry() {
    let f = fixture().await;
    let (mut creator, mut mover) = f.h.begin_pair().await.unwrap();
    // the creator's snapshot still shows the project in North
    assert_eq!(
        cell(&mut creator, "project.project", f.project, "company_id").await,
        Cell::Id(f.north)
    );
    write(
        &mut mover,
        "project.project",
        &[f.project],
        company_vals(f.south),
    )
    .await
    .unwrap();
    mover.commit().await.unwrap();
    drop(mover);
    assert_serialization_failure(
        create_task(
            &mut creator,
            task_vals("Late").set_cell("project_id", Cell::Id(f.project)),
        )
        .await,
    );
    creator.rollback().await.unwrap();
    drop(creator);
    // the retry sees the move
    let mut retry = f.h.begin().await.unwrap();
    let id = create_task(
        &mut retry,
        task_vals("Late").set_cell("project_id", Cell::Id(f.project)),
    )
    .await
    .unwrap();
    retry.commit().await.unwrap();
    drop(retry);
    assert_eq!(committed_company(&f.h, id).await, Cell::Id(f.south));
    assert_eq!(mismatched_companies(&f.h).await, 0);
    f.h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_project_move_from_a_snapshot_that_misses_a_new_task_must_retry() {
    let f = fixture().await;
    let (mut mover, mut creator) = f.h.begin_pair().await.unwrap();
    // the mover's snapshot is taken before the task exists
    assert_eq!(
        cell(&mut mover, "project.project", f.project, "company_id").await,
        Cell::Id(f.north)
    );
    let id = create_task(
        &mut creator,
        task_vals("New").set_cell("project_id", Cell::Id(f.project)),
    )
    .await
    .unwrap();
    creator.commit().await.unwrap();
    drop(creator);
    assert_serialization_failure(
        write(
            &mut mover,
            "project.project",
            &[f.project],
            company_vals(f.south),
        )
        .await,
    );
    mover.rollback().await.unwrap();
    drop(mover);
    // the retry takes the task along
    let mut retry = f.h.begin().await.unwrap();
    write(
        &mut retry,
        "project.project",
        &[f.project],
        company_vals(f.south),
    )
    .await
    .unwrap();
    retry.commit().await.unwrap();
    drop(retry);
    assert_eq!(committed_company(&f.h, id).await, Cell::Id(f.south));
    assert_eq!(mismatched_companies(&f.h).await, 0);
    f.h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_task_moved_into_a_project_that_changed_company_must_retry() {
    let f = fixture().await;
    let mut setup = f.h.begin().await.unwrap();
    let loose = create_task(
        &mut setup,
        task_vals("Loose").set_cell("company_id", Cell::Id(f.north)),
    )
    .await
    .unwrap();
    setup.commit().await.unwrap();
    drop(setup);
    let (mut creator, mut mover) = f.h.begin_pair().await.unwrap();
    assert_eq!(
        cell(&mut creator, "project.project", f.project, "company_id").await,
        Cell::Id(f.north)
    );
    write(
        &mut mover,
        "project.project",
        &[f.project],
        company_vals(f.south),
    )
    .await
    .unwrap();
    mover.commit().await.unwrap();
    drop(mover);
    let into_project = || RawVals::new().set_cell("project_id", Cell::Id(f.project));
    assert_serialization_failure(
        write(&mut creator, "project.task", &[loose], into_project()).await,
    );
    creator.rollback().await.unwrap();
    drop(creator);
    let mut retry = f.h.begin().await.unwrap();
    write(&mut retry, "project.task", &[loose], into_project())
        .await
        .unwrap();
    retry.commit().await.unwrap();
    drop(retry);
    assert_eq!(committed_company(&f.h, loose).await, Cell::Id(f.south));
    assert_eq!(mismatched_companies(&f.h).await, 0);
    f.h.cleanup().await.unwrap();
}

/// Several loose tasks moved into a project in one write are moved one by one, each fencing the
/// project: a concurrent company change of the project makes the batch retry as a whole.
#[tokio::test]
async fn a_batch_move_into_a_project_that_changed_company_must_retry() {
    let f = fixture().await;
    let mut setup = f.h.begin().await.unwrap();
    let mut loose = Vec::new();
    for name in ["Loose one", "Loose two"] {
        loose.push(
            create_task(
                &mut setup,
                task_vals(name).set_cell("company_id", Cell::Id(f.north)),
            )
            .await
            .unwrap(),
        );
    }
    setup.commit().await.unwrap();
    drop(setup);
    let (mut creator, mut mover) = f.h.begin_pair().await.unwrap();
    assert_eq!(
        cell(&mut creator, "project.project", f.project, "company_id").await,
        Cell::Id(f.north)
    );
    write(
        &mut mover,
        "project.project",
        &[f.project],
        company_vals(f.south),
    )
    .await
    .unwrap();
    mover.commit().await.unwrap();
    drop(mover);
    let into_project = || RawVals::new().set_cell("project_id", Cell::Id(f.project));
    assert_serialization_failure(write(&mut creator, "project.task", &loose, into_project()).await);
    creator.rollback().await.unwrap();
    drop(creator);
    let mut retry = f.h.begin().await.unwrap();
    write(&mut retry, "project.task", &loose, into_project())
        .await
        .unwrap();
    retry.commit().await.unwrap();
    drop(retry);
    for id in &loose {
        assert_eq!(
            committed_company(&f.h, *id).await,
            Cell::Id(f.south),
            "{id}"
        );
    }
    assert_eq!(mismatched_companies(&f.h).await, 0);
    f.h.cleanup().await.unwrap();
}

/// A creation that waits behind an uncommitted project move fails when the move commits; the unit
/// of work runs again and the task lands in the project's new company.
#[tokio::test]
async fn a_blocked_task_creation_is_retried_and_lands_in_the_new_company() {
    let f = fixture().await;
    let mut holder = f.h.begin().await.unwrap();
    write(
        &mut holder,
        "project.project",
        &[f.project],
        company_vals(f.south),
    )
    .await
    .unwrap();
    let attempts = AtomicUsize::new(0);
    let (started, mut first_attempt) = tokio::sync::mpsc::unbounded_channel();
    let project = f.project;
    let (created, ()) = tokio::join!(
        f.h.run(async |tx| {
            let attempt = attempts.fetch_add(1, Ordering::SeqCst);
            // takes the snapshot: the first attempt still sees the project in North
            let pid = erp_testkit::backend_pid(tx).await.unwrap();
            if attempt == 0 {
                started.send(pid).unwrap();
            }
            create_task(
                tx,
                task_vals("Blocked").set_cell("project_id", Cell::Id(project)),
            )
            .await
        }),
        async {
            let pid = tokio::time::timeout(Duration::from_secs(10), first_attempt.recv())
                .await
                .expect("the first attempt did not start")
                .expect("the attempt channel closed");
            erp_testkit::wait_until_blocked(&f.h, pid, Duration::from_secs(10))
                .await
                .unwrap();
            holder.commit().await.unwrap();
        }
    );
    let id = created.unwrap();
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    let mut tx = f.h.begin().await.unwrap();
    let blocked: i64 = tx
        .query(
            "SELECT count(*) FROM project_task WHERE name = 'Blocked'",
            &[],
        )
        .await
        .unwrap()[0]
        .get(0);
    tx.rollback().await.unwrap();
    drop(tx);
    assert_eq!(blocked, 1);
    assert_eq!(committed_company(&f.h, id).await, Cell::Id(f.south));
    assert_eq!(mismatched_companies(&f.h).await, 0);
    f.h.cleanup().await.unwrap();
}

/// Loose tasks with the given names, committed: their ids in order.
async fn loose_tasks(h: &Harness, names: &[&str]) -> Vec<i64> {
    let mut tx = begin(h).await;
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        ids.push(create_task(&mut tx, task_vals(name)).await.unwrap());
    }
    tx.commit().await.unwrap();
    drop(tx);
    ids
}

#[tokio::test]
async fn two_concurrent_parent_edits_never_close_a_cycle() {
    let h = harness().await;
    let ids = loose_tasks(&h, &["A", "B"]).await;
    let (a, b) = (ids[0], ids[1]);
    let (mut first, mut second) = h.begin_pair().await.unwrap();
    // the second's snapshot shows A without a parent
    assert_eq!(
        cell(&mut second, "project.task", a, "parent_id").await,
        Cell::Null
    );
    write(&mut first, "project.task", &[a], parent_vals(b))
        .await
        .unwrap();
    first.commit().await.unwrap();
    drop(first);
    assert_serialization_failure(write(&mut second, "project.task", &[b], parent_vals(a)).await);
    second.rollback().await.unwrap();
    drop(second);
    // the retry sees A under B and refuses the cycle
    let mut retry = h.begin().await.unwrap();
    assert_refused(
        try_write(&mut retry, "project.task", &[b], parent_vals(a)).await,
        "subtask",
    );
    retry.rollback().await.unwrap();
    drop(retry);
    assert_eq!(tasks_in_a_cycle(&h).await, 0);
    h.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_parent_edit_conflicts_with_an_edit_higher_up_the_chain() {
    let h = harness().await;
    let ids = loose_tasks(&h, &["G", "P", "X", "Y"]).await;
    let (g, p, x, y) = (ids[0], ids[1], ids[2], ids[3]);
    let mut setup = h.begin().await.unwrap();
    write(&mut setup, "project.task", &[p], parent_vals(g))
        .await
        .unwrap();
    write(&mut setup, "project.task", &[y], parent_vals(x))
        .await
        .unwrap();
    setup.commit().await.unwrap();
    drop(setup);
    // G <- P and X <- Y; the first puts X under P, the second G under Y: together a cycle
    let (mut first, mut second) = h.begin_pair().await.unwrap();
    assert_eq!(
        cell(&mut second, "project.task", x, "parent_id").await,
        Cell::Null
    );
    write(&mut first, "project.task", &[x], parent_vals(p))
        .await
        .unwrap();
    first.commit().await.unwrap();
    drop(first);
    assert_serialization_failure(write(&mut second, "project.task", &[g], parent_vals(y)).await);
    second.rollback().await.unwrap();
    drop(second);
    let mut retry = h.begin().await.unwrap();
    assert_refused(
        try_write(&mut retry, "project.task", &[g], parent_vals(y)).await,
        "subtask",
    );
    retry.rollback().await.unwrap();
    drop(retry);
    assert_eq!(tasks_in_a_cycle(&h).await, 0);
    h.cleanup().await.unwrap();
}

/// Two opposite re-parentings in flight together: one holds A under B uncommitted while a unit of
/// work puts B under A. The unit of work waits on the holder's rows and fails once the holder
/// commits (a serialization failure, or a deadlock when both wait); it runs again, and the retry
/// refuses the cycle.
#[tokio::test]
async fn overlapping_opposite_parent_edits_retry_and_refuse_the_cycle() {
    let h = harness().await;
    let ids = loose_tasks(&h, &["A", "B"]).await;
    let (a, b) = (ids[0], ids[1]);
    let mut holder = h.begin().await.unwrap();
    write(&mut holder, "project.task", &[a], parent_vals(b))
        .await
        .unwrap();
    let attempts = AtomicUsize::new(0);
    let first_error = Mutex::new(None);
    let (started, mut first_attempt) = tokio::sync::mpsc::unbounded_channel();
    let (outcome, ()) = tokio::join!(
        h.run(async |tx| {
            let attempt = attempts.fetch_add(1, Ordering::SeqCst);
            // takes the snapshot: the first attempt still sees A without a parent
            let pid = erp_testkit::backend_pid(tx).await.unwrap();
            if attempt == 0 {
                started.send(pid).unwrap();
            }
            let result = write(tx, "project.task", &[b], parent_vals(a)).await;
            if attempt == 0
                && let Err(error) = &result
            {
                *first_error.lock().unwrap() = Some(error.kind());
            }
            result
        }),
        async {
            let pid = tokio::time::timeout(Duration::from_secs(10), first_attempt.recv())
                .await
                .expect("the first attempt did not start")
                .expect("the attempt channel closed");
            erp_testkit::wait_until_blocked(&h, pid, Duration::from_secs(10))
                .await
                .unwrap();
            holder.commit().await.unwrap();
        }
    );
    assert!(
        attempts.load(Ordering::SeqCst) >= 2,
        "the unit of work was not retried"
    );
    assert_eq!(
        *first_error.lock().unwrap(),
        Some(ErrorKind::Concurrency),
        "the first attempt must fail with a retried error"
    );
    let Err(erp_testkit::HarnessError::Orm(error)) = outcome else {
        panic!("the retry must refuse the cycle: {outcome:?}");
    };
    assert_refused(Err::<(), _>(error), "subtask");
    assert_eq!(tasks_in_a_cycle(&h).await, 0);
    h.cleanup().await.unwrap();
}
