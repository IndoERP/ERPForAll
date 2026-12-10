// SPDX-License-Identifier: MIT OR Apache-2.0
//! Custody copies are bound to their database, vault, epoch, purpose and recipient.
//! The node wraps member, admission and recovery copies, so a dump cannot test a passphrase.
use super::{Error, Result};
use crate::auth::pool::PoolBinding;
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use erp_orm::field_encryption;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(super) type Key = Zeroizing<[u8; 32]>;

pub(super) fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
    let mut result = Zeroizing::new([0; N]);
    getrandom::fill(result.as_mut_slice())
        .map_err(|_| Error::internal("Vault random source unavailable."))?;
    Ok(result)
}

pub(super) fn new_code<const N: usize>() -> Result<Zeroizing<String>> {
    Ok(Zeroizing::new(
        URL_SAFE_NO_PAD.encode(random::<N>()?.as_slice()),
    ))
}

pub(super) fn derived(purpose: &str, secret: &[u8]) -> Key {
    let mut digest = Sha256::new();
    digest.update(b"ERPForAll vault wrapping v1\0");
    digest.update(purpose.as_bytes());
    digest.update([0]);
    digest.update(secret);
    Zeroizing::new(digest.finalize().into())
}

pub(super) async fn passphrase(pool: &PoolBinding, phrase: &str, salt: [u8; 16]) -> Result<Key> {
    let phrase = Zeroizing::new(phrase.to_owned());
    pool.run(19456, move || {
        let mut key = Zeroizing::new([0; 32]);
        let params = Params::new(19456, 2, 1, Some(32))
            .map_err(|_| Error::internal("Invalid vault derivation parameters."))?;
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(phrase.as_bytes(), &salt, key.as_mut_slice())
            .map_err(|_| Error::internal("Vault derivation failed."))?;
        Ok(key)
    })
    .await
    .map_err(|_| Error::internal("Vault hashing capacity unavailable."))?
}

fn cipher(key: &Key) -> Result<LessSafeKey> {
    UnboundKey::new(&CHACHA20_POLY1305, key.as_slice())
        .map(LessSafeKey::new)
        .map_err(|_| Error::internal("Invalid vault wrapping key."))
}

pub(super) fn seal(key: &Key, aad: &str, clear: &Key, node: bool) -> Result<Vec<u8>> {
    let nonce = random::<12>()?;
    let mut bytes = Zeroizing::new(clear.to_vec());
    cipher(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(aad),
            &mut *bytes,
        )
        .map_err(|_| Error::internal("Vault wrapping failed."))?;
    let mut out = Vec::with_capacity(60);
    out.extend_from_slice(nonce.as_slice());
    out.extend_from_slice(&bytes);
    if node {
        node_keys()?.seal("ir.vault", "custody", &out)
    } else {
        Ok(out)
    }
}

pub(super) fn open(key: &Key, aad: &str, wrapped: &[u8], node: bool) -> Result<Key> {
    let mut bytes = if node {
        node_keys()?.open("ir.vault", "custody", wrapped)?
    } else {
        Zeroizing::new(wrapped.to_vec())
    };
    if bytes.len() != 60 {
        return Err(super::denied());
    }
    let (nonce, encrypted) = bytes.split_at_mut(12);
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| super::denied())?;
    let clear = cipher(key)?
        .open_in_place(nonce, Aad::from(aad), encrypted)
        .map_err(|_| super::denied())?;
    Ok(Zeroizing::new(
        clear.try_into().map_err(|_| super::denied())?,
    ))
}

pub(super) fn node_keys() -> Result<&'static field_encryption::FieldKeys> {
    field_encryption::installed()
        .map(|keys| keys.as_ref())
        .ok_or_else(|| Error::validation("Vault custody requires the node field key file."))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_session_copy_opens_only_with_its_secret_and_identity() -> Result<()> {
        let source = random::<32>()?;
        let key = derived("session", b"synthetic cookie");
        let wrapped = seal(&key, "db/name/1/session/3", &source, false)?;
        assert_eq!(
            open(&key, "db/name/1/session/3", &wrapped, false)?.as_slice(),
            source.as_slice()
        );
        assert!(open(&key, "db/name/2/session/3", &wrapped, false).is_err());
        assert!(
            open(
                &derived("session", b"other"),
                "db/name/1/session/3",
                &wrapped,
                false
            )
            .is_err()
        );
        Ok(())
    }
}
