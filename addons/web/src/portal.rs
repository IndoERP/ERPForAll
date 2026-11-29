// SPDX-License-Identifier: MIT OR Apache-2.0
//! Portal-capable client actions: the only screens a portal user (outside `base.group_user`) may open in the web
//! client, through its portal shell (no menus, no apps).
//!
//! A tag is portal-capable when its addon declares it with `ClientActionDecl::portal`. That grants nothing: the
//! portal user still needs read access to the `ir.actions.client` record (an `ir.access` row of the addon) and to
//! whatever the screen reads. The server asks `erp_sdk::views::wire::PORTAL_ACTIONS_METHOD` whether a non-internal user gets a shell
//! at all; the client action producers refuse a non-internal caller every other tag.

use erp_sdk::prelude::*;
use erp_sdk::serde_json::{Value as Json, json};
use erp_sdk::{Load, Operation};

/// The group whose members are internal users: they open every declared tag.
const INTERNAL_GROUP: &str = "base.group_user";
/// The most portal action records one shell lists: one per portal tag, of which the registry admits at most
/// `MAX_PORTAL_TAGS`. More is a configuration error, refused by name (the server logs it and gives no shell).
const MAX_PORTAL_ACTIONS: u64 = erp_sdk::client_actions::MAX_PORTAL_TAGS as u64;

/// The body of `ir.actions.client.erp_portal_web_client_actions` (declared with the other web methods of the
/// model): the portal-capable client actions the caller may read, as `[{id, name, tag}]` in the model order; none
/// when no installed addon declares a portal tag or the caller may not read client actions.
pub(crate) async fn portal_actions(env: &Env, tx: &mut Transaction) -> Result<Value> {
    let rows = portal_action_rows(env, tx).await?;
    Ok(Value::Json(Arc::new(Json::Array(rows))))
}

async fn portal_action_rows(env: &Env, tx: &mut Transaction) -> Result<Vec<Json>> {
    let tags: Vec<&str> = erp_sdk::client_actions::registry(env)?
        .portal_tags()
        .collect();
    if tags.is_empty() {
        return Ok(Vec::new());
    }
    let model = env.records("ir.actions.client")?;
    // A caller refused read on client actions gets no portal shell, by design: no portal addon granted them one.
    // `has_access` checks the company context first, so a refused one is an error, never an empty portal.
    if !model.has_access(tx, Operation::Read).await? {
        return Ok(Vec::new());
    }
    let domain = Domain::from_json(&json!([["tag", "in", tags]])).map_err(Error::from)?;
    let found = model
        .search_with(
            tx,
            &domain,
            &SearchOptions::default().limit(MAX_PORTAL_ACTIONS + 1),
        )
        .await?;
    if found.len() as u64 > MAX_PORTAL_ACTIONS {
        // A configuration error of the portal addons, not of the request: the server answers "Portal unavailable".
        return Err(Error::programming(format!(
            "A portal user may open at most {MAX_PORTAL_ACTIONS} portal client actions."
        )));
    }
    let rows = found.read_with(tx, &["name", "tag"], Load::Raw).await?;
    // One record per portal tag: the shell's tabs and its limit count distinct screens, and a copy of a portal
    // action is a configuration mistake, refused by name (the server logs it and gives no portal shell).
    let mut seen = std::collections::BTreeSet::new();
    rows.iter()
        .map(|row| {
            let id = match row.get("id") {
                Some(Value::Int(id)) if *id > 0 => *id,
                other => {
                    return Err(Error::invariant(format!(
                        "portal client action identity read as {other:?}"
                    )));
                }
            };
            let (Some(Value::Str(name)), Some(Value::Str(tag))) = (row.get("name"), row.get("tag"))
            else {
                return Err(Error::invariant(
                    "portal client action name or tag is not text",
                ));
            };
            if !seen.insert(tag.clone()) {
                // As above: a configuration error, never the request's.
                return Err(Error::programming(format!(
                    "Portal client action tag '{}' is opened by several actions the user may read.",
                    tag.chars()
                        .take(erp_sdk::client_actions::MAX_TAG_BYTES)
                        .collect::<String>()
                )));
            }
            Ok(json!({"id": id, "name": &**name, "tag": &**tag}))
        })
        .collect()
}

/// Refuse `tag` to a caller outside `base.group_user` unless the tag is portal-capable. Internal users pass. An
/// undeclared tag passes here on purpose and is refused next by the registry ("not declared by an installed addon"),
/// whoever the caller; keep that order. Superuser mode passes too, so a sudo environment must never reach
/// `load_client_action` or `normalize_action_result` on behalf of a portal request: both run with the caller's own
/// environment, and code that elevates must not hand an elevated one to them.
pub(crate) async fn require_portal_capable(
    env: &Env,
    tx: &mut Transaction,
    tag: &str,
) -> Result<()> {
    if env.su() {
        return Ok(());
    }
    let portal = erp_sdk::client_actions::registry(env)?
        .get(tag)
        .is_none_or(|decl| decl.is_portal());
    if portal || tx.has_group(env, INTERNAL_GROUP).await? {
        return Ok(());
    }
    // Only a declared tag gets here, so it is at most `MAX_TAG_BYTES` long.
    Err(Error::access(format!(
        "Client action tag '{tag}' is for internal users only."
    )))
}

/// The portal actions of the caller, through the real method body.
#[cfg(feature = "test-support")]
pub async fn test_portal_actions(env: &Env, tx: &mut Transaction) -> Result<Vec<Json>> {
    portal_action_rows(env, tx).await
}
