// SPDX-License-Identifier: MIT OR Apache-2.0
//! Installing `project` without demo data: the four template stages exist and belong to no
//! project, no project exists, the access rows are the declared ones, the root menu sits at
//! sequence 55 with Overview as its first entry, and a new project gets its own copies of the
//! template stages in board order. A project created or imported with its first task, given or
//! from a `default_task_ids` action context, starts that task in its first stage; an explicitly
//! empty task list wins over that default. The stage form shows a saved stage's project
//! read-only.

use erp_fields::{Cell, Value};
use erp_modules::InitOptions;
use erp_orm::{Command, Context, SUPERUSER_ID};
use erp_sdk::ValueMap;
use erp_testkit::TestDb;

use crate::support::{
    TEMPLATE_STAGES, cell, cloned_installed, create, get_view, ids, kickoff_context, load_args,
    loaded_id, named, project_module, rpc, rpc_on, run, stages_of, system_for_pool,
    tasks_with_stage, template_stages, xid,
};

/// The restriction row of the stages: a stage is reachable when it is a template or its project is.
const STAGE_SCOPE_DOMAIN: &str =
    "['|', ('project_id', '=', False), ('project_id', 'access', 'read')]";

fn manifest_version() -> &'static str {
    include_str!("../../../../addons/project/manifest.toml")
        .lines()
        .find_map(|line| line.strip_prefix("version = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap()
}

/// The declared access rows of the addon as `(external id, group, operation, domain)`.
async fn declared_access(client: &tokio_postgres::Client) -> Vec<(String, String, String, String)> {
    client
        .query(
            "SELECT x.name::text, coalesce(g.module || '.' || g.name, '-')::text, \
             a.operation::text, coalesce(a.domain, '')::text \
             FROM ir_access a \
             JOIN ir_model_data x ON x.model = 'ir.access' AND x.res_id = a.id AND x.module = 'project' \
             LEFT JOIN ir_model_data g ON g.model = 'res.groups' AND g.res_id = a.group_id \
             ORDER BY x.name",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3)))
        .collect()
}

#[test]
fn project_installs_template_stages_access_and_menus() {
    run(|| async {
        let db = TestDb::create().await.unwrap();
        let system = system_for_pool(db.pool().clone());
        let init = Box::pin(system.initialize(InitOptions::new().with_skip_auto_install(true)))
            .await
            .unwrap();
        let env = init.orm.env(SUPERUSER_ID, Context::new());
        let outcome = Box::pin(system.button_immediate_install(&env, &[project_module()]))
            .await
            .unwrap();
        assert!(outcome.post_commit.is_clean(), "{:?}", outcome.post_commit);
        assert!(
            outcome.data_notices.is_empty(),
            "install notices: {:?}",
            outcome.data_notices
        );
        let client = db.client().await.unwrap();

        // The installed version is the manifest's.
        let installed: String = client
            .query_one(
                "SELECT latest_version FROM ir_module_module WHERE name = 'project'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(installed, manifest_version());

        // The template stages: the four external ids, in board order, with no project; and no
        // project (hence no copied stage) exists after a plain install.
        let templates: Vec<(String, String, i32, bool, bool)> = client
            .query(
                "SELECT coalesce(x.name, '-')::text, t.name::text, t.sequence, \
                 coalesce(t.fold, false), t.project_id IS NULL \
                 FROM project_task_type t \
                 LEFT JOIN ir_model_data x ON x.model = 'project.task.type' AND x.res_id = t.id \
                 AND x.module = 'project' \
                 ORDER BY t.sequence, t.id",
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3), row.get(4)))
            .collect();
        let expected: Vec<(String, String, i32, bool, bool)> = TEMPLATE_STAGES
            .iter()
            .map(|(xmlid, name, sequence, fold)| {
                (
                    (*xmlid).to_owned(),
                    (*name).to_owned(),
                    *sequence,
                    *fold,
                    true,
                )
            })
            .collect();
        assert_eq!(templates, expected, "template stages");
        let projects: i64 = client
            .query_one("SELECT count(*) FROM project_project", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(projects, 0, "a plain install creates no project");

        // The declared access rows: users read and update projects, work on tasks without
        // deleting them, read stages and read and create tags (D7); managers do everything; the
        // stages of a project follow the project's own readability.
        let row = |xmlid: &str, group: &str, operation: &str, domain: &str| {
            (
                xmlid.to_owned(),
                group.to_owned(),
                operation.to_owned(),
                domain.to_owned(),
            )
        };
        assert_eq!(
            declared_access(&client).await,
            [
                row(
                    "access_project_project_manager",
                    "project.group_project_manager",
                    "crud",
                    ""
                ),
                row(
                    "access_project_project_user",
                    "project.group_project_user",
                    "ru",
                    ""
                ),
                row(
                    "access_project_tags_manager",
                    "project.group_project_manager",
                    "crud",
                    ""
                ),
                row(
                    "access_project_tags_user",
                    "project.group_project_user",
                    "cr",
                    ""
                ),
                row(
                    "access_project_task_manager",
                    "project.group_project_manager",
                    "crud",
                    ""
                ),
                row(
                    "access_project_task_type_manager",
                    "project.group_project_manager",
                    "crud",
                    ""
                ),
                row(
                    "access_project_task_type_scope",
                    "-",
                    "crud",
                    STAGE_SCOPE_DOMAIN
                ),
                row(
                    "access_project_task_type_user",
                    "project.group_project_user",
                    "r",
                    ""
                ),
                row(
                    "access_project_task_user",
                    "project.group_project_user",
                    "cru",
                    ""
                ),
            ]
        );

        // The root menu: sequence 55, the app icon, and Overview as its first entry.
        let root = xid(&client, "project", "menu_project_root").await;
        let (sequence, icon): (i32, Option<String>) = client
            .query_one(
                "SELECT sequence, web_icon::text FROM ir_ui_menu WHERE id = $1::int8",
                &[&root],
            )
            .await
            .map(|row| (row.get(0), row.get(1)))
            .unwrap();
        assert_eq!(sequence, 55, "root menu sequence (D10)");
        assert_eq!(icon.as_deref(), Some("lucide:folder-kanban"));
        let children: Vec<String> = client
            .query(
                "SELECT coalesce(x.name, '-')::text FROM ir_ui_menu m \
                 LEFT JOIN ir_model_data x ON x.model = 'ir.ui.menu' AND x.res_id = m.id \
                 WHERE m.parent_id = $1::int8 ORDER BY m.sequence, m.id",
                &[&root],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(
            children.first().map(String::as_str),
            Some("menu_project_overview"),
            "Overview opens the app: {children:?}"
        );

        // A new project gets its own copies of the four template stages, in order; a batch of
        // two gets two separate sets; the templates stay as they were.
        let mut tx = outcome.orm.begin(SUPERUSER_ID).await.unwrap();
        let created = tx
            .env()
            .records("project.project")
            .unwrap()
            .create(&mut tx, vec![named("First"), named("Second")])
            .await
            .unwrap()
            .ids();
        assert_eq!(created.len(), 2);
        let mut copied = Vec::new();
        for project in &created {
            let stages = ids(&cell(&mut tx, "project.project", *project, "type_ids").await);
            assert_eq!(stages.len(), 4, "project {project} stages: {stages:?}");
            for stage in &stages {
                assert_eq!(
                    cell(&mut tx, "project.task.type", *stage, "project_id").await,
                    Cell::Id(*project),
                    "stage {stage} belongs to its project"
                );
            }
            copied.extend(stages);
        }
        tx.commit().await.unwrap();
        drop(tx);
        let mut unique = copied.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 8, "every project has its own stages");
        for project in &created {
            assert_eq!(
                stages_of(&client, *project).await,
                template_stages(),
                "project {project} stages copy the templates"
            );
        }
        let templates_left: i64 = client
            .query_one(
                "SELECT count(*) FROM project_task_type WHERE project_id IS NULL",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(templates_left, 4, "the templates are copied, not moved");

        drop(outcome);
        drop(init);
        drop(system);
        drop(client);
        db.cleanup().await.unwrap();
    });
}

/// A project created or imported together with its first task: the task starts in the first
/// stage of the project's own copy of the template stages, as a task created afterwards does.
#[test]
fn a_project_imported_with_its_first_task_starts_it_in_the_first_stage() {
    run(|| async {
        let (db, installed) = cloned_installed().await;
        let client = db.client().await.unwrap();
        // the first template stage in board order, unfolded
        let (_, first, _, folded) = TEMPLATE_STAGES[0];
        assert!(!folded);

        // one ORM create with a task create command
        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let created = create(
            &mut tx,
            "project.project",
            named("Created With A Task")
                .set_commands("task_ids", [Command::create(named("Created First Task"))]),
        )
        .await;
        tx.commit().await.unwrap();
        drop(tx);

        // one import of a project and its first task, as the Import screen sends it
        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let answer = rpc(
            &mut tx,
            "project.project",
            "load",
            ValueMap::from_iter([
                (
                    "fields".into(),
                    Value::list([Value::str("name"), Value::str("task_ids/name")]),
                ),
                (
                    "data".into(),
                    Value::list([Value::list([
                        Value::str("Imported With A Task"),
                        Value::str("Imported First Task"),
                    ])]),
                ),
            ]),
        )
        .await
        .unwrap_or_else(|e| panic!("load: {e}"));
        assert_eq!(answer["messages"], serde_json::json!([]), "{answer}");
        let imported = answer["ids"]
            .as_array()
            .and_then(|ids| match ids.as_slice() {
                [id] => id.as_i64(),
                _ => None,
            })
            .unwrap_or_else(|| panic!("one imported project: {answer}"));
        tx.commit().await.unwrap();
        drop(tx);

        // a task created afterwards, for comparison
        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        create(
            &mut tx,
            "project.task",
            named("Later Task").set_cell("project_id", Cell::Id(created)),
        )
        .await;
        tx.commit().await.unwrap();
        drop(tx);

        for (project, task) in [
            (created, "Created First Task"),
            (imported, "Imported First Task"),
        ] {
            assert_eq!(
                stages_of(&client, project).await,
                template_stages(),
                "project {project} has its own copy of the template stages"
            );
            let tasks = tasks_with_stage(&client, project).await;
            let row = tasks
                .iter()
                .find(|(name, ..)| name == task)
                .unwrap_or_else(|| panic!("{task} in project {project}: {tasks:?}"));
            assert_eq!(
                row,
                &(task.to_owned(), Some(first.to_owned()), Some(project), true),
                "{task} starts in the project's first stage, with its stage time"
            );
        }
        let later = tasks_with_stage(&client, created).await;
        let created_first = later.iter().find(|(name, ..)| name == "Created First Task");
        let later_task = later.iter().find(|(name, ..)| name == "Later Task");
        assert_eq!(
            created_first.map(|(_, stage, project, _)| (stage, project)),
            later_task.map(|(_, stage, project, _)| (stage, project)),
            "the first task and a later task start in the same stage: {later:?}"
        );

        drop(installed);
        drop(client);
        db.cleanup().await.unwrap();
    });
}

/// The maintainer's case: an action context `default_task_ids = [[0, 0, {"name": "Kickoff"}]]`
/// and a project given by name only, created through the ORM and imported. The default first task
/// is created after the project's stages, in the same base create, as an explicit one is, and
/// starts in the project's own "New".
#[test]
fn a_default_first_task_starts_in_the_first_stage_on_create_and_import() {
    run(|| async {
        let (db, installed) = cloned_installed().await;
        let client = db.client().await.unwrap();
        let (_, first, _, folded) = TEMPLATE_STAGES[0];
        assert!(!folded);

        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let created = tx
            .env()
            .records("project.project")
            .unwrap()
            .with_context([kickoff_context()])
            .create(&mut tx, vec![named("Default Created")])
            .await
            .unwrap_or_else(|e| panic!("create under default_task_ids: {e}"))
            .ids()[0];
        tx.commit().await.unwrap();
        drop(tx);

        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let set = tx
            .env()
            .records("project.project")
            .unwrap()
            .with_context([kickoff_context()]);
        let answer = rpc_on(
            &mut tx,
            set,
            "load",
            load_args(&["name"], &[&["Default Imported"]]),
        )
        .await
        .unwrap_or_else(|e| panic!("load under default_task_ids: {e}"));
        let imported = loaded_id(&answer);
        tx.commit().await.unwrap();
        drop(tx);

        for project in [created, imported] {
            assert_eq!(
                stages_of(&client, project).await,
                template_stages(),
                "project {project} has its own copy of the template stages"
            );
            assert_eq!(
                tasks_with_stage(&client, project).await,
                [(
                    "Kickoff".to_owned(),
                    Some(first.to_owned()),
                    Some(project),
                    true
                )],
                "project {project}: one Kickoff in its own first stage, with its stage time"
            );
        }

        drop(installed);
        drop(client);
        db.cleanup().await.unwrap();
    });
}

/// Under the same context, an explicitly empty task list is the user's choice: an empty command
/// list, a `CLEAR`, and an import whose task column is empty give a project without a task, and
/// the project still gets its stages.
#[test]
fn an_explicit_empty_task_list_wins_over_the_default_first_task() {
    run(|| async {
        let (db, installed) = cloned_installed().await;
        let client = db.client().await.unwrap();
        let mut projects = Vec::new();

        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let created = tx
            .env()
            .records("project.project")
            .unwrap()
            .with_context([kickoff_context()])
            .create(
                &mut tx,
                vec![
                    named("Empty Commands").set_commands("task_ids", []),
                    named("Cleared").set_commands("task_ids", [Command::Clear]),
                ],
            )
            .await
            .unwrap_or_else(|e| panic!("create with an empty task list: {e}"))
            .ids();
        projects.extend(created);
        tx.commit().await.unwrap();
        drop(tx);

        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let set = tx
            .env()
            .records("project.project")
            .unwrap()
            .with_context([kickoff_context()]);
        let answer = rpc_on(
            &mut tx,
            set,
            "load",
            load_args(
                &["name", "task_ids/name"],
                &[&["Imported Without Task", ""]],
            ),
        )
        .await
        .unwrap_or_else(|e| panic!("load with an empty task cell: {e}"));
        projects.push(loaded_id(&answer));
        tx.commit().await.unwrap();
        drop(tx);

        assert_eq!(projects.len(), 3);
        for project in projects {
            assert_eq!(
                tasks_with_stage(&client, project).await,
                [],
                "project {project} has no task"
            );
            assert_eq!(
                stages_of(&client, project).await,
                template_stages(),
                "project {project} has its own copy of the template stages"
            );
        }

        drop(installed);
        drop(client);
        db.cleanup().await.unwrap();
    });
}

/// A saved stage keeps its project: the stage form served by `get_views` makes `project_id`
/// read-only once the record has an id, and leaves the name editable.
#[test]
fn a_saved_stage_shows_its_project_read_only() {
    run(|| async {
        let (db, installed) = cloned_installed().await;
        let client = db.client().await.unwrap();
        let form = xid(&client, "project", "project_task_type_view_form").await;
        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let served = get_view(&mut tx, "project.task.type", form, "form")
            .await
            .unwrap_or_else(|e| panic!("get_views of the stage form: {e}"));
        tx.rollback().await.unwrap();
        drop(tx);
        let view = &served["views"][0];
        let node = |name: &str| {
            view["nodes"]
                .as_array()
                .unwrap_or_else(|| panic!("no nodes: {view}"))
                .iter()
                .find(|node| node["field"]["name"] == name)
                .unwrap_or_else(|| panic!("the stage form shows {name}: {view}"))
                .clone()
        };
        let project = node("project_id");
        let readonly = &project["modifiers"]["readonly"];
        assert_eq!(readonly["schema"], 1, "project_id readonly: {project}");
        assert_eq!(
            readonly["nodes"][0]["name"], "id",
            "project_id is read-only on the record's id: {project}"
        );
        assert_eq!(
            node("name")["modifiers"]["readonly"],
            serde_json::Value::Null,
            "the stage name stays editable"
        );
        assert!(
            node("id")["modifiers"]["invisible"] != serde_json::Value::Null,
            "the id the modifier reads is hidden"
        );

        drop(installed);
        drop(client);
        db.cleanup().await.unwrap();
    });
}

#[test]
fn a_standalone_task_uses_the_saved_project_before_selecting_its_first_stage() {
    run(|| async {
        let (db, installed) = cloned_installed().await;
        let mut tx = installed.begin(SUPERUSER_ID).await.unwrap();
        let project = create(&mut tx, "project.project", named("Saved project")).await;
        let rows = tx.execute(
            "INSERT INTO ir_default (field_id, json_value) SELECT id, $1 FROM ir_model_fields WHERE model='project.task' AND name='project_id'",
            &[&project.to_string()],
        ).await.unwrap();
        assert_eq!(rows, 1);
        let task = create(&mut tx, "project.task", named("Defaulted")).await;
        let loose = create(
            &mut tx,
            "project.task",
            named("Loose").set_cell("project_id", Cell::Null),
        )
        .await;
        assert_eq!(
            cell(&mut tx, "project.task", task, "project_id").await,
            Cell::Id(project)
        );
        let expected = tx.query("SELECT id FROM project_task_type WHERE project_id=$1 AND NOT fold ORDER BY sequence,id LIMIT 1", &[&project]).await.unwrap();
        assert_eq!(
            cell(&mut tx, "project.task", task, "stage_id").await,
            Cell::Id(expected[0].get(0))
        );
        assert_eq!(
            cell(&mut tx, "project.task", loose, "project_id").await,
            Cell::Null
        );
        assert_eq!(
            cell(&mut tx, "project.task", loose, "stage_id").await,
            Cell::Null
        );
        tx.rollback().await.unwrap();
        drop(tx);
        drop(installed);
        db.cleanup().await.unwrap();
    });
}
