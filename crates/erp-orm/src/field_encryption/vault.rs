// SPDX-License-Identifier: MIT OR Apache-2.0
//! Session-bound keys for fields owned by a vault. Only verified native
//! authentication and job handlers can install one in a transaction.

use std::{collections::BTreeMap, fmt, sync::Arc};

use erp_fields::{Condition, Error, Result};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{FieldKey, FieldKeys, KEY_LEN, XChaCha20Poly1305};
use crate::{AccessPolicy, Principal, PrincipalKind, QualifiedXmlId, Transaction, UserId};
use chacha20poly1305::KeyInit;

/// An unwrapped vault key for a single epoch. Its material is never formatted or serialized.
pub struct VaultKey {
    pub(super) name: String,
    pub(super) epoch: i64,
    pub(super) keys: FieldKeys,
    raw: Zeroizing<[u8; KEY_LEN]>,
}

impl VaultKey {
    /// Construct the field codec from key material unwrapped by the session, job
    /// or lifecycle handler. The full vault name and epoch domain-separate the
    /// cipher. The compact header identifies the epoch without storing its key.
    pub fn new(vault: &str, epoch: i64, bytes: [u8; KEY_LEN]) -> Result<Self> {
        let bytes = Zeroizing::new(bytes);
        QualifiedXmlId::parse(vault)?;
        if epoch <= 0 {
            return Err(Error::programming("a vault epoch must be positive"));
        }
        let mut context = vault.as_bytes().to_vec();
        context.extend_from_slice(&epoch.to_be_bytes());
        let mut derived = Zeroizing::new([0u8; KEY_LEN]);
        Hkdf::<Sha256>::new(Some(b"erpforall.vault.fields.v1"), &bytes[..])
            .expand(&context, &mut derived[..])
            .map_err(|_| Error::internal("could not derive the vault field key"))?;
        // '!' is reserved: a key from a node key file cannot have this id.
        let id = key_id(vault, epoch);
        let cipher = XChaCha20Poly1305::new_from_slice(&derived[..])
            .map_err(|_| Error::internal("could not initialize the vault field cipher"))?;
        let fingerprint = Sha256::digest(&derived[..]).into();
        Ok(Self {
            raw: bytes,
            name: vault.to_owned(),
            epoch,
            keys: FieldKeys {
                keys: vec![FieldKey {
                    id,
                    cipher,
                    bytes: derived,
                }],
                fingerprint,
            },
        })
    }
}

pub(super) fn key_id(vault: &str, epoch: i64) -> String {
    let name_hash = Sha256::digest(vault.as_bytes());
    format!(
        "!{:02x}{:02x}{:02x}.{epoch:x}",
        name_hash[0], name_hash[1], name_hash[2]
    )
}

fn subject(principal: &Principal) -> Option<UserId> {
    (principal.kind() == PrincipalKind::User && principal.actor().is_none())
        .then(|| principal.subject())
}

#[derive(Default)]
pub(crate) struct VaultRing {
    pub(crate) policy: Option<Arc<dyn AccessPolicy>>,
    member: Option<UserId>,
    suspended: bool,
    authority_generation: u64,
    // Verified while holding the database's shared transaction fence.
    observed: BTreeMap<String, Option<i64>>,
    // A locked membership is installed only by the credential verifier.
    grants: BTreeMap<String, Option<VaultKey>>,
}

impl fmt::Debug for VaultRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultRing").finish_non_exhaustive()
    }
}

impl VaultRing {
    pub(crate) fn forget(&mut self) {
        self.authority_generation = self.authority_generation.wrapping_add(1);
        self.member = None;
        self.grants.clear();
        self.observed.clear();
    }

    pub(crate) fn verify_subject(&self, name: &str, principal: &Principal) -> Result<()> {
        if self.epoch(name).is_some()
            && (self.member.is_none() || self.member != subject(principal))
        {
            return Err(not_member(name));
        }
        self.keys(Some(name)).map(|_| ())
    }

    pub(crate) fn epoch(&self, name: &str) -> Option<i64> {
        self.observed
            .get(name)
            .copied()
            .flatten()
            .or_else(|| self.policy.as_ref().and_then(|p| p.vault_epoch(name)))
    }

    /// None means the field still follows the node's configured storage mode.
    pub(super) fn keys(&self, name: Option<&str>) -> Result<Option<&FieldKeys>> {
        let Some(name) = name else { return Ok(None) };
        let Some(epoch) = self.epoch(name) else {
            // Strictly local checks (including cache hits and NULL) cannot authorize
            // a fallback to node keys until this database has verified the cutover.
            if super::installed().is_some() && !self.observed.contains_key(name) {
                return Err(locked(name));
            }
            return Ok(None);
        };
        match self.grants.get(name) {
            Some(Some(key)) if key.epoch == epoch => Ok(Some(&key.keys)),
            Some(_) => Err(locked(name)),
            None => Err(not_member(name)),
        }
    }
}

fn locked(name: &str) -> Error {
    Error::access(format!("Vault '{name}' is locked.")).with_condition(Condition::VaultLocked)
}

fn not_member(name: &str) -> Error {
    Error::access(format!("Not a member of vault '{name}'."))
        .with_condition(Condition::NotVaultMember)
}

impl Transaction {
    /// Resolve the storage mode on the first explicit use of a keyed vault field.
    /// An authenticated active grant already holds its shared fence.
    pub(crate) fn prepare_vault_names<'a, 'n>(
        &'a mut self,
        spec: &erp_registry::ModelSpec,
        names: impl IntoIterator<Item = &'n str>,
    ) -> crate::transaction::Admit<'a> {
        use crate::transaction::Admit;
        if spec.field_vaults.is_empty() || super::installed().is_none() {
            return Admit::Ready(Some(Ok(())));
        }
        let mut needed = Vec::new();
        for name in names {
            if let Some(vault) = spec.field(name).and_then(|field| field.vault)
                && self.cache.vaults.epoch(vault).is_none()
                && !self.cache.vaults.observed.contains_key(vault)
                && !needed.contains(&vault)
            {
                needed.push(vault);
            }
        }
        if needed.is_empty() {
            return Admit::Ready(Some(Ok(())));
        }
        Admit::Pending(Box::pin(async move {
            for vault in needed {
                self.vault_epoch_for_use(vault).await?;
            }
            Ok(())
        }))
    }

    /// Check the mode of a declared vault before selecting its field or job codec.
    pub(crate) async fn vault_epoch_for_use(&mut self, vault: &str) -> Result<Option<i64>> {
        if self.registry().vault(vault).is_none() || super::installed().is_none() {
            return Ok(None);
        }
        if !self.cache.vaults.observed.contains_key(vault)
            && !self
                .cache
                .vaults
                .grants
                .get(vault)
                .is_some_and(Option::is_some)
        {
            self.observe_vault(vault).await?;
        }
        Ok(self.cache.vaults.epoch(vault))
    }

    pub(super) async fn observe_vault(&mut self, vault: &str) -> Result<()> {
        if self.route() != crate::route::Route::Primary {
            return Err(Error::access(format!(
                "Vault '{vault}' requires a transaction on the primary."
            )));
        }
        // A long-running REPEATABLE READ transaction may otherwise open the old
        // node-key versions even after the owner re-sealed every live row.
        let known_catalog = self.policy().has_vault_catalog();
        let exists = if known_catalog {
            true
        } else {
            self.query("SELECT to_regclass('ir_vault') IS NOT NULL", &[])
                .await?[0]
                .get(0)
        };
        let fence = "CASE WHEN pg_try_advisory_xact_lock_shared(hashtextextended('erpforall.vault:' || $1::text,0)) THEN COALESCE(pg_visible_in_snapshot(pg_sequence_last_value(to_regclass('public.erp_vault_change'))::text::xid8,pg_current_snapshot()),true) ELSE false END";
        let sql = if exists {
            format!("SELECT {fence}, (SELECT epoch FROM ir_vault WHERE name=$1 AND active)")
        } else {
            format!("SELECT {fence}, NULL::int8")
        };
        let rows = self.query(&sql, &[&vault]).await?;
        let row = rows
            .first()
            .ok_or_else(|| Error::invariant("vault state query returned no row"))?;
        if !row.get::<_, bool>(0) {
            return Err(locked(vault));
        }
        let active: Option<i64> = row.get(1);
        self.cache.vaults.observed.insert(vault.to_owned(), active);
        Ok(())
    }

    /// Run user-authored code without the session's vault authority. A dropped
    /// call drops its saved keys, and an error or a change of transaction or
    /// principal prevents them being restored.
    pub async fn without_vault_keys<T, F>(&mut self, work: F) -> Result<T>
    where
        F: AsyncFnOnce(&mut Transaction) -> Result<T>,
    {
        if self.cache.vaults.suspended || !self.cache.vaults.grants.values().any(Option::is_some) {
            return work(self).await;
        }
        self.invalidate_all().await?;
        let ring = &mut self.cache.vaults;
        let generation = ring.authority_generation;
        let saved = std::mem::take(&mut ring.grants);
        ring.suspended = true;
        let result = work(self).await;
        if result.is_ok() {
            self.invalidate_all().await?;
        }
        let ring = &mut self.cache.vaults;
        ring.suspended = false;
        if result.is_ok() && ring.authority_generation == generation {
            ring.grants = saved;
        }
        result
    }

    /// Install a verified request or job's key. The caller verifies live membership,
    /// session or ticket validity and holds the vault's shared transaction lock.
    pub fn bind_vault_key(&mut self, user: UserId, key: VaultKey) -> Result<()> {
        if self.cache.vaults.suspended || subject(self.env().principal()) != Some(user) {
            return Err(not_member(&key.name));
        }
        if self.cache.vaults.epoch(&key.name) != Some(key.epoch) {
            return Err(locked(&key.name));
        }
        self.cache.vaults.member = Some(user);
        self.cache.vaults.grants.insert(key.name.clone(), Some(key));
        Ok(())
    }

    /// Record a verified member whose session has no live key for this vault.
    pub fn bind_locked_vault(&mut self, user: UserId, name: &str) -> Result<()> {
        if self.cache.vaults.suspended || subject(self.env().principal()) != Some(user) {
            return Err(not_member(name));
        }
        self.cache.vaults.member = Some(user);
        self.cache.vaults.grants.insert(name.to_owned(), None);
        Ok(())
    }
}

fn ticket_context(user: UserId, name: &str, epoch: i64, aad: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update((name.len() as u64).to_be_bytes());
    digest.update(name.as_bytes());
    digest.update(epoch.to_be_bytes());
    digest.update(user.get().to_be_bytes());
    digest.update(aad);
    erp_fields::base64::encode(&digest.finalize())
}

impl Transaction {
    /// Wrap the bound member key with the node key for a durable job. The
    /// scheduler supplies authenticated context including database identity,
    /// job UUID, kind and expiry. The returned bytes contain no clear key.
    pub fn vault_ticket(&mut self, user: UserId, vault: &str, aad: &[u8]) -> Result<Vec<u8>> {
        let env = self.env();
        self.cache.vaults.verify_subject(vault, env.principal())?;
        if subject(env.principal()) != Some(user) {
            return Err(not_member(vault));
        }
        let key = self
            .cache
            .vaults
            .grants
            .get(vault)
            .and_then(Option::as_ref)
            .filter(|k| self.cache.vaults.epoch(vault) == Some(k.epoch))
            .ok_or_else(|| locked(vault))?;
        let context = ticket_context(user, vault, key.epoch, aad);
        super::keys_for("ir.vault.job.ticket", "key")?.seal(
            "ir.vault.job.ticket",
            &context,
            &key.raw[..],
        )
    }

    /// Open a claimed job's node-key ticket directly into its transaction.
    /// The scheduler holds the shared vault fence and checks live membership,
    /// expiry and the queue entry. A different job, member or epoch cannot
    /// authenticate the same envelope.
    pub fn bind_vault_ticket(
        &mut self,
        user: UserId,
        vault: &str,
        epoch: i64,
        aad: &[u8],
        envelope: &[u8],
    ) -> Result<()> {
        if self.cache.vaults.suspended || subject(self.env().principal()) != Some(user) {
            return Err(not_member(vault));
        }
        let context = ticket_context(user, vault, epoch, aad);
        let raw = super::keys_for("ir.vault.job.ticket", "key")?
            .open("ir.vault.job.ticket", &context, envelope)
            .map_err(|_| locked(vault))?;
        let bytes = raw.as_slice().try_into().map_err(|_| locked(vault))?;
        self.bind_vault_key(user, VaultKey::new(vault, epoch, bytes)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Elevation;
    use erp_fields::{Cell, Storage};
    const PAY: &str = "synthetic.payroll";

    #[test]
    fn locked_nonmembers_null_and_sudo_all_take_the_vault_decision() {
        let user = UserId::new(13).unwrap();
        let member = Principal::for_uid(user);
        let other = Principal::for_uid(UserId::new(22).unwrap());
        let mut ring = VaultRing::default();
        ring.observed.insert(PAY.into(), Some(1));
        assert_eq!(
            ring.verify_subject(PAY, &other.with_elevation(Elevation::Full))
                .unwrap_err()
                .condition(),
            Some(Condition::NotVaultMember)
        );
        ring.member = Some(user);
        ring.grants.insert(PAY.into(), None);
        assert_eq!(
            ring.verify_subject(PAY, &member).unwrap_err().condition(),
            Some(Condition::VaultLocked)
        );
        let column = super::super::Sealed {
            vault: Some(PAY),
            model: "fixture.wage",
            field: "amount",
            storage: Storage::Float,
        };
        assert_eq!(
            column
                .open_stored_cell(&ring, Cell::Null)
                .unwrap_err()
                .condition(),
            Some(Condition::VaultLocked)
        );
        assert_eq!(
            column.seal(&ring, Cell::Null).unwrap_err().condition(),
            Some(Condition::VaultLocked)
        );
        ring.grants
            .insert(PAY.into(), Some(VaultKey::new(PAY, 1, [51; 32]).unwrap()));
        ring.verify_subject(PAY, &member.with_elevation(Elevation::Full))
            .unwrap();
        assert!(
            ring.verify_subject(PAY, &member.switched_to(other.subject()))
                .is_err()
        );
        let sealed = column.seal(&ring, Cell::Float(1234.5)).unwrap();
        assert_eq!(
            column.open_stored_cell(&ring, sealed).unwrap(),
            Cell::Float(1234.5)
        );
        ring.observed.insert(PAY.into(), Some(2));
        assert_eq!(
            column
                .open_stored_cell(&ring, Cell::Null)
                .unwrap_err()
                .condition(),
            Some(Condition::VaultLocked)
        );
    }

    #[test]
    fn only_the_correct_vault_epoch_and_field_authenticate_an_envelope() {
        let key = VaultKey::new(PAY, 1, [18; 32]).unwrap();
        let bytes = key.keys.seal("fixture.wage", "amount", b"12345").unwrap();
        for (name, epoch) in [(PAY, 2), ("synthetic.sales", 1)] {
            let other = VaultKey::new(name, epoch, [18; 32]).unwrap();
            assert!(other.keys.open("fixture.wage", "amount", &bytes).is_err());
        }
        assert!(key.keys.open("fixture.wage", "rate", &bytes).is_err());
        let forged_file = format!(
            "{} {}",
            key.keys.sealing_id(),
            erp_fields::base64::encode(&[18; 32])
        );
        assert!(FieldKeys::parse(&forged_file).is_err());
        let uid = UserId::new(19).unwrap();
        let context = ticket_context(uid, PAY, 1, b"database/queue/item1/deadline");
        assert_ne!(
            context,
            ticket_context(uid, PAY, 1, b"database/queue/item2/deadline")
        );
        assert_ne!(
            context,
            ticket_context(
                UserId::new(20).unwrap(),
                PAY,
                1,
                b"database/queue/item1/deadline"
            )
        );
    }
}
