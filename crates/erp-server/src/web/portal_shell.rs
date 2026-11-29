//! The portal shell: what a signed-in user outside `base.group_user` may open of the web client.
//!
//! Such a user gets a shell only when the installed addons give them at least one portal-capable client action (the
//! `web` addon's [`PORTAL_ACTIONS_METHOD`], run with the user's own rights). That shell has no menus and no apps; its
//! address may name nothing but one of those actions. Every other case keeps the refusal of an internal-only shell.
//! The shell adds no permission: each action and each read behind it is authorized again when the client asks.

use crate::routes;
use erp_views::wire::PortalAction;

/// The `ir.actions.client` method that lists the caller's portal-capable client actions (`erp_addon_web::portal`).
pub(super) const PORTAL_ACTIONS_METHOD: &str = "erp_portal_web_client_actions";
const CLIENT_ACTION_MODEL: &str = "ir.actions.client";
/// The query members a portal shell address may carry: the company choice and the debug switch.
const PORTAL_QUERY_KEYS: [&str; 2] = ["cids", "debug"];

/// The portal-capable client actions the caller may open; none when no installed addon provides the method.
///
/// # Errors
/// The method's own error; an answer that is not the list of `{id, name, tag}` is an invariant violation.
pub(super) async fn portal_actions(
    tx: &mut erp_orm::Transaction,
) -> erp_fields::Result<Vec<PortalAction>> {
    let env = tx.env();
    if env.registry().model(CLIENT_ACTION_MODEL).is_none() {
        return Ok(Vec::new());
    }
    let records = env.records(CLIENT_ACTION_MODEL)?;
    if !tx.has_method(records.model_id(), PORTAL_ACTIONS_METHOD) {
        return Ok(Vec::new());
    }
    let answer: erp_fields::Value =
        erp_orm::call_method(tx, &records, PORTAL_ACTIONS_METHOD, ()).await?;
    let erp_fields::Value::Json(document) = answer else {
        return Err(erp_fields::Error::invariant(
            "the portal client actions are not a JSON list",
        ));
    };
    serde_json::from_value(document.as_ref().clone()).map_err(|error| {
        erp_fields::Error::invariant(format!("invalid portal client action list: {error}"))
    })
}

/// Whether canonical shell address `canonical` is one a portal shell may open: `/erp` or `/erp/action-<id>` of one
/// of `actions`, with no query member but the company choice and the debug switch (no menu, model, record or view).
pub(super) fn portal_route(canonical: &str, actions: &[PortalAction]) -> bool {
    let (path, query) = canonical.split_once('?').unwrap_or((canonical, ""));
    let query_allowed = url::form_urlencoded::parse(query.as_bytes())
        .all(|(key, _)| PORTAL_QUERY_KEYS.contains(&key.as_ref()));
    if !query_allowed {
        return false;
    }
    if path == routes::ERP {
        return true;
    }
    let Some(action) = path.strip_prefix(routes::ACTION_PREFIX) else {
        return false;
    };
    action
        .parse::<u64>()
        .is_ok_and(|id| actions.iter().any(|portal| u64::from(portal.id) == id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(ids: &[u64]) -> Vec<PortalAction> {
        serde_json::from_value(serde_json::Value::Array(
            ids.iter()
                .map(|id| serde_json::json!({"id": id, "name": "Tasks", "tag": "demo.tasks"}))
                .collect(),
        ))
        .unwrap()
    }

    #[test]
    fn a_portal_shell_opens_the_bare_shell_and_its_own_actions_only() {
        let portal = actions(&[7, 9]);
        for allowed in [
            "/erp",
            "/erp?cids=1",
            "/erp?debug=1",
            "/erp/action-7",
            "/erp/action-9?cids=1%2C2",
        ] {
            assert!(portal_route(allowed, &portal), "{allowed}");
        }
        for refused in [
            "/erp/action-8",
            "/erp/action-07x",
            "/erp/action-7?menu=3",
            "/erp/action-7?model=res.partner&id=1",
            "/erp/action-7?view_type=list",
            "/erp?action=7",
            "/erp/other",
        ] {
            assert!(!portal_route(refused, &portal), "{refused}");
        }
    }

    #[test]
    fn no_portal_action_opens_no_action_address() {
        assert!(!portal_route("/erp/action-7", &[]));
    }
}
