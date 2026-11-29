// SPDX-License-Identifier: MIT OR Apache-2.0
//! Authorize the POS Web terminal client action and register/shift launch buttons.
use crate::{
    models::{PosConfig, PosSession},
    operations::{response, scope, session_env},
    wire::relation,
};
use erp_sdk::client_actions::ClientActionDecl;
use erp_sdk::prelude::*;
use erp_sdk::serde_json::{Map, Value as Json, json};
use erp_sdk::{BoxFuture, Operation, PrincipalKind};

fn actions() -> Result<Vec<ClientActionDecl>> {
    Ok(vec![ClientActionDecl::new(
        "point_of_sale.terminal",
        "POS Terminal",
        admit,
    )?])
}
erp_sdk::client_action_declarations!(actions);

fn optional_positive_id(params: &Map<String, Json>, key: &str) -> Result<Option<i64>> {
    match params.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .filter(|id| *id > 0)
            .map(Some)
            .ok_or_else(|| Error::validation(format!("Invalid POS terminal parameter {key}."))),
    }
}

fn admit<'a>(
    env: &'a Env,
    tx: &'a mut Transaction,
    params: &'a Map<String, Json>,
) -> BoxFuture<'a, Result<Map<String, Json>>> {
    Box::pin(async move {
        if let Some(unknown) = params
            .keys()
            .find(|key| !["config_id", "session_id"].contains(&key.as_str()))
        {
            return Err(Error::validation(format!(
                "Unknown POS terminal parameter {unknown}."
            )));
        }
        let principal = env.principal();
        if principal.kind() != PrincipalKind::User
            || principal.actor().is_some()
            || principal.scope().is_some()
            || (!env.su() && !tx.has_group(env, "point_of_sale.group_cashier").await?)
            || !env
                .records("pos.config")?
                .has_access(tx, Operation::Read)
                .await?
        {
            return Err(Error::access("POS Terminal requires cashier access."));
        }
        let mut out = Map::new();
        if let Some(config_id) = optional_positive_id(params, "config_id")? {
            let config = env.records("pos.config")?.browse([config_id])?;
            config.check_access(tx, Operation::Read).await?;
            if config.exists(tx).await?.is_empty() {
                return Err(Error::validation("The selected register does not exist."));
            }
            out.insert("config_id".into(), json!(config_id));
        }
        if let Some(session_id) = optional_positive_id(params, "session_id")? {
            let session = env.records("pos.session")?.browse([session_id])?;
            session_env(&session, tx, false).await?;
            if session.exists(tx).await?.is_empty() {
                return Err(Error::validation("The selected shift does not exist."));
            }
            out.insert("session_id".into(), json!(session_id));
        }
        let can_returns = env.su() || tx.has_group(env, "point_of_sale.group_returns").await?;
        let can_manager = env.su() || tx.has_group(env, "point_of_sale.group_manager").await?;
        let can_member_service =
            env.su() || tx.has_group(env, "membership.group_member_service").await?;
        let restaurant_installed = env.registry().model("pos.restaurant.check").is_some();
        out.insert("can_returns".into(), json!(can_returns));
        out.insert("can_manager".into(), json!(can_manager));
        out.insert("can_member_service".into(), json!(can_member_service));
        out.insert("restaurant_installed".into(), json!(restaurant_installed));
        if let Some(company) = env.company()? {
            out.insert("company_id".into(), json!(company.get()));
        }
        Ok(out)
    })
}

#[methods(PosConfig, addon = "point_of_sale")]
impl PosConfig {
    #[method]
    #[rpc(effect=read)]
    async fn action_open_terminal(
        this: &RecordSet<PosConfig>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        let config = this.ensure_one()?.as_records();
        scope(config, tx, false).await?;
        Ok(response(json!({
            "type": "ir.actions.client",
            "name": "POS Terminal",
            "tag": "point_of_sale.terminal",
            "target": "current",
            "params": { "config_id": config.int()? }
        })))
    }
}

#[methods(PosSession, addon = "point_of_sale")]
impl PosSession {
    #[compute(depends = ["move_id"], depends_context = ["uid", "allowed_company_ids"])]
    async fn _closing_journal(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        out: &mut Assign<'_, PosSession>,
    ) -> Result<()> {
        let shifts = this.as_records();
        let readable = shifts
            .related(tx, "move_id")
            .await?
            .filtered_access(tx, Operation::Read)
            .await?;
        let ids: std::collections::BTreeSet<_> = readable.ids().into_iter().collect();
        for (index, move_id) in shifts.cells(tx, "move_id").await?.into_iter().enumerate() {
            let journal = match move_id {
                Cell::Id(id) if ids.contains(&id) => RecId::from_real(id),
                _ => None,
            };
            out.set(index, PosSession::CLOSING_JOURNAL_ID, journal)?;
        }
        Ok(())
    }

    #[method]
    #[rpc(effect=read)]
    async fn action_open_terminal(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        let shift = this.ensure_one()?.as_records();
        session_env(shift, tx, false).await?;
        let config_id = relation(shift.cell(tx, "config_id").await?)?;
        Ok(response(json!({
            "type": "ir.actions.client",
            "name": "POS Terminal",
            "tag": "point_of_sale.terminal",
            "target": "current",
            "params": { "config_id": config_id, "session_id": shift.int()? }
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_validator_rejects_zero_negative_and_strings() {
        let mut params = Map::new();
        assert_eq!(optional_positive_id(&params, "config_id").unwrap(), None);
        params.insert("config_id".into(), json!(7));
        assert_eq!(optional_positive_id(&params, "config_id").unwrap(), Some(7));
        for bad in [json!(0), json!(-1), json!("7"), json!(true)] {
            params.insert("config_id".into(), bad);
            assert!(optional_positive_id(&params, "config_id").is_err());
        }
    }
}
