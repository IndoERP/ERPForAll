// SPDX-License-Identifier: MIT OR Apache-2.0
//! The checks of a new project run with its first tasks in place: a constraint on `task_ids`,
//! declared by another addon, sees the tasks given with the project (or by a `default_task_ids`
//! context, or linked from existing tasks) already in the project's first unfolded stage, in a
//! batch too.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]

mod support;

use std::sync::Arc;

use erp_addon_project::ProjectProject;
use erp_sdk::prelude::*;
use erp_sdk::{Command, ValueMap};
use support::*;

erp_sdk::addon!(name = "test_project_kickoff", depends = ["project"]);

/// A rule of this test: every project starts with a task named "Kickoff" in one of its stages.
#[extend(ProjectProject, addon = "test_project_kickoff")]
struct KickoffProject {}

#[methods(ProjectProject, addon = "test_project_kickoff")]
impl KickoffProject {
    #[constrains("task_ids")]
    async fn _check_kickoff(this: &RecordSet<ProjectProject>, tx: &mut Transaction) -> Result<()> {
        let tasks = this.env().records("project.task")?;
        for id in this.as_records().ids() {
            let kickoffs = tasks
                .search_count(
                    tx,
                    &Domain::and([
                        Domain::field("project_id")?.eq(id),
                        Domain::field("name")?.eq("Kickoff"),
                        Domain::field("stage_id")?.ne(false),
                    ]),
                    None,
                )
                .await?;
            if kickoffs == 0 {
                return Err(Error::validation(
                    "A project starts with a Kickoff task in one of its stages.",
                )
                .with_fields(["task_ids"]));
            }
        }
        Ok(())
    }
}

fn named(name: &str) -> RawVals {
    RawVals::new().set_cell("name", text(name))
}

fn first_task(name: &str) -> Command {
    Command::create(task_vals(name))
}

/// The tasks of `project` as (name, stage), by name.
async fn project_tasks(tx: &mut Transaction, project: i64) -> Vec<(String, Option<i64>)> {
    tx.flush().await.unwrap();
    tx.query(
        "SELECT name, stage_id::int8 FROM project_task WHERE project_id = $1 ORDER BY name, id",
        &[&project],
    )
    .await
    .unwrap()
    .iter()
    .map(|row| (row.get(0), row.get(1)))
    .collect()
}

async fn count_projects_named(tx: &mut Transaction, name: &str) -> i64 {
    tx.flush().await.unwrap();
    tx.query(
        "SELECT count(*)::int8 FROM project_project WHERE name = $1",
        &[&name],
    )
    .await
    .unwrap()[0]
        .get(0)
}

/// Create projects on `set` inside a savepoint (a refusal leaves the transaction usable).
async fn try_create(tx: &mut Transaction, set: &Records, vals: Vec<RawVals>) -> Result<Vec<i64>> {
    let set = set.clone();
    tx.savepoint(async move |tx| {
        let created = set.create(tx, vals).await?;
        tx.flush().await?;
        Ok(created.ids())
    })
    .await
}

#[tokio::test]
async fn a_constraint_on_the_task_list_sees_the_first_tasks_in_their_stage() {
    let h = harness_with(&ADDON).await;
    let mut tx = begin(&h).await;
    templates(&mut tx).await;
    let set = projects(&tx);
    let kickoff = |id: i64| vec![("Kickoff".to_owned(), Some(id))];

    // a project given its Kickoff task: the task is in the first copied stage
    let website = try_create(
        &mut tx,
        &set,
        vec![named("Website").set_commands("task_ids", [first_task("Kickoff")])],
    )
    .await
    .unwrap_or_else(|e| panic!("a project with its Kickoff task: {e}"))[0];
    let first = stage_ids_of(&mut tx, website).await[0];
    assert_eq!(project_tasks(&mut tx, website).await, kickoff(first));

    // a project without one is refused by the constraint, and not created
    let outcome = try_create(
        &mut tx,
        &set,
        vec![named("Planning only").set_commands("task_ids", [first_task("Planning")])],
    )
    .await;
    assert_refused(outcome, "Kickoff");
    assert_eq!(count_projects_named(&mut tx, "Planning only").await, 0);

    // the Kickoff task from a default_task_ids context
    let mut kickoff_task = ValueMap::new();
    kickoff_task.insert("name".to_owned(), Value::str("Kickoff"));
    let context = (
        "default_task_ids",
        Value::list([Value::list([
            Value::Int(0),
            Value::Int(0),
            Value::Map(Arc::new(kickoff_task)),
        ])]),
    );
    let defaulted = try_create(
        &mut tx,
        &set.with_context([context]),
        vec![named("Defaulted")],
    )
    .await
    .unwrap_or_else(|e| panic!("a project with a default Kickoff task: {e}"))[0];
    let first = stage_ids_of(&mut tx, defaulted).await[0];
    assert_eq!(project_tasks(&mut tx, defaulted).await, kickoff(first));

    // the project's own stages: the Kickoff task is in the first unfolded one
    let custom = try_create(
        &mut tx,
        &set,
        vec![
            named("Custom")
                .set_commands(
                    "type_ids",
                    [
                        Command::create(
                            RawVals::new()
                                .set_cell("name", text("Parked"))
                                .set_cell("sequence", Cell::Int(1))
                                .set_cell("fold", Cell::Bool(true)),
                        ),
                        Command::create(
                            RawVals::new()
                                .set_cell("name", text("Backlog"))
                                .set_cell("sequence", Cell::Int(2)),
                        ),
                    ],
                )
                .set_commands("task_ids", [first_task("Kickoff")]),
        ],
    )
    .await
    .unwrap_or_else(|e| panic!("a project with its own stages and a Kickoff task: {e}"))[0];
    let own = stage_ids_of(&mut tx, custom).await;
    assert_eq!(
        stages_of(&mut tx, custom).await,
        [
            ("Parked".to_owned(), 1, true),
            ("Backlog".to_owned(), 2, false)
        ]
    );
    assert_eq!(project_tasks(&mut tx, custom).await, kickoff(own[1]));

    // an existing Kickoff task without a project, linked by a LINK command or by a plain list of
    // ids: it moves into the new project's first stage
    for (name, link) in [("Linked", true), ("Listed", false)] {
        let loose = task(&mut tx, task_vals("Kickoff")).await;
        let loose_id = RecId::from_real(loose).unwrap();
        let vals = if link {
            named(name).set_commands("task_ids", [Command::link(loose_id)])
        } else {
            named(name).set_cell("task_ids", Cell::Ids([loose_id].into()))
        };
        let project = try_create(&mut tx, &set, vec![vals])
            .await
            .unwrap_or_else(|e| panic!("{name}: a project linking a Kickoff task: {e}"))[0];
        let first = stage_ids_of(&mut tx, project).await[0];
        assert_eq!(
            project_tasks(&mut tx, project).await,
            kickoff(first),
            "{name}"
        );
    }

    // a batch: one project with its own stages, one with the template copies, each Kickoff task
    // in its own project's first unfolded stage
    let batch = try_create(
        &mut tx,
        &set,
        vec![
            named("Own stages")
                .set_commands(
                    "type_ids",
                    [Command::create(
                        RawVals::new()
                            .set_cell("name", text("Intake"))
                            .set_cell("sequence", Cell::Int(5)),
                    )],
                )
                .set_commands("task_ids", [first_task("Kickoff")]),
            named("Template stages").set_commands("task_ids", [first_task("Kickoff")]),
        ],
    )
    .await
    .unwrap_or_else(|e| panic!("a batch of projects with their Kickoff tasks: {e}"));
    assert_eq!(batch.len(), 2);
    assert_eq!(
        stages_of(&mut tx, batch[0]).await,
        [("Intake".to_owned(), 5, false)]
    );
    assert_eq!(stages_of(&mut tx, batch[1]).await.len(), 4);
    for id in batch {
        let first = stage_ids_of(&mut tx, id).await[0];
        assert_eq!(
            project_tasks(&mut tx, id).await,
            kickoff(first),
            "project {id}"
        );
    }

    tx.rollback().await.unwrap();
    h.cleanup().await.unwrap();
}
