//! Programmatic native-key lifecycle. Every operation belongs to
//! the caller's transaction; retry the complete transaction on concurrency errors.
use super::apikey::{ApiKeyHasher, NativeApiKey};
use super::apikey_store::{IssueRequest, IssuedApiKey, KeyKind, KeyScope, issue};
use super::secret::DatabaseSecret;
use erp_fields::{DateTime, Error, ErrorKind, Result};
use erp_orm::audit::{
    ApiKeyRevoked, ApiKeysCollected, AuditOrigin, AuthEvent, KeyRouteScope, MAX_COLLECTED_KEYS,
    RevokeCause,
};
use erp_orm::{Actor, ApiKeyId, KeyKind as ActorKeyKind, Principal, PrincipalKind, Transaction};
use zeroize::Zeroizing;

const GENERATE_INVALID: &str =
    "The provided API key is invalid or does not belong to the current user.";
const REVOKE_INVALID: &str = "The provided API key is invalid.";

/// Capture a direct user's key identity for a fixed-purpose deferred action. Current RPC user
/// keys inherit their subject's rights. A restricted or delegated key cannot be widened into
/// an unscoped job principal. A session has no key to recheck.
///
/// # Errors
/// Returns an access error for any other principal or scope.
pub fn background_user_key(principal: &Principal) -> Result<Option<ApiKeyId>> {
    use erp_orm::{MethodAllow, ModelAllow};
    match (principal.kind(), principal.actor(), principal.scope()) {
        (PrincipalKind::User, None, None) => Ok(None),
        (
            PrincipalKind::User,
            Some(Actor::ApiKey {
                id,
                kind: ActorKeyKind::User,
                ..
            }),
            Some(scope),
        ) if *id == scope.key()
            && !scope.read_only()
            && matches!(scope.models(), ModelAllow::All)
            && matches!(scope.methods(), MethodAllow::All) =>
        {
            Ok(Some(*id))
        }
        _ => Err(Error::access(
            "A direct user session or writable user RPC key is required.",
        )),
    }
}

/// Revalidate the original key before a deferred write. The ID came from authenticated
/// admission, never from a client-supplied key number. No secret is stored in the job.
///
/// # Errors
/// Returns an access error when the credential or current user is ineligible,
/// and the database error if the credential could not be checked.
pub async fn require_background_user_key(tx: &mut Transaction, key: ApiKeyId) -> Result<()> {
    let env = tx.env();
    if env.principal().kind() != PrincipalKind::User {
        return Err(Error::access(
            "A direct user is required for a deferred write.",
        ));
    }
    let authorized = tx
        .query(
            "SELECT 1 FROM res_users_apikeys
         WHERE id=$1 AND user_id=$2 AND kind='user' AND scope='rpc'
           AND capabilities='subject' AND models IS NULL AND methods IS NULL AND read_only IS FALSE
           AND (expiration_date IS NULL OR expiration_date >= now() AT TIME ZONE 'UTC') FOR SHARE",
            &[&key.get(), &env.uid()],
        )
        .await?;
    if authorized.is_empty() {
        return Err(Error::access(
            "The original operator key was revoked, restricted or expired.",
        ));
    }
    Ok(())
}

fn column<T: tokio_postgres::types::FromSqlOwned>(
    row: &tokio_postgres::Row,
    i: usize,
) -> Result<T> {
    row.try_get(i)
        .map_err(|e| Error::db(format!("a later release column {i}: {e}")).with_source(e))
}

/// The API key hasher of this tenant, derived from its `database.secret` read in `tx`, for
/// [`issue`] in the same transaction.
///
/// # Errors
/// Validation when `database.secret` is missing or invalid; the read's errors.
pub async fn hasher(tx: &mut Transaction) -> Result<ApiKeyHasher> {
    let rows = tx.query("SELECT CASE WHEN octet_length(value) BETWEEN 32 AND 512 THEN value END FROM ir_config_parameter WHERE key='database.secret'", &[]).await?;
    let text: Option<String> = match rows.first() {
        Some(row) => column(row, 0)?,
        None => None,
    };
    let text = Zeroizing::new(
        text.ok_or_else(|| Error::validation("database.secret is missing or invalid"))?,
    );
    let secret = DatabaseSecret::from_stored(&text)
        .map_err(|e| Error::validation(e.to_string()).with_source(e))?;
    ApiKeyHasher::derive(&secret).map_err(|e| Error::validation(e.to_string()).with_source(e))
}

async fn gate(tx: &mut Transaction) -> Result<()> {
    if !matches!(
        tx.env().principal().kind(),
        PrincipalKind::User | PrincipalKind::System
    ) {
        return Err(Error::access(
            "Programmatic API key management requires a user or core System principal",
        ));
    }
    tx.flush().await?;
    let uid = tx.env().user_id().get();
    // Match issuance's subject -> key lock order. A real version write makes
    // concurrent RR issuers retry rather than use an obsolete policy/count.
    if tx
        .query(
            "UPDATE res_users SET id=id WHERE id=$1 AND active IS TRUE RETURNING id",
            &[&uid],
        )
        .await?
        .is_empty()
    {
        return Err(Error::access("API key creator is missing or inactive"));
    }
    let rows = tx
        .query(super::apikey_store::POLICY_SQL, &[&uid, &uid])
        .await?;
    let row = rows
        .first()
        .ok_or_else(|| Error::programming("API key management policy row missing"))?;
    let system: bool = column(row, 1)?;
    let enabled: Option<String> = column(row, 8)?;
    if !super::apikey_store::programmatic_enabled(enabled.as_deref())? && !system {
        return Err(Error::user("Programmatic API keys are not enabled"));
    }
    if tx.env().principal().scope().is_some_and(|scope| {
        scope.read_only()
            || !matches!(scope.models(), erp_orm::ModelAllow::All)
            || !matches!(scope.methods(), erp_orm::MethodAllow::All)
    }) {
        return Err(Error::access(
            "Restricted principals cannot manage unrestricted API keys",
        ));
    }
    Ok(())
}

/// The API key a principal authenticated with, looking through an impersonation chain to the
/// original principal. `None` for a principal without an actor (session or core System).
///
/// # Errors
/// Programming for a link-token actor or an actor kind this code does not know: neither can
/// manage API keys, and neither may silently count as the owner.
fn key_actor(principal: &Principal) -> Result<Option<(ApiKeyId, ActorKeyKind)>> {
    match principal.actor() {
        None => Ok(None),
        Some(Actor::ApiKey { id, kind, .. }) => Ok(Some((*id, *kind))),
        Some(Actor::Impersonator(original)) => key_actor(original),
        Some(Actor::Link { .. }) => Err(Error::programming(
            "auth: a link token cannot manage API keys",
        )),
        Some(_) => Err(Error::programming(
            "auth: unknown actor kind reached API key management",
        )),
    }
}

/// The id of the active native user key `key` of the current user and `scope`, locked.
/// Every refused lookup (malformed, unknown, foreign, expired, wrong scope) answers
/// AccessDenied with the one `refusal` text of the calling operation, so the answer
/// never tells whether the key exists.
async fn key_id(
    tx: &mut Transaction,
    hasher: &ApiKeyHasher,
    key: &str,
    scope: Option<&str>,
    refusal: &'static str,
) -> Result<(i64, bool)> {
    let invalid = || Error::new(ErrorKind::AccessDenied, refusal);
    let token = NativeApiKey::parse(key).map_err(|_| invalid())?;
    let digest = hasher.digest(&token);
    let uid = tx.env().user_id().get();
    let rows = tx.query("SELECT id::int8, scope='mcp' FROM res_users_apikeys
        WHERE digest=$1 AND digest_kid=$2 AND user_id=$3 AND ($4::text IS NULL OR scope=$4)
        AND ((kind='user' AND scope='rpc' AND capabilities='subject' AND models IS NULL AND methods IS NULL AND NOT read_only)
             OR (kind='agent' AND scope='mcp' AND capabilities='none'))
        AND (expiration_date IS NULL OR expiration_date>=now() AT TIME ZONE 'utc') FOR UPDATE",
        &[&digest.bytes().as_slice(), &i32::from(digest.kid()), &uid, &scope]).await?;
    let row = rows.first().ok_or_else(invalid)?;
    let id = column(row, 0)?;
    let mcp = column(row, 1)?;
    // Agent and service keys are refused completely, also behind an impersonation chain and
    // under elevated environments; they cannot manage keys, not even their own.
    if let Some((_, kind)) = key_actor(tx.env().principal())?
        && !matches!(kind, ActorKeyKind::User)
    {
        return Err(Error::access(
            "Agent and service keys cannot manage API keys",
        ));
    }
    Ok((id, mcp))
}

/// Renew a native user key by creating another key for the same current user
/// and route scope. The issuance is audited by [`issue`] (one `api_key.issued` event; the
/// transaction needs an `OperationIdentity`). Does not revoke the old key. Publish the returned secret
/// only after commit. Agent/service/legacy keys remain gated.
pub async fn generate(
    tx: &mut Transaction,
    key: &str,
    scope: &str,
    name: &str,
    expiry: Option<DateTime>,
) -> Result<IssuedApiKey> {
    gate(tx).await?;
    let hasher = hasher(tx).await?;
    if scope != "rpc" {
        return Err(Error::new(ErrorKind::AccessDenied, GENERATE_INVALID));
    }
    key_id(tx, &hasher, key, Some(scope), GENERATE_INVALID).await?;
    let request = IssueRequest::new(
        tx.env().user_id(),
        name,
        KeyKind::User,
        KeyScope::Rpc,
        expiry,
    )?;
    // `issue` records `api_key.issued` in this transaction; no second event.
    issue(tx, &hasher, &request).await
}

/// Delete an active native key owned by the current user. Self-revocation is
/// allowed; the next transaction on every replica observes the deletion.
pub async fn revoke(tx: &mut Transaction, key: &str) -> Result<bool> {
    gate(tx).await?;
    let hasher = hasher(tx).await?;
    let (id, mcp) = key_id(tx, &hasher, key, None, REVOKE_INVALID).await?;
    delete_audited(tx, id, mcp).await
}

/// Self-service operates only under a resolved, non-elevated interactive user session. Ownership
/// comes from that session even when the connection owner also administers the server.
pub fn require_connection_owner(tx: &Transaction) -> Result<()> {
    let env = tx.env();
    let caller = env.principal();
    if caller.kind() != PrincipalKind::User
        || !caller.resolution().is_resolved()
        || caller.scope().is_some()
        || caller.actor().is_some()
        || env.su()
    {
        return Err(Error::access(
            "Manage MCP connections from your signed-in user session.",
        ));
    }
    Ok(())
}

/// Revoke one owned MCP bearer, including expired credentials. A missing, foreign, legacy or
/// other-audience id yields the same refusal. Owners can still revoke after new issuance is disabled.
pub async fn revoke_mcp_connection(tx: &mut Transaction, id: i64) -> Result<bool> {
    require_connection_owner(tx)?;
    let actor = tx.env().user_id().get();
    let rows = tx.query("SELECT id FROM res_users_apikeys WHERE id=$1 AND user_id=$2 AND kind='agent' AND scope='mcp'
         AND capabilities='none' AND digest IS NOT NULL AND legacy_hash IS NULL FOR UPDATE", &[&id,&actor]).await?;
    if rows.is_empty() {
        return Err(Error::access("MCP connection is unavailable."));
    }
    delete_audited(tx, id, true).await
}

async fn delete_audited(tx: &mut Transaction, id: i64, mcp: bool) -> Result<bool> {
    let deleted = tx
        .execute("DELETE FROM res_users_apikeys WHERE id=$1", &[&id])
        .await?;
    if deleted == 1 {
        // Commit publishes cache:apikeys on signal-enabled nodes atomically
        // with deletion; native verification itself never caches acceptance.
        tx.invalidate_ormcache("apikeys");
        // The audit event commits with the deletion. The cause comes from the
        // transaction's own authenticated actor, never from caller input.
        let revoked = ApiKeyId::new(id).map_err(|error| {
            Error::programming("a later release revoked an invalid key id").with_source(error)
        })?;
        let cause = match key_actor(tx.env().principal())? {
            Some((actor, _)) if actor == revoked => RevokeCause::SelfRevoked,
            Some((actor, _)) => RevokeCause::Programmatic { by_key: actor },
            None => RevokeCause::Owner,
        };
        let owner = tx.env().user_id();
        tx.audit_auth(AuthEvent::ApiKeyRevoked(ApiKeyRevoked::new(
            revoked,
            owner,
            if mcp {
                erp_orm::KeyKind::Agent
            } else {
                erp_orm::KeyKind::User
            },
            if mcp {
                KeyRouteScope::Mcp
            } else {
                KeyRouteScope::Rpc
            },
            cause,
        )))?;
    }
    Ok(deleted == 1)
}

/// Delete at most `limit` expired keys in this transaction. Only core System
/// may collect; user elevation does not confer collection authority. Concurrent
/// collectors skip locked rows. Inclusive expiry matches bearer verification.
/// No process-local cursor or leader is required; rollback releases all work.
///
/// # Errors
/// Validation unless `limit` is in `1..=`[`MAX_COLLECTED_KEYS`] (1000); Access for non-System principals;
/// database/concurrency errors propagate for whole-transaction retry.
pub async fn collect_expired(tx: &mut Transaction, limit: u32) -> Result<u64> {
    if tx.env().principal().kind() != PrincipalKind::System
        || tx.env().principal().actor().is_some()
    {
        return Err(Error::access(
            "API key collection requires a core System principal",
        ));
    }
    if usize::try_from(limit).map_or(true, |l| l == 0 || l > MAX_COLLECTED_KEYS) {
        return Err(Error::validation(format!(
            "API key collection limit must be between 1 and {MAX_COLLECTED_KEYS}"
        )));
    }
    // Raw-only: scheduled collection intentionally uses READ COMMITTED.
    let rows = tx.query("WITH expired AS (SELECT id FROM res_users_apikeys WHERE expiration_date < now() AT TIME ZONE 'utc' ORDER BY expiration_date,id LIMIT $1 FOR UPDATE SKIP LOCKED) DELETE FROM res_users_apikeys k USING expired e WHERE k.id=e.id RETURNING k.id::int8", &[&i64::from(limit)]).await?;
    if rows.is_empty() {
        return Ok(0);
    }
    tx.invalidate_ormcache("apikeys");
    // One event names the collected chunk (at most 1000 ids, the same bound as `limit`);
    // it commits with the deletion, so a rolled back batch leaves no record.
    let mut ids = Vec::with_capacity(rows.len());
    for row in &rows {
        let id: i64 = column(row, 0)?;
        ids.push(ApiKeyId::new(id).map_err(|error| {
            Error::programming("a later release collected an invalid key id").with_source(error)
        })?);
    }
    tx.audit_origin(AuditOrigin::Auth)?;
    tx.audit_auth(AuthEvent::ApiKeysCollected(ApiKeysCollected::new(ids)?))?;
    Ok(rows.len() as u64)
}

#[cfg(test)]
mod deferred_key_tests {
    use super::*;
    use erp_orm::{MethodAllow, ModelAllow, PrincipalBuilder, Scope, UserId};

    #[test]
    fn only_direct_sessions_or_unrestricted_named_user_keys_may_defer_writes() -> Result<()> {
        let user = UserId::new(9)?;
        let key = ApiKeyId::new(11)?;
        let session = PrincipalBuilder::user(user).build()?;
        assert_eq!(background_user_key(&session)?, None);
        for (read_only, methods, eligible) in [
            (false, MethodAllow::All, true),
            (true, MethodAllow::All, false),
            (false, MethodAllow::named(["read"])?, false),
        ] {
            let scope = Scope::builder(key, "cashier")
                .models(ModelAllow::All)
                .methods(methods)
                .read_only(read_only)
                .build()?;
            let p = PrincipalBuilder::user(user).scope(scope).build()?;
            assert_eq!(background_user_key(&p).ok(), eligible.then_some(Some(key)));
        }
        Ok(())
    }
}
