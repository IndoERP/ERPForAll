//! Create-only integration admission, charged and audited in the record transaction.
use super::*;
use erp_orm::{IntakeAccess, Scope, audit::AuthEvent};

#[derive(Clone)]
pub(super) enum Origin {
    Browser(String),
    Backend(String),
}

fn denied() -> RpcFailure {
    Error::access("The form integration does not admit this request.").into()
}

/// Check the refreshed credential before a replay or an invocation. Request context cannot inject
/// ORM defaults, company overrides, tracking flags or nested operations.
pub(super) fn check(
    scope: Option<&Scope>,
    orm: &Orm,
    route: &Route,
    bound: &Bound,
    origin: Option<&Origin>,
) -> std::result::Result<Option<i32>, RpcFailure> {
    let policy = scope.and_then(Scope::intake);
    let configured = policy.and_then(|p| p.definition().origin.as_deref());
    let origin_matches = match origin {
        Some(Origin::Backend(site)) => configured == Some(site.as_str()),
        Some(Origin::Browser(site)) => configured.is_none_or(|expected| expected == site),
        None => configured.is_none(),
    };
    if !origin_matches {
        return Err(denied());
    }
    let Some(policy) = policy else {
        return Ok(None);
    };
    if route.method() != "create"
        || !bound.ids.is_empty()
        || !matches!(&bound.context_json,Json::Object(m) if m.is_empty())
    {
        return Err(denied());
    }
    let spec = orm.registry().model(route.model()).ok_or_else(denied)?;
    let fields = policy.fields_for(spec).ok_or_else(denied)?;
    let Json::Object(args) = &bound.kwargs_json else {
        return Err(denied());
    };
    let [(name, values)] = args.as_slice() else {
        return Err(denied());
    };
    if name.as_ref() != "vals_list" {
        return Err(denied());
    }
    let rows = match values {
        Json::Object(_) => std::slice::from_ref(values),
        Json::Array(rows) if !rows.is_empty() && rows.len() <= 256 => rows.as_slice(),
        _ => return Err(denied()),
    };
    for row in rows {
        let Json::Object(items) = row else {
            return Err(denied());
        };
        if items.iter().any(|(key, v)| {
            fields.binary_search_by(|s| s.as_str().cmp(key)).is_err()
                || matches!(v, Json::Array(_) | Json::Object(_))
        }) {
            return Err(denied());
        }
    }
    i32::try_from(rows.len()).map(Some).map_err(|_| denied())
}

pub(super) async fn charge(
    tx: &mut Transaction,
    scope: &Scope,
    policy: &IntakeAccess,
    rows: i32,
) -> std::result::Result<(), RpcFailure> {
    let Some(limit) = policy.definition().per_minute else {
        return Ok(());
    };
    let limit = i32::try_from(limit).map_err(|_| denied())?;
    let count=tx.execute("UPDATE res_users_apikeys SET intake_minute=date_trunc('minute',statement_timestamp()),intake_count=CASE WHEN intake_minute=date_trunc('minute',statement_timestamp()) THEN intake_count+$2 ELSE $2 END WHERE id=$1 AND intake_policy IS NOT NULL AND $2 <= $3::integer AND (intake_minute IS DISTINCT FROM date_trunc('minute',statement_timestamp()) OR intake_count <= $3-$2)",&[&scope.key().get(),&rows,&limit]).await?;
    if count != 1 {
        return Err(InfraError::RateLimited { retry_after: 60 }.into());
    }
    Ok(())
}
pub(super) fn audit(
    tx: &mut Transaction,
    scope: &Scope,
    model: &'static str,
    rows: i32,
    value: &Value,
) -> Result<()> {
    let ids = match value {
        Value::Int(_) => std::slice::from_ref(value),
        Value::List(ids) => ids.as_ref(),
        _ => {
            return Err(Error::invariant(
                "A form create must return its created record ids.",
            ));
        }
    };
    if usize::try_from(rows).ok() != Some(ids.len()) {
        return Err(Error::invariant(
            "Form create returned an unexpected number of records.",
        ));
    }
    for v in ids {
        let Value::Int(id) = v else {
            return Err(Error::invariant("Invalid created record id."));
        };
        if *id <= 0 {
            return Err(Error::invariant("Invalid created record id."));
        }
        tx.audit_auth(AuthEvent::IntakeCreated {
            key: scope.key(),
            model,
            record: *id,
        })?;
    }
    Ok(())
}
