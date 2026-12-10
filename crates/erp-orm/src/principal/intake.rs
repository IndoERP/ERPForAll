//! Named, create-only RPC authority for a public form integration.
use super::PrincipalError;
use std::collections::BTreeMap;

/// Field allowlists and optional limits supplied by a connection owner.
#[derive(Clone, Debug, Hash, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct IntakeDefinition {
    /// Exact model names and their accepted scalar field names.
    pub fields: BTreeMap<String, Vec<String>>,
    /// Exact HTTP Origin header for this integration, when required.
    pub origin: Option<String>,
    /// Maximum number of new records committed per UTC minute, across workers.
    pub per_minute: Option<u32>,
}

/// Validated, canonical intake metadata carried by the authenticated principal.
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub struct IntakeAccess(IntakeDefinition);
impl IntakeAccess {
    /// Validate size, identifiers and an optional serialized web origin.
    pub fn new(mut def: IntakeDefinition) -> Result<Self, PrincipalError> {
        let invalid = || PrincipalError::InvalidScope {
            problem: "Invalid form intake model, field, origin or rate limit.".into(),
        };
        let ident = |s: &str| {
            s.len() <= 128
                && s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        if def.fields.is_empty()
            || def.fields.len() > 64
            || def.per_minute.is_some_and(|n| !(1..=100_000).contains(&n))
        {
            return Err(invalid());
        }
        for (model, fields) in &mut def.fields {
            if model.len() > 128
                || !model.split('.').all(ident)
                || fields.is_empty()
                || fields.len() > 64
                || fields.iter().any(|s| !ident(s))
            {
                return Err(invalid());
            }
            fields.sort_unstable();
            if fields.windows(2).any(|p| p[0] == p[1]) {
                return Err(invalid());
            }
        }
        if let Some(origin) = &def.origin {
            let u = url::Url::parse(origin).map_err(|_| invalid())?;
            if origin.len() > 512
                || !matches!(u.scheme(), "http" | "https")
                || u.origin().ascii_serialization() != *origin
            {
                return Err(invalid());
            }
        }
        let len: usize = def
            .fields
            .iter()
            .map(|(m, fs)| m.len() + 8 + fs.iter().map(|f| f.len() + 4).sum::<usize>())
            .sum();
        if len > 16_384 {
            return Err(invalid());
        }
        Ok(Self(def))
    }
    /// Active model fields accepted for this integration. Revalidate after registry upgrades.
    pub fn fields_for(&self, spec: &erp_registry::ModelSpec) -> Option<&[String]> {
        let fields = self.0.fields.get(spec.name)?;
        fields
            .iter()
            .all(|n| {
                spec.field(n).is_some_and(|f| {
                    !f.ty.is_x2many()
                        && !f.readonly
                        && f.related.is_none()
                        && f.compute.is_none()
                        && !matches!(
                            f.name,
                            "id" | "create_uid" | "write_uid" | "create_date" | "write_date"
                        )
                })
            })
            .then_some(fields)
    }
    /// Canonical metadata; contains no token or candidate values.
    pub fn definition(&self) -> &IntakeDefinition {
        &self.0
    }
}
