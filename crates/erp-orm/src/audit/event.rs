//! Typed auth lifecycle and owner-maintenance events (the `events` array of a row).
//!
//! No constructor takes a key string, digest, display prefix, key name, password, hash, token,
//! cookie, login text, address, issuer subject or provider assertion (decision
//! L11). Every value is an id, a closed enum, a flag or a count, so none can carry a credential.

use erp_fields::{Result, Uuid};
use serde_json::{Value, json};

use super::MAX_COLLECTED_KEYS;
use crate::{ApiKeyId, KeyKind, UserId};

/// Closed identifiers of the accounting lock-date policy. Exhaustive for security consumers:
/// adding a field must make each policy match decide its applicability explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountLockField {
    /// Global fiscal-year date.
    FiscalYear,
    /// Sales journal date.
    Sale,
    /// Purchase journal date.
    Purchase,
    /// Tax-report date.
    Tax,
    /// Irreversible hard date.
    Hard,
}
impl AccountLockField {
    /// Stable technical field identifier; never supplied as arbitrary input text.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FiscalYear => "fiscalyear_lock_date",
            Self::Sale => "sale_lock_date",
            Self::Purchase => "purchase_lock_date",
            Self::Tax => "tax_lock_date",
            Self::Hard => "hard_lock_date",
        }
    }
}
/// A company lock date changed, committed with its policy mutation.
/// Actor/time are the audit row's existing attribution and database timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AccountLockDateChanged {
    company: i64,
    field: AccountLockField,
    old: Option<erp_fields::Date>,
    new: Option<erp_fields::Date>,
}
impl AccountLockDateChanged {
    /// Validate the closed evidence payload; no text or arbitrary JSON is accepted.
    /// # Errors
    /// `Programming` for invalid company, unchanged dates, or dates outside PostgreSQL's domain.
    pub fn new(
        company: i64,
        field: AccountLockField,
        old: Option<erp_fields::Date>,
        new: Option<erp_fields::Date>,
    ) -> Result<Self> {
        if company <= 0 {
            return Err(erp_fields::Error::programming(
                "Account lock-date audit requires a positive company id.",
            ));
        }
        if old == new {
            return Err(erp_fields::Error::programming(
                "Account lock-date audit requires a changed date.",
            ));
        }
        // DATE's wire/storage domain (erp-fields/src/pg.rs), not an operator setting.
        if old
            .into_iter()
            .chain(new)
            .any(|d| !(-2_440_588..=2_145_042_905).contains(&d.days()))
        {
            return Err(erp_fields::Error::programming(
                "Account lock-date audit date is outside PostgreSQL's date range.",
            ));
        }
        Ok(Self {
            company,
            field,
            old,
            new,
        })
    }
}

/// The route audience of an API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyRouteScope {
    /// JSON-2 and RPC bearer routes.
    Rpc,
    /// MCP routes.
    Mcp,
}

impl KeyRouteScope {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Rpc => "rpc",
            Self::Mcp => "mcp",
        }
    }
}

const fn kind_str(kind: KeyKind) -> &'static str {
    match kind {
        KeyKind::User => "user",
        KeyKind::Agent => "agent",
        KeyKind::Service => "service",
    }
}

/// Why a key was revoked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RevokeCause {
    /// The key revoked itself.
    SelfRevoked,
    /// Its owner revoked it with another credential.
    Owner,
    /// An administrator revoked it.
    Administrator,
    /// A renewal replaced it.
    Renewed {
        /// The replacement key.
        replacement: ApiKeyId,
    },
    /// Another key revoked it programmatically.
    Programmatic {
        /// The revoking key.
        by_key: ApiKeyId,
    },
    /// Its owner was deactivated.
    UserDeactivated,
    /// An operator revoked it on the owner connection (`erp auth emergency-revoke`).
    Emergency,
}

impl RevokeCause {
    fn to_json(self) -> Value {
        match self {
            Self::SelfRevoked => json!({"kind": "self"}),
            Self::Owner => json!({"kind": "owner"}),
            Self::Administrator => json!({"kind": "administrator"}),
            Self::Renewed { replacement } => {
                json!({"kind": "renewed", "replacement": replacement.get()})
            }
            Self::Programmatic { by_key } => {
                json!({"kind": "programmatic", "by_key": by_key.get()})
            }
            Self::UserDeactivated => json!({"kind": "user_deactivated"}),
            Self::Emergency => json!({"kind": "emergency"}),
        }
    }
}

/// Why sessions were revoked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionCause {
    /// The user asked (devices page).
    UserRequest,
    /// An administrator revoked them.
    Administrator,
    /// The password changed.
    PasswordChanged,
    /// The user was deactivated.
    UserDeactivated,
    /// The database secret rotated.
    SecretRotated,
    /// An operator revoked them on the owner connection (`erp auth emergency-revoke`).
    Emergency,
}

impl SessionCause {
    const fn as_str(self) -> &'static str {
        match self {
            Self::UserRequest => "user_request",
            Self::Administrator => "administrator",
            Self::PasswordChanged => "password_changed",
            Self::UserDeactivated => "user_deactivated",
            Self::SecretRotated => "secret_rotated",
            Self::Emergency => "emergency",
        }
    }
}

/// Why an operator ran the emergency revocation. A closed list: no free text, ticket number or
/// operator name reaches the audit row (decision D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EmergencyReason {
    /// A credential is known or suspected to be in the wrong hands.
    Compromised,
    /// A device or a stored credential was lost.
    Lost,
    /// The person or service left; their access ends.
    Offboarding,
    /// Any other incident response.
    Incident,
}

impl EmergencyReason {
    /// The text recorded in the row, and the value of `--reason`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Compromised => "compromised",
            Self::Lost => "lost",
            Self::Offboarding => "offboarding",
            Self::Incident => "incident",
        }
    }
}

/// Who linked or unlinked an external identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LinkedBy {
    /// The user, through an authenticated session.
    User,
    /// An administrator.
    Administrator,
    /// First login provisioning.
    Provisioning,
}

impl LinkedBy {
    const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Administrator => "administrator",
            Self::Provisioning => "provisioning",
        }
    }
}

/// An API key was issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyIssued {
    key: ApiKeyId,
    owner: UserId,
    created_by: UserId,
    kind: KeyKind,
    route: KeyRouteScope,
    capabilities_subject: bool,
    read_only: bool,
    expires_utc_micros: Option<i64>,
    model_allowlist_len: Option<u16>,
    method_allowlist_len: Option<u16>,
}

impl ApiKeyIssued {
    /// A key's issuance. `capabilities_subject` is whether it inherits its subject's
    /// capabilities; the allowlist lengths are counts, never the names.
    #[allow(
        clippy::too_many_arguments,
        reason = "one flat typed record of the issuance"
    )]
    pub fn new(
        key: ApiKeyId,
        owner: UserId,
        created_by: UserId,
        kind: KeyKind,
        route: KeyRouteScope,
        capabilities_subject: bool,
        read_only: bool,
        expires_utc_micros: Option<i64>,
        model_allowlist_len: Option<u16>,
        method_allowlist_len: Option<u16>,
    ) -> Self {
        Self {
            key,
            owner,
            created_by,
            kind,
            route,
            capabilities_subject,
            read_only,
            expires_utc_micros,
            model_allowlist_len,
            method_allowlist_len,
        }
    }
}

/// An API key was revoked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyRevoked {
    key: ApiKeyId,
    owner: UserId,
    kind: KeyKind,
    route: KeyRouteScope,
    cause: RevokeCause,
}

impl ApiKeyRevoked {
    /// A key's revocation.
    pub fn new(
        key: ApiKeyId,
        owner: UserId,
        kind: KeyKind,
        route: KeyRouteScope,
        cause: RevokeCause,
    ) -> Self {
        Self {
            key,
            owner,
            kind,
            route,
            cause,
        }
    }
}

/// Expired keys were collected (one event per collected chunk).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeysCollected {
    keys: Vec<ApiKeyId>,
}

impl ApiKeysCollected {
    /// The collected key ids, `1..=`[`MAX_COLLECTED_KEYS`] of them.
    ///
    /// # Errors
    ///
    /// `Validation` for none or more than [`MAX_COLLECTED_KEYS`].
    pub fn new(keys: Vec<ApiKeyId>) -> Result<Self> {
        if keys.is_empty() || keys.len() > MAX_COLLECTED_KEYS {
            return Err(erp_fields::Error::validation(format!(
                "audit: a collection event names 1 to {MAX_COLLECTED_KEYS} keys, got {}",
                keys.len()
            )));
        }
        Ok(Self { keys })
    }
}

/// One session was revoked explicitly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRevoked {
    session: Uuid,
    user: UserId,
    cause: SessionCause,
}

impl SessionRevoked {
    /// A session's revocation; `session` is the server-side session id, never the cookie.
    pub fn new(session: Uuid, user: UserId, cause: SessionCause) -> Self {
        Self {
            session,
            user,
            cause,
        }
    }
}

/// All sessions of a user were revoked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserSessionsRevoked {
    user: UserId,
    cause: SessionCause,
    count: u32,
}

impl UserSessionsRevoked {
    /// The revocation of `count` sessions of `user`.
    pub fn new(user: UserId, cause: SessionCause, count: u32) -> Self {
        Self { user, cause, count }
    }
}

/// The header of one emergency revocation: why it ran and how many keys and sessions it ended.
/// The ended credentials follow in the same row as [`ApiKeyRevoked`], [`SessionRevoked`] and
/// [`UserSessionsRevoked`] events with cause `emergency`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmergencyRevocation {
    reason: EmergencyReason,
    keys: u32,
    sessions: u32,
}

impl EmergencyRevocation {
    /// An emergency revocation of `keys` API keys and `sessions` sessions.
    pub fn new(reason: EmergencyReason, keys: u32, sessions: u32) -> Self {
        Self {
            reason,
            keys,
            sessions,
        }
    }
}

/// A password was changed (the password itself is never recorded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordChanged {
    user: UserId,
    by: UserId,
}

impl PasswordChanged {
    /// `user`'s password changed by `by`.
    pub fn new(user: UserId, by: UserId) -> Self {
        Self { user, by }
    }
}

/// An external identity row was linked to or unlinked from a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityLink {
    identity_row: i64,
    user: UserId,
    provider_id: i64,
    by: LinkedBy,
}

impl IdentityLink {
    /// Row ids only: never the issuer subject, login or assertion.
    pub fn new(identity_row: i64, user: UserId, provider_id: i64, by: LinkedBy) -> Self {
        Self {
            identity_row,
            user,
            provider_id,
            by,
        }
    }
}

/// The database secret rotated to a new key id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRotated {
    new_kid: i16,
}

impl SecretRotated {
    /// The key id of the new secret (never the secret).
    pub fn new(new_kid: i16) -> Self {
        Self { new_kid }
    }
}

/// Closed outcome of an owner-operated attachment peer probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// A new attempt invalidated previous admission.
    Started,
    /// The attempt failed or was cancelled.
    Failed,
    /// Both transcripts and private cleanup were verified.
    Verified,
}
impl ProbeOutcome {
    fn text(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Failed => "failed",
            Self::Verified => "verified",
        }
    }
}
/// Credential-free peer-probe result, committed with its durable evidence state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttachmentProbeRecorded {
    store: i16,
    session: Uuid,
    outcome: ProbeOutcome,
    participants: Vec<String>,
}
impl AttachmentProbeRecorded {
    /// Construct a bounded operator event containing node identifiers and a closed outcome.
    /// Node names are retained after the current evidence row is replaced; host paths are excluded.
    /// # Errors
    /// `Programming` for invalid store/session or anything other than one or two distinct,
    /// nonempty ASCII-graphic node identifiers of at most 63 bytes.
    pub fn new(
        store: i16,
        session: Uuid,
        outcome: ProbeOutcome,
        participants: &[&str],
    ) -> Result<Self> {
        if store <= 0 || session.is_nil() {
            return Err(erp_fields::Error::programming(
                "Attachment probe audit requires a positive store and nonnil session",
            ));
        }
        if !(1..=2).contains(&participants.len())
            || participants.iter().any(|node| {
                node.is_empty() || node.len() > 63 || !node.bytes().all(|b| b.is_ascii_graphic())
            })
            || (participants.len() == 2 && participants[0] == participants[1])
        {
            return Err(erp_fields::Error::programming(
                "Attachment probe audit requires one or two distinct bounded node identifiers",
            ));
        }
        Ok(Self {
            store,
            session,
            outcome,
            participants: participants.iter().map(|node| (*node).to_owned()).collect(),
        })
    }
}

/// The recorded attachment-ownership identity of a restored or cloned database was replaced.
/// Each identity is `(cluster system identifier, database OID, incarnation)`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttachmentIdentityRebased {
    old: (u64, u32, Uuid),
    new: (u64, u32, Uuid),
}
impl AttachmentIdentityRebased {
    /// Construct the operator event from the replaced and the newly recorded identity.
    /// # Errors
    /// `Programming` for a zero identifier or OID, a nil incarnation or a reused incarnation.
    pub fn new(old: (u64, u32, Uuid), new: (u64, u32, Uuid)) -> Result<Self> {
        if [old, new]
            .iter()
            .any(|(system, oid, incarnation)| *system == 0 || *oid == 0 || incarnation.is_nil())
            || old.2 == new.2
        {
            return Err(erp_fields::Error::programming(
                "Attachment identity rebase audit requires two positive identities with distinct nonnil incarnations",
            ));
        }
        Ok(Self { old, new })
    }
}

/// A typed lifecycle or owner-maintenance event, recorded with
/// [`Transaction::audit_auth`](crate::Transaction::audit_auth).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuthEvent {
    /// A form key created a record. The event contains only the technical model and identifiers.
    IntakeCreated {
        key: ApiKeyId,
        model: &'static str,
        record: i64,
    },
    /// A user's group membership changed.
    MembershipChanged {
        user: i64,
        group: i64,
        granted: bool,
    },
    /// An access policy row changed.
    PolicyRowChanged {
        field_access: bool,
        row: i64,
        change: PolicyRowChange,
    },
    /// The host changed the database's protection state.
    ProtectionSwitched { enabled: bool },
    /// An authenticated browser changed custody. Only the declared vault, operation and affected user leave the ceremony.
    VaultChanged {
        vault: String,
        operation: VaultOperation,
        target: Option<i64>,
    },
    /// A company lock-date policy changed.
    AccountLockDateChanged(AccountLockDateChanged),
    /// An owner-operated attachment peer probe changed state.
    AttachmentProbeRecorded(AttachmentProbeRecorded),
    /// An operator re-recorded the attachment-ownership identity of a copied database.
    AttachmentIdentityRebased(AttachmentIdentityRebased),
    /// A key was issued.
    ApiKeyIssued(ApiKeyIssued),
    /// A key was revoked.
    ApiKeyRevoked(ApiKeyRevoked),
    /// Expired keys were collected.
    ApiKeysCollected(ApiKeysCollected),
    /// One session was revoked.
    SessionRevoked(SessionRevoked),
    /// All sessions of a user were revoked.
    UserSessionsRevoked(UserSessionsRevoked),
    /// A password changed.
    PasswordChanged(PasswordChanged),
    /// An identity was linked.
    IdentityLinked(IdentityLink),
    /// An identity was unlinked.
    IdentityUnlinked(IdentityLink),
    /// The database secret rotated.
    DatabaseSecretRotated(SecretRotated),
    /// An operator ended keys or sessions on the owner connection.
    EmergencyRevocation(EmergencyRevocation),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
/// A closed set of vault custody events.
pub enum VaultOperation {
    /// Founded vault custody.
    Founded,
    /// Opened vault custody.
    Opened,
    /// Locked vault custody.
    Locked,
    /// Invited vault custody.
    Invited,
    /// Redeemed vault custody.
    Redeemed,
    /// Revoked vault custody.
    Revoked,
    /// Recovered vault custody.
    Recovered,
    /// Queued a vault rotation.
    RotationQueued,
    /// Rotated vault custody.
    Rotated,
    /// Refused vault custody.
    Refused,
}

/// Operation on an access or field-access rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyRowChange {
    /// Created rule.
    Created,
    /// Changed rule.
    Updated,
    /// Deleted rule.
    Deleted,
}
impl AuthEvent {
    /// The event as the JSON object stored in the `events` array: stable keys, integers only.
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Self::IntakeCreated { key, model, record } => {
                json!({"type":"form","event":"record.created","key":key.get(),"model":model,"record":record})
            }
            Self::VaultChanged {
                vault,
                operation,
                target,
            } => json!({"type":"vault","event":operation,"vault":vault,"user":target}),
            Self::MembershipChanged {
                user,
                group,
                granted,
            } => json!({
                "type": "access", "event": "membership.changed", "user": user, "group": group, "granted": granted
            }),
            Self::ProtectionSwitched { enabled } => {
                json!({"type": "access", "event": "protection.switched", "enabled": enabled})
            }
            Self::PolicyRowChanged {
                field_access,
                row,
                change,
            } => json!({
                "type": "access", "event": "policy.changed", "field_access": field_access, "row": row,
                "operation": match change { PolicyRowChange::Created => "create", PolicyRowChange::Updated => "write", PolicyRowChange::Deleted => "unlink" }
            }),
            Self::AccountLockDateChanged(e) => json!({
                "type":"account", "event":"account.lock_date_changed", "company_id":e.company,
                "field":e.field.as_str(), "old_days":e.old.map(|d|d.days()), "new_days":e.new.map(|d|d.days())
            }),
            Self::AttachmentProbeRecorded(e) => {
                json!({"type":"attachment","event":"attachment.peer_probe","store_id":e.store,"session":e.session.to_string(),"outcome":e.outcome.text(),"participants":e.participants})
            }
            // System identifiers are text: a u64 does not survive every JSON number reader.
            Self::AttachmentIdentityRebased(e) => json!({
                "type":"attachment", "event":"attachment.identity_rebased",
                "old_system_identifier":e.old.0.to_string(), "old_database_oid":e.old.1,
                "old_incarnation":e.old.2.to_string(),
                "new_system_identifier":e.new.0.to_string(), "new_database_oid":e.new.1,
                "new_incarnation":e.new.2.to_string(),
            }),
            Self::ApiKeyIssued(e) => json!({
                "type": "auth", "event": "api_key.issued",
                "key_id": e.key.get(), "owner": e.owner.get(), "created_by": e.created_by.get(),
                "key_kind": kind_str(e.kind), "route": e.route.as_str(),
                "capabilities_subject": e.capabilities_subject, "read_only": e.read_only,
                "expires_utc_micros": e.expires_utc_micros,
                "model_allowlist_len": e.model_allowlist_len,
                "method_allowlist_len": e.method_allowlist_len,
            }),
            Self::ApiKeyRevoked(e) => json!({
                "type": "auth", "event": "api_key.revoked",
                "key_id": e.key.get(), "owner": e.owner.get(),
                "key_kind": kind_str(e.kind), "route": e.route.as_str(),
                "cause": e.cause.to_json(),
            }),
            Self::ApiKeysCollected(e) => json!({
                "type": "auth", "event": "api_keys.collected",
                "key_ids": e.keys.iter().map(|k| k.get()).collect::<Vec<_>>(),
            }),
            Self::SessionRevoked(e) => json!({
                "type": "auth", "event": "session.revoked",
                "session": e.session.to_string(), "user": e.user.get(),
                "cause": e.cause.as_str(),
            }),
            Self::UserSessionsRevoked(e) => json!({
                "type": "auth", "event": "user_sessions.revoked",
                "user": e.user.get(), "cause": e.cause.as_str(), "count": e.count,
            }),
            Self::PasswordChanged(e) => json!({
                "type": "auth", "event": "password.changed",
                "user": e.user.get(), "by": e.by.get(),
            }),
            Self::IdentityLinked(e) => identity_json("identity.linked", e),
            Self::IdentityUnlinked(e) => identity_json("identity.unlinked", e),
            Self::DatabaseSecretRotated(e) => json!({
                "type": "auth", "event": "database_secret.rotated", "new_kid": e.new_kid,
            }),
            Self::EmergencyRevocation(e) => json!({
                "type": "auth", "event": "emergency.revocation",
                "reason": e.reason.as_str(), "keys": e.keys, "sessions": e.sessions,
            }),
        }
    }
}

fn identity_json(event: &str, link: &IdentityLink) -> Value {
    json!({
        "type": "auth", "event": event,
        "identity_row": link.identity_row, "user": link.user.get(),
        "provider_id": link.provider_id, "by": link.by.as_str(),
    })
}
