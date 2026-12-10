// SPDX-License-Identifier: MIT OR Apache-2.0
//! Browser-only custody of a vault key. No public method accepts a claimed user or a key.
mod lifecycle;
pub(crate) use lifecycle::rotation_kind;
mod wrap;
use super::{CheckedSession, SessionSecret};
use erp_fields::{Error, Result};
use erp_orm::{Transaction, UserId, field_encryption::VaultKey};
use serde::{Deserialize, Serialize};
use tokio_postgres::Row;
use zeroize::{Zeroize, Zeroizing};

/// Browser request, with a distinct argument list for every operation. Secrets are wiped on drop.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum VaultRequest {
    /// Start the vault and produce its recovery code.
    Found { vault: String, passphrase: String },
    /// Open it for this browser session.
    Open { vault: String, passphrase: String },
    /// Forget this session's copy.
    Lock { vault: String },
    /// A steward issues a short-lived code for one member.
    Invite { vault: String, target: i64 },
    /// Consume an invitation and choose a passphrase.
    Redeem {
        vault: String,
        code: String,
        passphrase: String,
    },
    /// Remove all copies held by a member.
    Revoke { vault: String, target: i64 },
    /// A steward consumes the recovery code and obtains a replacement.
    Recover {
        vault: String,
        code: String,
        passphrase: String,
    },
    /// Reseal data under a new epoch and re-invite the other members.
    Rotate { vault: String, passphrase: String },
}

impl VaultRequest {
    fn name(&self) -> &str {
        match self {
            Self::Found { vault, .. }
            | Self::Open { vault, .. }
            | Self::Lock { vault }
            | Self::Invite { vault, .. }
            | Self::Redeem { vault, .. }
            | Self::Revoke { vault, .. }
            | Self::Recover { vault, .. }
            | Self::Rotate { vault, .. } => vault,
        }
    }
}
impl Drop for VaultRequest {
    fn drop(&mut self) {
        match self {
            Self::Found { passphrase, .. }
            | Self::Open { passphrase, .. }
            | Self::Rotate { passphrase, .. } => passphrase.zeroize(),
            Self::Redeem {
                code, passphrase, ..
            }
            | Self::Recover {
                code, passphrase, ..
            } => {
                code.zeroize();
                passphrase.zeroize();
            }
            _ => {}
        }
    }
}
/// Secrets are delivered to the authenticated caller once, after commit.
#[derive(Serialize)]
pub struct VaultReply {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    job_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    epoch: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery_code: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    invitations: Vec<Invitation>,
}
#[derive(Serialize)]
struct Invitation {
    user: i64,
    code: String,
}
impl Drop for VaultReply {
    fn drop(&mut self) {
        self.code.zeroize();
        self.recovery_code.zeroize();
        for invite in &mut self.invitations {
            invite.code.zeroize();
        }
    }
}
impl VaultReply {
    fn success() -> Self {
        Self {
            ok: true,
            job_id: None,
            epoch: None,
            code: None,
            recovery_code: None,
            invitations: vec![],
        }
    }
}

fn denied() -> Error {
    Error::access("Vault credentials or authority were refused.")
}
fn aad(db: &str, vault: &str, epoch: i64, purpose: &str, uid: i64, sid: &str) -> String {
    format!("ERPForAll/vault/v1/{db}/{vault}/{epoch}/{purpose}/{uid}/{sid}")
}
fn session_key(secret: &SessionSecret) -> wrap::Key {
    wrap::derived("session", secret.to_cookie().as_bytes())
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct SessionGrant {
    db: String,
    vault: String,
    epoch: i64,
    wrapped: Option<String>,
    valid: bool,
}

// A correlated index probe makes this empty for accounts that have no member copy. A browser
// request holds the shared lock through the last use of the key. A non-MVCC xid watermark
// also detects a writer that finished between taking the repeatable-read snapshot and the lock.
pub(super) const GRANT_SELECT:&str = ", (SELECT json_agg(json_build_object(
 'db',(SELECT value FROM ir_config_parameter WHERE key='database.uuid'),
 'vault',m.vault,'epoch',v.epoch,'wrapped',encode(w.wrapped,'hex'),
 'valid',CASE WHEN w.wrapped IS NULL THEN true
              WHEN pg_try_advisory_xact_lock_shared(hashtextextended('erpforall.vault:'||m.vault,0))
              THEN COALESCE(pg_visible_in_snapshot(pg_sequence_last_value('erp_vault_change')::text::xid8,pg_current_snapshot()),true)
              ELSE false END
 ) ORDER BY m.vault)::text FROM erp_vault_member m JOIN ir_vault v ON v.name=m.vault AND v.active
 LEFT JOIN erp_vault_session w ON w.vault=m.vault AND w.uid=m.uid AND w.session_id=s.id
 AND w.epoch=v.epoch AND w.expires_at>clock_timestamp() AND s.sid_digest=d.digest
 WHERE m.uid=s.user_id) AS vault_grants";

pub(super) fn session_grants(row: &Row) -> Result<Vec<SessionGrant>> {
    if row
        .columns()
        .last()
        .is_none_or(|c| c.name() != "vault_grants")
    {
        return Ok(vec![]);
    }
    let text: Option<&str> = row
        .try_get("vault_grants")
        .map_err(|_| Error::db("Invalid vault session metadata."))?;
    text.map(|text| {
        serde_json::from_str(text).map_err(|_| Error::db("Invalid stored vault grants."))
    })
    .transpose()
    .map(Option::unwrap_or_default)
}
pub(super) async fn bind(
    tx: &mut Transaction,
    session: &CheckedSession,
    secret: &SessionSecret,
) -> Result<()> {
    let mut key = None;
    for grant in &session.vaults {
        if !grant.valid {
            return Err(Error::new(
                erp_fields::ErrorKind::Concurrency,
                "Vault custody changed. Retry the request.",
            ));
        }
        let member = tx
            .registry()
            .vault(&grant.vault)
            .ok_or_else(denied)?
            .member_group;
        if !tx.has_group(&tx.env(), member).await? {
            continue;
        }
        let uid = session.user();
        if let Some(text) = &grant.wrapped {
            let wrapped = decode_hex(text)?;
            let clear = wrap::open(
                key.get_or_insert_with(|| session_key(secret)),
                &aad(
                    &grant.db,
                    &grant.vault,
                    grant.epoch,
                    "session",
                    uid.get(),
                    &session.id().to_text(),
                ),
                &wrapped,
                false,
            )?;
            tx.bind_vault_key(uid, VaultKey::new(&grant.vault, grant.epoch, *clear)?)?;
        } else {
            tx.bind_locked_vault(uid, &grant.vault)?;
        }
    }
    Ok(())
}
fn decode_hex(text: &str) -> Result<Vec<u8>> {
    if text.len() != 120 || !text.is_ascii() {
        return Err(denied());
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| denied()))
        .collect()
}

/// In the same transaction that changes the cookie digest, replace each still-open copy.
/// The parent session row has been locked by the digest compare-and-swap. A concurrent
/// admission/lock cannot refresh an old-secret copy after this transaction commits.
pub(super) async fn rotate_session(
    tx: &mut Transaction,
    session: &CheckedSession,
    previous: &SessionSecret,
    next: &SessionSecret,
) -> Result<()> {
    let sid = session.id().to_text();
    let uid = session.user().get();
    let rows=tx.query("SELECT w.vault,w.epoch,w.wrapped,(SELECT value FROM ir_config_parameter WHERE key='database.uuid')
      FROM erp_vault_session w JOIN ir_vault v ON v.name=w.vault AND v.active AND v.epoch=w.epoch
      WHERE w.session_id=$1::text::uuid AND w.uid=$2 AND w.expires_at>clock_timestamp() ORDER BY w.vault FOR UPDATE OF w",&[&sid,&uid]).await?;
    let (previous, next) = (session_key(previous), session_key(next));
    for row in &rows {
        let vault: &str = row.try_get(0).map_err(|_| denied())?;
        let epoch: i64 = row.try_get(1).map_err(|_| denied())?;
        let old: &[u8] = row.try_get(2).map_err(|_| denied())?;
        let db: &str = row.try_get(3).map_err(|_| denied())?;
        let identity = aad(db, vault, epoch, "session", uid, &sid);
        let key = wrap::open(&previous, &identity, old, false)?;
        let wrapped = wrap::seal(&next, &identity, &key, false)?;
        tx.execute(
            "UPDATE erp_vault_session SET wrapped=$3 WHERE session_id=$1::text::uuid AND vault=$2",
            &[&sid, &vault, &wrapped],
        )
        .await?;
    }
    Ok(())
}
