//! The portal shell: what a signed-in user outside `base.group_user` may open of the web client.
//!
//! Such a user gets a shell only when the installed addons give them at least one portal-capable client action (the
//! `web` addon's [`PORTAL_ACTIONS_METHOD`], run with the user's own rights). That shell has no menus and no apps; its
//! address may name nothing but one of those actions. Every other case keeps the refusal of an internal-only shell.
//! The shell adds no permission: each action and each read behind it is authorized again when the client asks.

use crate::routes;
use erp_views::wire::{PORTAL_ACTIONS_METHOD, PortalAction};

const CLIENT_ACTION_MODEL: &str = "ir.actions.client";
/// The group whose members are internal users: the whole web client is theirs.
const INTERNAL_GROUP: &str = "base.group_user";
/// Shell-wide preferences. An active-record hint belongs exclusively to the authorized action.
const PORTAL_QUERY_KEYS: [&str; 2] = ["cids", "debug"];

/// The portal-capable client actions the caller may open; none when no installed addon provides the method.
///
/// # Errors
/// The method's own error; an answer that is not the list of `{id, name, tag}` is an invariant violation.
pub(super) async fn portal_actions(
    tx: &mut erp_orm::Transaction,
) -> erp_fields::Result<Vec<PortalAction>> {
    let env = tx.env();
    // Deliberately empty, not an error: without `ir.actions.client` or without the `web` addon's method nothing
    // provides portal actions, and the user keeps the refusal they had before the portal shell.
    if env.registry().model(CLIENT_ACTION_MODEL).is_none() {
        return Ok(Vec::new());
    }
    let records = env.records(CLIENT_ACTION_MODEL)?;
    if !tx.has_method(records.model_id(), PORTAL_ACTIONS_METHOD) {
        return Ok(Vec::new());
    }
    // Every other failure (the method's, a malformed answer) propagates: the caller answers "Portal unavailable".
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

/// Marks the response of a portal list that failed, so the navigation error page says "Portal unavailable" and
/// nothing of the cause.
#[derive(Clone, Copy)]
pub(super) struct PortalUnavailable;

/// The HTTP answer to a failed portal list. A refusal the request itself caused keeps the answer every other shell
/// call gives it ([`super::auth_error`]): a company the user is not in (`?cids=`) is a 403, a malformed context a
/// 400, a superseded registry "The application is updating; retry shortly.", an ended session a 401. Anything else
/// (a broken portal configuration, a malformed answer, a database failure) is [`unavailable`].
pub(super) fn refusal(error: erp_fields::Error) -> axum::response::Response {
    let caused_by_request = error.is_superseded()
        || matches!(
            error.kind(),
            erp_fields::ErrorKind::Access
                | erp_fields::ErrorKind::AccessDenied
                | erp_fields::ErrorKind::Validation
                | erp_fields::ErrorKind::SessionExpired
        );
    if caused_by_request {
        super::auth_error(error)
    } else {
        unavailable(error)
    }
}

/// The HTTP refusal of a portal list that failed on the server's side: logged with its kind and message (the server
/// log keeps the detail), answered with 503 and the generic "Portal unavailable" page. A portal with no action is not
/// a failure: it is the empty list of [`portal_actions`] and keeps the internal-only refusal.
pub(super) fn unavailable(error: erp_fields::Error) -> axum::response::Response {
    tracing::error!(
        target: "erp::http",
        kind = ?error.kind(),
        error = %error.message(),
        "portal client actions could not be listed"
    );
    let mut refused = super::response(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "The portal is unavailable",
    );
    refused.extensions_mut().insert(PortalUnavailable);
    refused
}

/// Where a fresh sign-in (password or external identity) lands, from the validated `requested` address: an internal
/// user goes there; a portal user with portal actions goes there when the portal shell may open it (one of their
/// actions, with its company choice) or it is a configured same-origin frontend page, and to the shell otherwise; any other user goes to the login-success page.
///
/// # Errors
/// The group check's error; a failed portal list as [`refusal`].
pub(super) async fn sign_in_destination(
    config: &crate::config::ServerConfig,
    tx: &mut erp_orm::Transaction,
    requested: &str,
) -> Result<String, axum::response::Response> {
    let env = tx.env();
    if tx
        .has_group(&env, INTERNAL_GROUP)
        .await
        .map_err(super::auth_error)?
    {
        return Ok(requested.to_owned());
    }
    let portal = Box::pin(portal_actions(tx)).await.map_err(refusal)?;
    Ok(if portal.is_empty() {
        routes::LOGIN_SUCCESS
    } else if config.portal_return_page(requested) || portal_route(requested, &portal) {
        requested
    } else {
        routes::ERP
    }
    .to_owned())
}

/// Whether canonical shell address `canonical` is one a portal shell may open: `/erp` or `/erp/action-<id>` of one
/// of `actions`. Only a listed action can carry a record hint. Its business method authorizes that record.
pub(super) fn portal_route(canonical: &str, actions: &[PortalAction]) -> bool {
    let (path, query) = canonical.split_once('?').unwrap_or((canonical, ""));
    let query_allowed = url::form_urlencoded::parse(query.as_bytes()).all(|(key, value)| {
        PORTAL_QUERY_KEYS.contains(&key.as_ref())
            || (key == "active_id" && path != routes::ERP && crate::redirect::record_id(&value))
    });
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
            "/erp/action-7?active_id=42&cids=1",
        ] {
            assert!(portal_route(allowed, &portal), "{allowed}");
        }
        for refused in [
            "/erp/action-8",
            "/erp/action-8?active_id=42",
            "/erp?active_id=42",
            "/erp/action-7?active_id=-1",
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

    #[derive(Clone, Default)]
    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_portal_list_is_logged_and_answered_as_portal_unavailable() {
        let sink = Sink::default();
        let logger = crate::logging::LineLogger::new(
            crate::logging::LogFilter::parse("warn").unwrap(),
            sink.clone(),
        );
        let refused = tracing::subscriber::with_default(logger, || {
            unavailable(erp_fields::Error::invariant(
                "invalid portal client action list: secret detail",
            ))
        });
        assert_eq!(
            refused.status(),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(refused.extensions().get::<PortalUnavailable>().is_some());
        let log = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(
            log.contains("portal client actions could not be listed"),
            "{log}"
        );
        assert!(log.contains("secret detail"), "{log}");
    }

    #[test]
    fn a_refusal_the_request_caused_keeps_its_status_and_only_server_failures_are_unavailable() {
        for (error, status) in [
            (
                erp_fields::Error::access("One of the selected companies is not one of yours."),
                axum::http::StatusCode::FORBIDDEN,
            ),
            (
                erp_fields::Error::validation("allowed_company_ids is not a list"),
                axum::http::StatusCode::BAD_REQUEST,
            ),
        ] {
            let answer = refusal(error);
            assert_eq!(answer.status(), status);
            assert!(answer.extensions().get::<PortalUnavailable>().is_none());
        }
        let answer = refusal(erp_fields::Error::programming(
            "two portal actions share a tag",
        ));
        assert_eq!(answer.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert!(answer.extensions().get::<PortalUnavailable>().is_some());
    }

    #[test]
    fn no_portal_action_opens_no_action_address() {
        assert!(!portal_route("/erp/action-7", &[]));
    }
}
