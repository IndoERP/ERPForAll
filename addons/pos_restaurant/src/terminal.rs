// SPDX-License-Identifier: MIT OR Apache-2.0
//! Authorize the POS Restaurant floor, check and kitchen display client action.
use erp_sdk::client_actions::ClientActionDecl;
use erp_sdk::prelude::*;
use erp_sdk::serde_json::{Map, Value as Json, json};
use erp_sdk::{BoxFuture, Operation, PrincipalKind};

fn actions() -> Result<Vec<ClientActionDecl>> {
    Ok(vec![ClientActionDecl::new(
        "pos_restaurant.terminal",
        "Restaurant & Kitchen",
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
            .ok_or_else(|| Error::validation(format!("Invalid restaurant parameter {key}."))),
    }
}

fn optional_view(params: &Map<String, Json>) -> Result<Option<&str>> {
    match params.get("view") {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(view)) if matches!(view.as_str(), "floors" | "kitchen") => {
            Ok(Some(view.as_str()))
        }
        Some(_) => Err(Error::validation(
            "Restaurant view must be 'floors' or 'kitchen'.",
        )),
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
            .find(|key| !["config_id", "session_id", "view"].contains(&key.as_str()))
        {
            return Err(Error::validation(format!(
                "Unknown restaurant terminal parameter {unknown}."
            )));
        }
        let principal = env.principal();
        if principal.kind() != PrincipalKind::User
            || principal.actor().is_some()
            || principal.scope().is_some()
            || (!env.su() && !tx.has_group(env, "point_of_sale.group_cashier").await?)
            || !env
                .records("pos.restaurant.check")?
                .has_access(tx, Operation::Read)
                .await?
        {
            return Err(Error::access(
                "Restaurant service requires POS cashier access.",
            ));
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
            session.check_access(tx, Operation::Read).await?;
            if session.exists(tx).await?.is_empty() {
                return Err(Error::validation("The selected shift does not exist."));
            }
            out.insert("session_id".into(), json!(session_id));
        }
        if let Some(view) = optional_view(params)? {
            out.insert("view".into(), json!(view));
        }
        let can_returns = env.su() || tx.has_group(env, "point_of_sale.group_returns").await?;
        let can_manager = env.su() || tx.has_group(env, "point_of_sale.group_manager").await?;
        let can_member_service =
            env.su() || tx.has_group(env, "membership.group_member_service").await?;
        out.insert("can_returns".into(), json!(can_returns));
        out.insert("can_manager".into(), json!(can_manager));
        out.insert("can_member_service".into(), json!(can_member_service));
        if let Some(company) = env.company()? {
            out.insert("company_id".into(), json!(company.get()));
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_mode_validator_accepts_only_known_views() {
        let mut params = Map::new();
        assert_eq!(optional_view(&params).unwrap(), None);
        params.insert("view".into(), json!("floors"));
        assert_eq!(optional_view(&params).unwrap(), Some("floors"));
        params.insert("view".into(), json!("kitchen"));
        assert_eq!(optional_view(&params).unwrap(), Some("kitchen"));
        params.insert("view".into(), json!("admin"));
        assert!(optional_view(&params).is_err());
    }
}
