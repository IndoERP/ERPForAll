// SPDX-License-Identifier: MIT OR Apache-2.0
//! `project.project`: a body of work for a customer, split into tasks that move through the
//! project's own stages.

use erp_sdk::prelude::*;
use erp_sdk::{Operation, SearchOptions, ValueMap};

use crate::counts::{as_field, count_by};
use crate::{CLOSED_STATES, MailActivityMixin, MailThread};

/// A project. A project with a company is seen only in that company; a project without one is
/// shared by every company.
#[model(
    name = "project.project",
    description = "Project",
    inherit = [MailThread, MailActivityMixin],
    order = "sequence, name, id",
    company_access = direct(field = "company_id", branch = "exact", empty = "allow")
)]
pub struct ProjectProject {
    /// Project name.
    #[field(char, required = true, index = true, string = "Name")]
    pub name: Option<Arc<str>>,
    /// What the project is about.
    #[field(html, string = "Description")]
    pub description: Option<Arc<str>>,
    /// Archived projects leave the default lists and boards.
    #[field(boolean, default = true, string = "Active")]
    pub active: bool,
    /// Display order.
    #[field(integer, default = 10, string = "Sequence")]
    pub sequence: i32,
    /// Colour of the project card: an index into the client's palette, 0 is no colour.
    #[field(integer, default = 0, string = "Color")]
    pub color: i32,
    /// The customer the work is for.
    #[field(
        many2one,
        comodel = "res.partner",
        ondelete = "set null",
        index = true,
        tracking = true,
        string = "Customer"
    )]
    pub partner_id: Option<RecId>,
    /// The person responsible for the project.
    #[field(
        many2one,
        comodel = "res.users",
        ondelete = "set null",
        index = true,
        tracking = true,
        string = "Project Manager"
    )]
    pub user_id: Option<RecId>,
    /// Labels.
    #[field(many2many, comodel = "project.tags", string = "Tags")]
    pub tag_ids: Vec<RecId>,
    /// Planned start.
    #[field(date, string = "Start Date")]
    pub date_start: Option<Date>,
    /// Planned end.
    #[field(date, string = "End Date")]
    pub date: Option<Date>,
    /// Empty: the project is shared by every company.
    #[field(many2one, comodel = "res.company", index = true, string = "Company")]
    pub company_id: Option<RecId>,
    /// The project's tasks.
    #[field(
        one2many,
        comodel = "project.task",
        inverse_name = "project_id",
        string = "Tasks"
    )]
    pub task_ids: Vec<RecId>,
    /// The project's own stages, copied from the template stages when the project is created. A
    /// copy of the project gets copies of these stages.
    #[field(
        one2many,
        comodel = "project.task.type",
        inverse_name = "project_id",
        copy = true,
        string = "Stages"
    )]
    pub type_ids: Vec<RecId>,
    /// Active tasks of the project the user may read.
    #[field(integer, compute = "_compute_task_counts", string = "Task Count")]
    pub task_count: i32,
    /// Active tasks the user may read that are neither done nor cancelled.
    #[field(integer, compute = "_compute_task_counts", string = "Open Tasks")]
    pub open_task_count: i32,
}

/// The fields a template stage passes to its copies.
const STAGE_COPY_FIELDS: [&str; 4] = ["name", "sequence", "fold", "description"];

/// Whether project values give stages of their own. No commands, an empty command list (what a
/// form sends for a project whose stage page was left alone) and commands that only clear the
/// list give none: the project then gets copies of the template stages. A plain list of stage
/// ids (typed values set the field to a `Vec<RecId>`) is a `SET`, as the base create reads it:
/// stages of its own when not empty; NULL is a `CLEAR`.
fn gives_stages(vals: &RawVals) -> bool {
    if let Some(Cell::Ids(ids)) = vals.get("type_ids") {
        return !ids.is_empty();
    }
    vals.commands("type_ids").is_some_and(|commands| {
        commands.iter().any(|command| match command {
            Command::Clear => false,
            Command::Set(ids) => !ids.is_empty(),
            _ => true,
        })
    })
}

/// Give each of `projects` its own copies of the template stages, in board order. Without
/// template stages the projects get none.
async fn copy_template_stages(env: &Env, tx: &mut Transaction, projects: &[i64]) -> Result<()> {
    if projects.is_empty() {
        return Ok(());
    }
    let stages = env.records("project.task.type")?;
    let templates = stages
        .search_with(
            tx,
            &Domain::field("project_id")?.eq(false),
            &SearchOptions::new()
                .order("sequence, id")
                .fetch_fields(STAGE_COPY_FIELDS),
        )
        .await?;
    if templates.is_empty() {
        return Ok(());
    }
    let mut rows: Vec<Vec<Cell>> = Vec::with_capacity(templates.len());
    for template in templates.iter() {
        let mut row = Vec::with_capacity(STAGE_COPY_FIELDS.len());
        for field in STAGE_COPY_FIELDS {
            row.push(template.cell(tx, field).await?);
        }
        rows.push(row);
    }
    let mut copies = Vec::with_capacity(projects.len() * rows.len());
    for project in projects {
        for row in &rows {
            let mut vals = RawVals::new().set_cell("project_id", Cell::Id(*project));
            for (field, value) in STAGE_COPY_FIELDS.iter().zip(row) {
                vals.insert((*field).into(), value.clone());
            }
            copies.push(vals);
        }
    }
    stages.create(tx, copies).await?;
    Ok(())
}

/// Whether `vals` give `field`: a cell, or a command list even when it is empty. A given field
/// gets no default, as in the base create.
fn is_given(vals: &RawVals, field: &str) -> bool {
    vals.contains(field) || vals.commands(field).is_some()
}

/// The commands of an x2many default `value` of the projects' `field`, as the base create turns
/// a default into commands: an empty `SET` adds nothing.
fn default_commands(
    projects: &Records,
    comodel: &str,
    field: &str,
    value: &Value,
) -> Result<Vec<Command>> {
    let comodel = projects.env().records(comodel)?;
    let mut commands = projects.commands_from_value(&comodel, field, value)?;
    commands.retain(|command| !matches!(command, Command::Set(ids) if ids.is_empty()));
    Ok(commands)
}

/// The defaults of the fields among `fields` that some value set does not give, in one
/// `default_get` per call; empty when every value set gives them all.
async fn defaults_of(
    projects: &Records,
    tx: &mut Transaction,
    vals_list: &[RawVals],
    fields: &[&str],
) -> Result<ValueMap> {
    let missing: Vec<&str> = fields
        .iter()
        .copied()
        .filter(|field| vals_list.iter().any(|vals| !is_given(vals, field)))
        .collect();
    if missing.is_empty() {
        return Ok(ValueMap::new());
    }
    projects.default_get(tx, &missing).await
}

/// Put the default stages (a `default_type_ids` action context, a saved default) of `defaults`
/// into the value sets that give no `type_ids`, so they count as the project's own stages and
/// replace the template copies. The base create applies them as it applies given stages.
fn apply_stage_defaults(
    projects: &Records,
    defaults: &ValueMap,
    vals_list: &mut [RawVals],
) -> Result<()> {
    let Some(value) = defaults.get("type_ids") else {
        return Ok(());
    };
    let commands = default_commands(projects, "project.task.type", "type_ids", value)?;
    if commands.is_empty() {
        return Ok(());
    }
    for vals in vals_list
        .iter_mut()
        .filter(|vals| !is_given(vals, "type_ids"))
    {
        vals.insert_commands("type_ids".into(), commands.clone());
    }
    Ok(())
}

/// Take the first tasks out of every value set, one command list per value set (empty: no
/// task), and leave an empty command list under `task_ids` in their place, so the base create
/// neither adds them before the project has its stages nor looks a default up for them:
///
/// - a command list, even an empty one, is kept as given;
/// - a plain list of ids (typed values set the field to a `Vec<RecId>`) is a `SET`, NULL a
///   `CLEAR`, as the base create reads them;
/// - any other cell stays for the base create, which refuses it;
/// - without `task_ids`, the default in `defaults` (a `default_task_ids` action context, a saved
///   default) becomes the value set's commands; without a default the value set is left alone.
fn defer_first_tasks(
    projects: &Records,
    defaults: &ValueMap,
    vals_list: &mut [RawVals],
) -> Result<Vec<Vec<Command>>> {
    let default = match defaults.get("task_ids") {
        Some(value) => default_commands(projects, "project.task", "task_ids", value)?,
        None => Vec::new(),
    };
    let mut deferred = Vec::with_capacity(vals_list.len());
    for vals in vals_list.iter_mut() {
        let commands = if let Some(commands) = vals.remove_commands("task_ids") {
            commands
        } else {
            match vals.remove("task_ids") {
                Some(Cell::Ids(ids)) => vec![Command::Set(ids.to_vec())],
                Some(Cell::Null) => vec![Command::Clear],
                Some(other) => {
                    vals.insert("task_ids".into(), other);
                    deferred.push(Vec::new());
                    continue;
                }
                None if default.is_empty() => {
                    deferred.push(Vec::new());
                    continue;
                }
                None => default.clone(),
            }
        };
        vals.insert_commands("task_ids".into(), Vec::new());
        deferred.push(commands);
    }
    Ok(deferred)
}

/// `env` without its `default_<field>` context keys: the project's defaults are not its tasks'.
fn without_defaults(env: &Env) -> Env {
    let mut context = env.context().clone();
    let keys: Vec<String> = context
        .extra()
        .keys()
        .filter(|key| key.starts_with("default_"))
        .cloned()
        .collect();
    for key in keys {
        context.remove(&key);
    }
    env.with_context_replaced(context)
}

/// A saved task named by a `task_ids` command; an unsaved one is refused, whatever the command.
fn saved_task(id: RecId) -> Result<RecId> {
    if id.is_new() {
        return Err(Error::validation(format!(
            "The tasks of a new project (task_ids) can only name saved tasks, not the unsaved \
             task {id:?}: create it with the project instead."
        ))
        .with_fields(["task_ids"]));
    }
    Ok(id)
}

/// Apply the deferred `task_ids` commands of new projects, one command list per project, as the
/// base create applies the one2many commands of a new record, in the caller's environment
/// without its `default_*` keys and with the caller's rights on the tasks. Nothing here writes
/// the projects.
///
/// The create-mode rules: `CREATE` collects a new task of the project; `LINK` and `SET` collect
/// links (`SET` replaces nothing on a new record) and `CLEAR` does nothing; `UPDATE`, `DELETE`
/// and `UNLINK` need a line of the project, which only a `LINK` earlier in the same list makes,
/// and `UNLINK` empties the task's project (`project_id` is `restrict`, not `cascade`). Then one
/// flush in the base's order: updates, detached tasks, deletions, one create for every new
/// task, and the links, read first and written once per project. A deletion or an unlink thus
/// runs before the link of the same task, as in the base: `[LINK(t), DELETE(t)]` fails on the
/// deleted task and `[LINK(t), UNLINK(t)]` leaves `t` linked. A command naming an unsaved task,
/// or a link to a task that does not exist, is refused first with a message naming `task_ids`.
///
/// Not reproduced from the base, because `task_ids` has no use for them: constraints of the
/// project on `task_ids`, run after the commands there (the project declares none), and the
/// field's `domain=` and `context=` (it declares neither).
async fn add_first_tasks(
    env: &Env,
    tx: &mut Transaction,
    groups: Vec<(i64, Vec<Command>)>,
) -> Result<()> {
    if groups.is_empty() {
        return Ok(());
    }
    let tasks = without_defaults(env).records("project.task")?;
    let mut to_update: Vec<(RawVals, Vec<RecId>)> = Vec::new();
    let mut to_create: Vec<RawVals> = Vec::new();
    let mut to_delete: Vec<RecId> = Vec::new();
    let mut to_detach: Vec<RecId> = Vec::new();
    let mut to_link: Vec<(i64, Vec<RecId>)> = Vec::new();
    // the project each linked task is a line of, kept up to date by the commands
    let mut lines: std::collections::HashMap<RecId, Option<i64>> = std::collections::HashMap::new();
    for (project, commands) in groups {
        let mut links: Vec<RecId> = Vec::new();
        let member = |lines: &std::collections::HashMap<RecId, Option<i64>>, id: RecId| {
            if lines.get(&id).copied().flatten() == Some(project) {
                Ok(())
            } else {
                Err(Error::validation(format!(
                    "Record project.task,{} is not a line of project.project.task_ids of the new \
                     project {project}: link it first",
                    id.get()
                ))
                .with_fields(["task_ids"]))
            }
        };
        for command in commands {
            match command {
                Command::Create(mut vals) => {
                    vals.insert("project_id".into(), Cell::Id(project));
                    to_create.push(vals);
                }
                Command::Link(id) => {
                    let id = saved_task(id)?;
                    if !links.contains(&id) {
                        links.push(id);
                    }
                    lines.insert(id, Some(project));
                }
                Command::Set(ids) => {
                    for id in ids {
                        let id = saved_task(id)?;
                        if !links.contains(&id) {
                            links.push(id);
                        }
                    }
                }
                Command::Clear => {}
                Command::Update(id, vals) => {
                    member(&lines, saved_task(id)?)?;
                    match to_update.last_mut() {
                        Some((last, ids)) if *last == vals => {
                            if !ids.contains(&id) {
                                ids.push(id);
                            }
                        }
                        _ => to_update.push((vals, vec![id])),
                    }
                }
                Command::Delete(id) => {
                    member(&lines, saved_task(id)?)?;
                    to_delete.push(id);
                    lines.insert(id, None);
                }
                Command::Unlink(id) => {
                    member(&lines, saved_task(id)?)?;
                    to_detach.push(id);
                    lines.insert(id, None);
                }
            }
        }
        if !links.is_empty() {
            to_link.push((project, links));
        }
    }
    // a linked task that does not exist is refused before anything is written, naming the field
    // (the base fails on it later, when it reads the links)
    let mut named: Vec<RecId> = to_link
        .iter()
        .flat_map(|(_, links)| links.iter().copied())
        .collect();
    named.sort_unstable_by_key(|id| id.get());
    named.dedup();
    if !named.is_empty() {
        let found = tasks.browse_ids(named.iter().copied()).exists(tx).await?;
        let found = found.rec_ids();
        let missing: Vec<i64> = named
            .iter()
            .filter(|id| !found.contains(id))
            .map(|id| id.get())
            .collect();
        if !missing.is_empty() {
            return Err(Error::missing(format!(
                "The tasks of a new project (task_ids) name tasks that do not exist or were \
                 deleted: project.task {missing:?}."
            ))
            .with_fields(["task_ids"]));
        }
    }
    for (vals, ids) in to_update {
        tasks.browse_ids(ids).write(tx, vals).await?;
    }
    if !to_detach.is_empty() {
        tasks
            .browse_ids(to_detach)
            .write(tx, RawVals::new().set_cell("project_id", Cell::Null))
            .await?;
    }
    if !to_delete.is_empty() {
        tasks.browse_ids(to_delete).unlink(tx).await?;
    }
    if !to_create.is_empty() {
        tasks.create(tx, to_create).await?;
    }
    for (project, links) in to_link {
        let linked = tasks.browse_ids(links);
        // linking a missing task fails, and the caller must be able to read it
        linked.cells(tx, "project_id").await?;
        linked
            .write(tx, RawVals::new().set_cell("project_id", Cell::Id(project)))
            .await?;
    }
    Ok(())
}

/// Publish a new row version of each project in `projects` (a no-op update of `write_date`,
/// rows locked in id order).
///
/// A task created in a project, or moved into one, reads the project's company from its snapshot;
/// a company change of the project updates the tasks its own snapshot shows. Both call this, so
/// both write the project row: under repeatable read the later of two concurrent transactions
/// fails with a serialization error (40001) and its unit of work retries against the other's
/// result, instead of committing a task with another company than its project's. Concurrent task
/// creations in one project serialize the same way.
///
/// Lock order: the callers fence after `sup.call`, so a caller that is not authorized never locks
/// a row. A company change of several projects therefore updates the project rows in the ORM's
/// order before this sorted fence, while a batch task creation only fences, in id order; two such
/// transactions in flight together may deadlock, which is retried like a serialization failure.
pub(crate) async fn fence(tx: &mut Transaction, projects: &[i64]) -> Result<()> {
    publish_row_versions(tx, PROJECT_FENCE, projects, "project").await
}

/// [`fence`] for `project_project`.
const PROJECT_FENCE: &str = "WITH locked AS (SELECT id FROM project_project \
     WHERE id = ANY($1::int8[]) ORDER BY id FOR NO KEY UPDATE) \
     UPDATE project_project p SET write_date = p.write_date FROM locked l WHERE p.id = l.id";

/// Run `sql`, an ordered lock-and-update statement like [`PROJECT_FENCE`] taking the ids as `$1`,
/// for the sorted and deduplicated `ids`; a row that does not exist (`what` names the model in
/// the error) is an invariant error.
pub(crate) async fn publish_row_versions(
    tx: &mut Transaction,
    sql: &'static str,
    ids: &[i64],
    what: &str,
) -> Result<()> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    let changed = tx.execute(sql, &[&ids]).await?;
    if usize::try_from(changed).ok() != Some(ids.len()) {
        return Err(Error::invariant(format!(
            "fencing {} {what} rows updated {changed}",
            ids.len()
        )));
    }
    Ok(())
}

#[methods(ProjectProject, addon = "project")]
impl ProjectProject {
    /// Create the projects, then give every project whose values carry no stages its own copies
    /// of the template stages, in board order (without template stages the project starts with
    /// none), and only then add the tasks given with the project, so each starts in the
    /// project's first unfolded stage as a task created afterwards does.
    ///
    /// The tasks wait whether the values give them or the defaults do (a `default_task_ids`
    /// action context, a saved default): a value set without `task_ids` takes the default here,
    /// and a value set with one, even an empty list or a `CLEAR`, keeps it and gets no default.
    /// Stages from the defaults (`default_type_ids`) are the project's own and replace the
    /// template copies. The tasks are then added as the base create adds one2many lines, with
    /// the caller's rights on the tasks and without the project's `default_*` context keys
    /// (see [`add_first_tasks`]); nothing writes the new project, so creating a project with its
    /// first task needs no update right on projects.
    #[method(override)]
    async fn create(
        this: &RecordSet<ProjectProject>,
        tx: &mut Transaction,
        mut vals_list: Vec<RawVals>,
        sup: Super,
    ) -> Result<Records> {
        let projects = this.as_records();
        // nothing below runs for a caller who may not create projects (the model right only: an
        // empty set has no record to check)
        projects
            .browse_ids(Vec::<RecId>::new())
            .check_access(tx, Operation::Create)
            .await?;
        let defaults = defaults_of(projects, tx, &vals_list, &["type_ids", "task_ids"]).await?;
        apply_stage_defaults(projects, &defaults, &mut vals_list)?;
        let wants_templates: Vec<bool> = vals_list.iter().map(|vals| !gives_stages(vals)).collect();
        // the tasks wait until the project has its stages
        let first_tasks = defer_first_tasks(projects, &defaults, &mut vals_list)?;
        let env = this.env();
        tx.savepoint(async move |tx| {
            let created: Records = sup.call(tx, projects, (vals_list,)).await?;
            let ids = created.ids();
            if ids.len() != wants_templates.len() {
                return Err(Error::invariant(format!(
                    "project create returned {} records for {} value sets",
                    ids.len(),
                    wants_templates.len()
                )));
            }
            let targets: Vec<i64> = ids
                .iter()
                .zip(&wants_templates)
                .filter(|(_, wants)| **wants)
                .map(|(id, _)| *id)
                .collect();
            copy_template_stages(env, tx, &targets).await?;
            let groups: Vec<(i64, Vec<Command>)> = ids
                .into_iter()
                .zip(first_tasks)
                .filter(|(_, commands)| !commands.is_empty())
                .collect();
            add_first_tasks(env, tx, groups).await?;
            Ok(created)
        })
        .await
    }

    /// Write the projects; a new company is passed on to every task of the projects, archived
    /// ones and the ones the caller may not see included, so the tasks stay visible exactly where
    /// their project is. The project rows are fenced first (see [`fence`]), so a task created in
    /// or moved into one of the projects concurrently either is seen here or retries.
    #[method(override)]
    async fn write(
        this: &RecordSet<ProjectProject>,
        tx: &mut Transaction,
        vals: RawVals,
        sup: Super,
    ) -> Result<()> {
        let projects = this.as_records();
        let company = match vals.get("company_id") {
            Some(Cell::Id(id)) => Some(Cell::Id(*id)),
            Some(Cell::Null | Cell::Bool(false)) => Some(Cell::Null),
            Some(other) => {
                return Err(Error::validation(format!(
                    "company_id must be a company id or empty, not {other:?}."
                ))
                .with_fields(["company_id"]));
            }
            None => None,
        };
        let Some(company) = company else {
            return sup.call(tx, projects, (vals,)).await;
        };
        let env = this.env();
        tx.savepoint(async move |tx| {
            // authorizes the caller on the projects before anything below runs
            sup.call(tx, projects, (vals,)).await?;
            let ids: Vec<i64> = projects.rec_ids().iter().map(|id| id.get()).collect();
            if ids.is_empty() {
                return Ok(());
            }
            fence(tx, &ids).await?;
            // Integrity, not access: a task of a project has the project's company, also a task
            // a record rule hides from the caller, who was authorized on the project above.
            let tasks = env
                .sudo(true)
                .records("project.task")?
                .with_context([("active_test", Value::Bool(false))])
                .search(tx, &Domain::field("project_id")?.in_(ids))
                .await?;
            if !tasks.is_empty() {
                tasks
                    .write(tx, RawVals::new().set_cell("company_id", company))
                    .await?;
            }
            Ok(())
        })
        .await
    }

    #[compute(
        depends = ["task_ids", "task_ids.state", "task_ids.active"],
        depends_context = ["uid", "allowed_company_ids"]
    )]
    async fn _compute_task_counts(
        this: &RecordSet<ProjectProject>,
        tx: &mut Transaction,
        out: &mut Assign<'_, ProjectProject>,
    ) -> Result<()> {
        let ids: Vec<i64> = this
            .as_records()
            .rec_ids()
            .iter()
            .map(|id| id.get())
            .collect();
        let env = this.env();
        let all = count_by(tx, env, "project.task", "project_id", &ids, None).await?;
        let open = count_by(
            tx,
            env,
            "project.task",
            "project_id",
            &ids,
            Some(Domain::field("state")?.not_in(CLOSED_STATES.to_vec())),
        )
        .await?;
        for (index, id) in ids.iter().enumerate() {
            out.set(
                index,
                ProjectProject::TASK_COUNT,
                as_field(all.get(id).copied().unwrap_or(0), "task")?,
            )?;
            out.set(
                index,
                ProjectProject::OPEN_TASK_COUNT,
                as_field(open.get(id).copied().unwrap_or(0), "open task")?,
            )?;
        }
        Ok(())
    }

    /// Open the tasks of this project as a list (and form), creating new ones in this project.
    #[method]
    #[rpc(effect = read)]
    async fn action_view_tasks(
        this: &RecordSet<ProjectProject>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        let id = this.as_records().ensure_one()?.int()?;
        let label = match this.as_records().cell(tx, "name").await? {
            Cell::Str(name) => format!("{name} — Tasks"),
            _ => "Tasks".to_owned(),
        };
        Ok(Value::Map(Arc::new(ValueMap::from([
            ("type".into(), Value::str("ir.actions.act_window")),
            ("target".into(), Value::str("current")),
            ("name".into(), Value::str(label)),
            ("res_model".into(), Value::str("project.task")),
            (
                "views".into(),
                Value::list([
                    Value::list([Value::Bool(false), Value::str("list")]),
                    Value::list([Value::Bool(false), Value::str("form")]),
                ]),
            ),
            (
                "domain".into(),
                Value::list([Value::list([
                    Value::str("project_id"),
                    Value::str("="),
                    Value::Int(id),
                ])]),
            ),
            (
                "context".into(),
                Value::Map(Arc::new(ValueMap::from([(
                    "default_project_id".into(),
                    Value::Int(id),
                )]))),
            ),
        ]))))
    }
}
