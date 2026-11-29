// SPDX-License-Identifier: MIT OR Apache-2.0
//! Declared settings and setup links of the Project addon (`project`).

use erp_addon_base::ir_config_setting::read_values;
use erp_sdk::prelude::*;
use erp_sdk::serde_json;
use erp_sdk::settings::{PanelItemDecl, PanelItemValue, ScopeKind, SettingDecl, SettingsScope};

/// Copy template stages (stages with no project) into newly created projects that declare no stages of their own.
pub const AUTO_COPY_DEFAULT_STAGES: &str = "project.auto_copy_default_stages";
/// Optional default deadline offset in days for new tasks (`0` leaves the deadline unset).
pub const DEFAULT_DEADLINE_DAYS: &str = "project.default_deadline_days";

fn settings() -> Result<Vec<SettingDecl>> {
    let admin = |decl: SettingDecl| decl.access(&["base.group_user"], &["base.group_system"]);
    Ok(vec![
        admin(
            SettingDecl::boolean(
                AUTO_COPY_DEFAULT_STAGES,
                "Copy default stages on new projects",
                ScopeKind::Global,
                true,
            )?
            .block("Projects & Stages")?
            .sequence(10),
        )?,
        admin(
            SettingDecl::integer(
                DEFAULT_DEADLINE_DAYS,
                "Default task deadline offset (days)",
                ScopeKind::Global,
                0,
                (0, 365),
            )?
            .block("Tasks")?
            .sequence(10),
        )?,
    ])
}
erp_sdk::setting_declarations!(settings);

fn panel_items() -> Result<Vec<PanelItemDecl>> {
    [
        (
            "Projects & Stages",
            "project.setup_default_stages",
            "Default stages",
            "project.menu_project_default_stages",
            "project.group_project_manager",
            20,
        ),
        (
            "Projects & Stages",
            "project.setup_task_stages",
            "Task stages",
            "project.menu_project_stages",
            "project.group_project_manager",
            30,
        ),
        (
            "Tasks",
            "project.setup_tags",
            "Tags",
            "project.menu_project_tags",
            "project.group_project_manager",
            20,
        ),
        (
            "Tasks",
            "project.setup_activity_types",
            "Activity types",
            "project.menu_project_activity_types",
            "base.group_system",
            30,
        ),
    ]
    .into_iter()
    .map(|(block, key, label, menu, group, order)| {
        PanelItemDecl::menu_link(key, label, menu)?
            .block(block)?
            .sequence(order)
            .scope(ScopeKind::Global)
            .access(&[group])
    })
    .collect()
}

fn resolve_setup<'a>(
    _: &'a Env,
    _: &'a mut Transaction,
    _: &'a SettingsScope,
    key: &'a str,
) -> erp_sdk::BoxFuture<'a, Result<PanelItemValue>> {
    Box::pin(async move {
        Err(Error::programming(format!(
            "Project has no dynamic setup value for {key}."
        )))
    })
}
erp_sdk::settings_panel_items!(panel_items, resolve_setup);

async fn read_setting(tx: &mut Transaction, key: &str) -> Result<serde_json::Value> {
    let env = tx.env().sudo(true);
    let read = read_values(&env, tx, SettingsScope::Global {}, vec![key.to_owned()]).await?;
    let read = serde_json::to_value(&read)
        .map_err(|error| Error::internal(format!("project settings: {error}")))?;
    let entry = read["values"]
        .as_array()
        .and_then(|values| values.iter().find(|v| v["key"] == key))
        .ok_or_else(|| Error::internal(format!("project setting '{key}' missing from response")))?;
    Ok(entry["value"].clone())
}

/// Whether newly created projects without explicit stages copy the template stages.
pub(crate) async fn auto_copy_default_stages(tx: &mut Transaction) -> Result<bool> {
    read_setting(tx, AUTO_COPY_DEFAULT_STAGES)
        .await?
        .as_bool()
        .ok_or_else(|| {
            Error::internal(format!(
                "project setting '{AUTO_COPY_DEFAULT_STAGES}' is not a boolean"
            ))
        })
}

/// Number of days after today to propose as a new task's default deadline (`0` = none).
pub(crate) async fn default_deadline_days(tx: &mut Transaction) -> Result<i32> {
    let raw = read_setting(tx, DEFAULT_DEADLINE_DAYS)
        .await?
        .as_i64()
        .ok_or_else(|| {
            Error::internal(format!(
                "project setting '{DEFAULT_DEADLINE_DAYS}' is not an integer"
            ))
        })?;
    i32::try_from(raw).map_err(|_| {
        Error::validation(format!(
            "project setting '{DEFAULT_DEADLINE_DAYS}' ({raw}) is out of i32 range"
        ))
    })
}
