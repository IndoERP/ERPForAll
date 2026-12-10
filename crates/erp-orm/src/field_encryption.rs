// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encryption of field values at rest (`#[field(char, encrypted = true)]`).
//!
//! A stored `char`, `text`, `integer`, `float`, `monetary` or `date` field declared `encrypted`
//! keeps its value in a `bytea` column as an envelope sealed with XChaCha20-Poly1305 (RustCrypto
//! `chacha20poly1305`, no cryptography of our own). The cache, `read`, `write` and every surface
//! above them see the clear value; the database, its dumps, replicas and any role reading the
//! table see only the envelope.
//!
//! What is sealed: the UTF-8 bytes of a text, or one tag byte and the value in a fixed width for
//! a number or a date (4 bytes for an integer or a date, 8 for a float, 13 for a decimal). Every
//! envelope of such a field has the same length, so its size says nothing about the size of the
//! number it holds; the length of a text still shows.
//!
//! Envelope, in this order: the magic bytes `EF`, the format version (`1`), the length of the key
//! id, the key id, a random 24-byte nonce (one per sealed value: a new nonce on every write, so
//! two equal values never produce the same bytes), then the ciphertext and its 16-byte tag. The
//! associated data binds the envelope to its model and field and to its own header, so a value
//! copied into another column, or whose key id was edited, fails to open. Binding to the record
//! id is not done yet: a value moved to another row *of the same column* opens there (the
//! `INSERT` draws its ids in the statement, after the values are sealed).
//!
//! Keys come from the node configuration (`field_key_file` of `server.toml`), never from the
//! database, and are never logged ([`FieldKeys`] has no key bytes in its `Debug`). The first key
//! of the file seals; every key of the file opens. Rotation: put a new key first and keep the old
//! ones; values are sealed with the new key as they are written, and the old keys stay until no
//! envelope names them (a re-encryption job is a follow-up).
//!
//! The process installs its keys once ([`install`]) before it builds an ORM. Building an ORM
//! whose registry declares an encrypted field without installed keys is refused
//! ([`require_keys`]), as is sealing or opening a value.
//!
//! An envelope is opaque to SQL: conditions, ordering, grouping and aggregates on an encrypted
//! field are refused with an error naming the field, never answered with a result computed on
//! ciphertext. A field declared `blind_index = true` also keeps a keyed hash of its value in a
//! companion column, which equality conditions and typed keys use ([`blind`]).

use std::fmt;
use std::sync::{Arc, OnceLock};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use erp_fields::{Cell, Date, Decimal, Error, ErrorKind, Result, Storage};
use erp_registry::{FieldSpec, ModelSpec, Registry, TableObjectKind};
use sha2::{Digest as _, Sha256};
use zeroize::{Zeroize as _, Zeroizing};

mod blind;
mod sync;
mod vault;
pub use vault::VaultKey;
pub(crate) use vault::VaultRing;

pub use blind::BLIND_INDEX_LABEL;
pub(crate) use blind::{Blind, key_columns};
pub(crate) use sync::ClearColumn;

/// The first two bytes of every envelope.
const MAGIC: &[u8; 2] = b"EF";
/// The envelope format this build writes and reads.
const VERSION: u8 = 1;
/// Length of a key in bytes (256-bit keys).
const KEY_LEN: usize = 32;
/// Length of the XChaCha20 nonce.
const NONCE_LEN: usize = 24;
/// Length of the Poly1305 tag.
const TAG_LEN: usize = 16;
/// Longest key id.
const MAX_KEY_ID_LEN: usize = 32;
/// Most keys one key file may hold (one sealing key and the older ones still opening values).
const MAX_KEYS: usize = 16;
/// Domain separation of the associated data.
const AAD_LABEL: &[u8] = b"erpforall.field.v1";
/// Tags of the fixed-width clear forms (a text is its UTF-8 bytes, without a tag).
const TAG_INT: u8 = b'i';
const TAG_FLOAT: u8 = b'f';
const TAG_DECIMAL: u8 = b'n';
const TAG_DATE: u8 = b'd';
/// The longest fixed-width clear form: the tag and the 13 bytes of a decimal.
const FIXED_MAX: usize = 14;
/// The sign of a decimal, in the byte that also holds its scale (at most 28).
const DECIMAL_NEGATIVE: u8 = 0x80;

/// The fixed-width clear form of a number or a date of `storage` and its length; `None` when
/// `cell` is not a value of `storage`, or `storage` has no such form.
fn fixed_form(storage: Storage, cell: &Cell) -> Option<([u8; FIXED_MAX], usize)> {
    let mut out = [0u8; FIXED_MAX];
    let (tag, len) = match (storage, cell) {
        (Storage::Int, Cell::Int(value)) => {
            out[1..5].copy_from_slice(&value.to_be_bytes());
            (TAG_INT, 5)
        }
        (Storage::Date, Cell::Date(value)) => {
            out[1..5].copy_from_slice(&value.days().to_be_bytes());
            (TAG_DATE, 5)
        }
        (Storage::Float, Cell::Float(value)) => {
            out[1..9].copy_from_slice(&value.to_bits().to_be_bytes());
            (TAG_FLOAT, 9)
        }
        (Storage::Decimal, Cell::Decimal(value)) => {
            // the sign and the scale, then the 96-bit magnitude: 5.10 stays 5.10
            let sign = if value.is_sign_negative() {
                DECIMAL_NEGATIVE
            } else {
                0
            };
            out[1] = sign | u8::try_from(value.scale()).ok()?;
            out[2..14].copy_from_slice(&value.mantissa().unsigned_abs().to_be_bytes()[4..]);
            (TAG_DECIMAL, 14)
        }
        _ => return None,
    };
    out[0] = tag;
    Some((out, len))
}

/// The cache cell of `storage` that opened bytes hold; `None` when they are not its clear form
/// (the value was sealed while the field had another type).
fn clear_cell(storage: Storage, clear: &[u8]) -> Option<Cell> {
    let fixed = |tag: u8| clear.strip_prefix(&[tag]);
    Some(match storage {
        Storage::Str => Cell::Str(std::str::from_utf8(clear).ok()?.into()),
        Storage::Int => Cell::Int(i32::from_be_bytes(fixed(TAG_INT)?.try_into().ok()?)),
        Storage::Date => Cell::Date(Date::from_days(i32::from_be_bytes(
            fixed(TAG_DATE)?.try_into().ok()?,
        ))),
        Storage::Float => Cell::Float(f64::from_bits(u64::from_be_bytes(
            fixed(TAG_FLOAT)?.try_into().ok()?,
        ))),
        Storage::Decimal => {
            let (head, digits) = fixed(TAG_DECIMAL)?.split_first()?;
            let mut magnitude = [0u8; 16];
            magnitude
                .get_mut(4..)?
                .copy_from_slice(<&[u8; 12]>::try_from(digits).ok()?);
            let mut value = Decimal::try_from_i128_with_scale(
                i128::from_be_bytes(magnitude),
                u32::from(head & !DECIMAL_NEGATIVE),
            )
            .ok()?;
            value.set_sign_negative(head & DECIMAL_NEGATIVE != 0);
            Cell::Decimal(value)
        }
        _ => return None,
    })
}

/// One key of the key file.
#[derive(Clone)]
struct FieldKey {
    id: String,
    cipher: XChaCha20Poly1305,
    /// The key bytes, kept (wiped on drop) to derive the blind index keys.
    bytes: Zeroizing<[u8; KEY_LEN]>,
}

/// The field keys of this node: the first one seals, all of them open.
#[derive(Clone)]
pub struct FieldKeys {
    keys: Vec<FieldKey>,
    /// SHA-256 over the key ids and key bytes, to tell two key sets apart without keeping the
    /// bytes ([`install`] accepts the same set twice and refuses another one).
    fingerprint: [u8; 32],
}

impl fmt::Debug for FieldKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldKeys")
            .field("ids", &self.ids().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

fn key_file_error(message: impl fmt::Display) -> Error {
    Error::programming(format!("field_key_file: {message}"))
}

fn valid_key_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_KEY_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl FieldKeys {
    /// Parse the text of a key file: one key per line, `<id> <base64 of 32 bytes>`, the
    /// sealing key first. Blank lines and lines starting with `#` are skipped. A key id is 1 to
    /// 32 letters, digits, `.`, `_` or `-`; ids are unique; at most 16 keys.
    ///
    /// A key is generated with `openssl rand -base64 32`.
    ///
    /// # Errors
    ///
    /// A `Programming` error naming the line (never its content) when the text is not such a
    /// file or holds no key.
    pub fn parse(text: &str) -> Result<Self> {
        let mut keys: Vec<FieldKey> = Vec::new();
        let mut digest = Sha256::new();
        for (number, line) in text.lines().enumerate().map(|(i, l)| (i + 1, l.trim())) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (Some(id), Some(encoded), None) = (parts.next(), parts.next(), parts.next()) else {
                return Err(key_file_error(format!(
                    "line {number} is not `<key id> <base64 key>`"
                )));
            };
            if !valid_key_id(id) {
                return Err(key_file_error(format!(
                    "line {number}: a key id is 1 to {MAX_KEY_ID_LEN} letters, digits, '.', '_' \
                     or '-'"
                )));
            }
            if keys.iter().any(|k| k.id == id) {
                return Err(key_file_error(format!(
                    "line {number}: key id '{id}' is listed twice"
                )));
            }
            let bytes =
                Zeroizing::new(erp_fields::base64::decode_strict(encoded).map_err(|_| {
                    key_file_error(format!("line {number}: the key is not valid base64"))
                })?);
            if bytes.len() != KEY_LEN {
                return Err(key_file_error(format!(
                    "line {number}: a key is {KEY_LEN} bytes (base64 of 32 random bytes, e.g. \
                     `openssl rand -base64 32`)"
                )));
            }
            if keys.len() == MAX_KEYS {
                return Err(key_file_error(format!("more than {MAX_KEYS} keys")));
            }
            let cipher = XChaCha20Poly1305::new_from_slice(&bytes)
                .map_err(|_| key_file_error(format!("line {number}: unusable key")))?;
            let mut kept = Zeroizing::new([0u8; KEY_LEN]);
            kept.copy_from_slice(&bytes);
            digest.update((id.len() as u64).to_le_bytes());
            digest.update(id.as_bytes());
            digest.update(&bytes[..]);
            keys.push(FieldKey {
                id: id.to_owned(),
                cipher,
                bytes: kept,
            });
        }
        if keys.is_empty() {
            return Err(key_file_error("the file holds no key"));
        }
        Ok(Self {
            keys,
            fingerprint: digest.finalize().into(),
        })
    }

    /// SHA-256 over the key ids and key bytes: equal for the same key file content, whatever its
    /// comments and blank lines. It reveals nothing usable about the keys; node settings compare
    /// it (keyed) so every node of a database runs with the same key set.
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    /// The key ids, the sealing key first.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.keys.iter().map(|k| k.id.as_str())
    }

    /// The id of the key new values are sealed with.
    pub fn sealing_id(&self) -> &str {
        &self.keys[0].id
    }

    /// The id of the key blind indexes are derived from: the last key of the file (the oldest
    /// one). Putting a new sealing key first leaves it in place, so a rotation does not change
    /// the blind indexes; removing the last line does, and the next module upgrade recomputes
    /// them.
    pub fn index_id(&self) -> &str {
        &self.index_key().id
    }

    fn index_key(&self) -> &FieldKey {
        // `parse` refuses a file without keys
        &self.keys[self.keys.len() - 1]
    }

    /// Seal `clear` for `model.field` with the sealing key and a fresh random nonce.
    ///
    /// # Errors
    ///
    /// `Internal` when the operating system's random source fails or the cipher refuses the
    /// input (a value longer than the cipher's limit of 256 GiB).
    pub fn seal(&self, model: &str, field: &str, clear: &[u8]) -> Result<Vec<u8>> {
        let key = &self.keys[0];
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| {
            Error::internal("the operating system's random source failed while sealing a value")
        })?;
        let header = header(&key.id);
        let aad = associated_data(model, field, &header);
        let sealed = key
            .cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: clear,
                    aad: &aad,
                },
            )
            .map_err(|_| Error::internal(format!("could not seal a value of {model}.{field}")))?;
        let mut out = Vec::with_capacity(header.len() + NONCE_LEN + sealed.len());
        out.extend_from_slice(&header);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    /// Open an envelope of `model.field`.
    ///
    /// # Errors
    ///
    /// A `Database` error naming the field (never the value) when the bytes are not an envelope
    /// of this format, name a key this node does not have, or fail authentication (a wrong key,
    /// a value of another field, or tampered bytes).
    pub fn open(&self, model: &str, field: &str, envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let fail = |why: &str| {
            Error::new(
                ErrorKind::Database,
                format!("the stored value of the encrypted field {model}.{field} {why}"),
            )
        };
        let (key_id, rest) = parse_header(envelope).ok_or_else(|| {
            fail(
                "is not an encrypted value (it was written without the ORM, or before the \
                 field was encrypted and not converted)",
            )
        })?;
        let header_len = envelope.len() - rest.len();
        let key = self.keys.iter().find(|k| k.id == key_id).ok_or_else(|| {
            fail(&format!(
                "is sealed with the key '{key_id}', which is not in this node's field_key_file"
            ))
        })?;
        if rest.len() < NONCE_LEN + TAG_LEN {
            return Err(fail("is truncated"));
        }
        let (nonce, sealed) = rest.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce
            .try_into()
            .map_err(|_| fail("has a malformed nonce"))?;
        let aad = associated_data(model, field, &envelope[..header_len]);
        key.cipher
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: &aad,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| {
                fail(&format!(
                    "does not open with the key '{key_id}' (another key with the same id, a \
                     value of another field, or altered bytes)"
                ))
            })
    }

    /// Seal a cache cell of `model.field`, a field of `storage`: the value becomes its envelope,
    /// NULL stays NULL.
    pub(crate) fn seal_cell(
        &self,
        model: &str,
        field: &str,
        storage: Storage,
        cell: Cell,
    ) -> Result<Cell> {
        let sealed = match (storage, &cell) {
            (_, Cell::Null) => return Ok(Cell::Null),
            (Storage::Str, Cell::Str(text)) => self.seal(model, field, text.as_bytes()),
            _ => {
                let (mut clear, len) = fixed_form(storage, &cell).ok_or_else(|| {
                    Error::invariant(format!(
                        "the cache value of the encrypted field {model}.{field} is not a value \
                         of its type"
                    ))
                })?;
                let sealed = self.seal(model, field, &clear[..len]);
                clear.zeroize();
                sealed
            }
        }?;
        Ok(Cell::Bytes(sealed.into()))
    }

    /// Open a fetched cell of `model.field`, a field of `storage`: an envelope becomes its
    /// value, NULL stays NULL.
    pub(crate) fn open_cell(
        &self,
        model: &str,
        field: &str,
        storage: Storage,
        cell: Cell,
    ) -> Result<Cell> {
        match cell {
            Cell::Null => Ok(Cell::Null),
            Cell::Bytes(bytes) => {
                let clear = self.open(model, field, &bytes)?;
                clear_cell(storage, &clear).ok_or_else(|| {
                    let what = if storage == Storage::Str {
                        "UTF-8 text"
                    } else {
                        "a value of the field's type (it was sealed while the field had \
                         another type)"
                    };
                    Error::new(
                        ErrorKind::Database,
                        format!(
                            "the stored value of the encrypted field {model}.{field} is not \
                             {what} once opened"
                        ),
                    )
                })
            }
            _ => Err(Error::invariant(format!(
                "the column of the encrypted field {model}.{field} did not decode as bytes"
            ))),
        }
    }
}

/// `EF`, the version, the key id length and the key id.
fn header(key_id: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(MAGIC.len() + 2 + key_id.len());
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    // valid_key_id bounds the length to 32
    out.push(u8::try_from(key_id.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(key_id.as_bytes());
    out
}

/// The key id of an envelope and what follows its header; `None` when the bytes do not start
/// with a header of this version.
fn parse_header(envelope: &[u8]) -> Option<(&str, &[u8])> {
    let rest = envelope.strip_prefix(MAGIC.as_slice())?;
    let (&version, rest) = rest.split_first()?;
    if version != VERSION {
        return None;
    }
    let (&len, rest) = rest.split_first()?;
    let len = usize::from(len);
    if len == 0 || len > MAX_KEY_ID_LEN || rest.len() < len {
        return None;
    }
    let (id, rest) = rest.split_at(len);
    let id = std::str::from_utf8(id)
        .ok()
        .filter(|id| valid_key_id(id) || id.strip_prefix('!').is_some_and(valid_key_id))?;
    Some((id, rest))
}

/// The associated data: the label, the model, the field and the envelope header, each
/// length-prefixed so no two different triples produce the same bytes.
fn associated_data(model: &str, field: &str, header: &[u8]) -> Vec<u8> {
    let mut out =
        Vec::with_capacity(AAD_LABEL.len() + model.len() + field.len() + header.len() + 24);
    for part in [AAD_LABEL, model.as_bytes(), field.as_bytes(), header] {
        out.extend_from_slice(&(part.len() as u64).to_le_bytes());
        out.extend_from_slice(part);
    }
    out
}

/// The model and field a stored encrypted value belongs to: what its associated data names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sealed {
    vault: Option<&'static str>,
    model: &'static str,
    field: &'static str,
    /// How the cache holds the clear value.
    storage: Storage,
}

impl Sealed {
    /// `Some` for a field whose column holds envelopes (stored and encrypted).
    pub(crate) fn of(spec: &ModelSpec, field: &FieldSpec) -> Option<Self> {
        (field.encrypted && field.has_column()).then_some(Self {
            vault: field.vault,
            model: spec.name,
            field: field.name,
            storage: field.storage(),
        })
    }

    fn keys(self, ring: &VaultRing) -> Result<&FieldKeys> {
        match ring.keys(self.vault)? {
            Some(keys) => Ok(keys),
            None => keys_for(self.model, self.field),
        }
    }

    /// Seal one cache cell for the column.
    pub(crate) fn seal(self, ring: &VaultRing, cell: Cell) -> Result<Cell> {
        self.keys(ring)?
            .seal_cell(self.model, self.field, self.storage, cell)
    }

    /// Seal the cells of one column parameter.
    pub(crate) fn seal_all(self, ring: &VaultRing, cells: Vec<Cell>) -> Result<Vec<Cell>> {
        let keys = self.keys(ring)?;
        cells
            .into_iter()
            .map(|cell| keys.seal_cell(self.model, self.field, self.storage, cell))
            .collect()
    }

    /// Open one fetched cell into its cache value.
    pub(crate) fn open_stored_cell(self, ring: &VaultRing, cell: Cell) -> Result<Cell> {
        self.keys(ring)?
            .open_cell(self.model, self.field, self.storage, cell)
    }

    /// The cache cell of the bytes schema sync left in a column that became encrypted
    /// (`erp_sql::ddl::alter_column_to_clear_bytea`): the 8 bytes of a `float8`, the UTF-8 text
    /// of any other value (for a date, of its number of days since 1970-01-01).
    ///
    /// # Errors
    ///
    /// A `Database` error naming the field (never the value) when the bytes are not such a
    /// value: a `numeric` that is not a number (`NaN`, an infinity) or that a decimal cannot
    /// hold exactly.
    pub(crate) fn converted(self, bytes: &[u8]) -> Result<Cell> {
        let text = || std::str::from_utf8(bytes).ok();
        let cell = match self.storage {
            Storage::Str => text().map(|text| Cell::Str(text.into())),
            Storage::Int => text().and_then(|text| text.parse().ok()).map(Cell::Int),
            // never rounded: a value a decimal cannot hold exactly stops the conversion
            Storage::Decimal => text()
                .and_then(|text| Decimal::from_str_exact(text).ok())
                .map(Cell::Decimal),
            Storage::Date => text()
                .and_then(|text| text.parse().ok())
                .map(|days| Cell::Date(Date::from_days(days))),
            Storage::Float => bytes
                .try_into()
                .ok()
                .map(|bits| Cell::Float(f64::from_bits(u64::from_be_bytes(bits)))),
            _ => None,
        };
        cell.ok_or_else(|| {
            Error::new(
                ErrorKind::Database,
                format!(
                    "{}.{}: a value converted for encryption is not a value of the field's type",
                    self.model, self.field
                ),
            )
        })
    }
}

static INSTALLED: OnceLock<Arc<FieldKeys>> = OnceLock::new();

/// Install the field keys of this process (from `field_key_file`), before any ORM is built.
/// Installing the same key set again is a no-op.
///
/// # Errors
///
/// `Programming` when another key set is already installed: a process has one key set.
pub fn install(keys: FieldKeys) -> Result<()> {
    let fingerprint = keys.fingerprint;
    let installed = INSTALLED.get_or_init(|| Arc::new(keys));
    let diff = installed
        .fingerprint
        .iter()
        .zip(&fingerprint)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    if diff != 0 {
        return Err(Error::programming(
            "another set of field keys is already installed in this process",
        ));
    }
    // conditions on blind-indexed fields hash their values with these keys
    erp_sql::blind::install(blind::hash_installed);
    Ok(())
}

/// The installed field keys, if any.
pub fn installed() -> Option<&'static Arc<FieldKeys>> {
    INSTALLED.get()
}

/// How a process gets its field keys, for the errors that ask for them.
pub(crate) const HOW_TO_GIVE_KEYS: &str = "set field_key_file in server.toml, or pass \
    --field-key-file to an erp command without --config (see the deployment guide, \"Encrypted \
    fields\")";

fn no_keys(model: &str, field: &str) -> Error {
    Error::programming(format!(
        "the field {model}.{field} is encrypted, but this process has no field keys: \
         {HOW_TO_GIVE_KEYS}"
    ))
}

/// The installed keys, or the error naming `model.field` when there are none.
pub(crate) fn keys_for(model: &str, field: &str) -> Result<&'static FieldKeys> {
    installed()
        .map(AsRef::as_ref)
        .ok_or_else(|| no_keys(model, field))
}

/// Refuse a registry that declares an encrypted field when `keys` is `None`: a node that cannot
/// open the values must not start.
///
/// # Errors
///
/// `Programming`, naming the first encrypted field.
pub fn require_keys(registry: &Registry, keys: Option<&FieldKeys>) -> Result<()> {
    if keys.is_some() {
        return Ok(());
    }
    match encrypted_fields(registry).next() {
        Some((model, field)) => Err(no_keys(model.name, field.name)),
        None => Ok(()),
    }
}

/// The ORM's checks of a registry with encrypted fields: the keys are installed
/// ([`require_keys`]), and no typed key, index or exclusion constraint names an encrypted field
/// (its column holds envelopes with random nonces: equal values never compare equal, so a unique
/// key would accept duplicates and an index would serve nothing). A typed key may name a
/// blind-indexed field: it is built on the field's companion column, which holds equal hashes for
/// equal values. Keys and indexes written as SQL text are not parsed: an addon must not name an
/// encrypted column (or a companion column) in them. No field may be named like the companion
/// column of a blind-indexed field.
///
/// # Errors
///
/// `Programming`, naming the field and the table object.
pub fn validate(registry: &Registry) -> Result<()> {
    require_keys(registry, installed().map(AsRef::as_ref))?;
    for model in registry.models() {
        for object in &model.table_objects {
            let (named, blind_allowed): (Vec<&str>, bool) = match &object.kind {
                TableObjectKind::Key(key) => (key.fields.to_vec(), true),
                TableObjectKind::TypedIndex(index) => (
                    index.fields.iter().chain(index.include).copied().collect(),
                    false,
                ),
                TableObjectKind::Exclusion(exclusion) => (exclusion.equal.to_vec(), false),
                TableObjectKind::TemporalKey(key) => (key.fields.to_vec(), false),
                _ => continue,
            };
            let refused = named
                .iter()
                .filter_map(|name| model.field(name))
                .find(|field| {
                    // refused on a node without keys too: the declaration is the same everywhere
                    (field.encrypted || field.encrypted_if_keyed)
                        && !(blind_allowed && field.blind_index_column().is_some())
                });
            if let Some(field) = refused {
                let hint = if field.blind_index_column().is_some() {
                    " (the companion column of a blind-indexed field is indexed by the ORM, and a \
                     typed key may name the field)"
                } else {
                    " (declare `blind_index = true` for a typed key on it)"
                };
                return Err(Error::programming(format!(
                    "{}.{}: the table object '{}' names the encrypted field '{}'; a key, index or \
                     exclusion constraint cannot use an encrypted field{hint}",
                    model.name, field.name, object.name, field.name
                )));
            }
        }
        for field in &model.fields {
            if let Some(column) = field.blind_index_column() {
                if column.len() > 63 {
                    return Err(Error::programming(format!(
                        "{}.{}: blind index companion column '{column}' exceeds PostgreSQL's \
                         63-byte identifier limit",
                        model.name, field.name
                    )));
                }
                if model.field(&column).is_some() {
                    return Err(Error::programming(format!(
                        "{}.{column}: this field has the name of the blind index column of the \
                         encrypted field '{}'",
                        model.name, field.name
                    )));
                }
            }
        }
    }
    Ok(())
}

/// The stored encrypted fields of `registry` (those with a column of their own).
pub fn encrypted_fields(registry: &Registry) -> impl Iterator<Item = (&ModelSpec, &FieldSpec)> {
    registry.models().iter().flat_map(|model| {
        model
            .fields
            .iter()
            .filter(|f| f.encrypted && f.has_column())
            .map(move |f| (model, f))
    })
}

#[cfg(test)]
mod tests;
