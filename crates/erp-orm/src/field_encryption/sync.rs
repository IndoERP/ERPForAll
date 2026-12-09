// SPDX-License-Identifier: MIT OR Apache-2.0
//! Schema synchronization of encrypted fields: a field that becomes encrypted on a table that
//! already holds its clear values.
//!
//! Before the DDL, the catalog says which encrypted fields still have a clear column (text, a
//! number or a date). Schema sync changes such a column to `bytea` holding each value in a form
//! the ORM reads back (`erp_sql::ddl::alter_column_to_clear_bytea`), and
//! [`Transaction::seal_clear_columns`] then seals
//! those values in batches, in the same transaction: the commit holds either the clear column or
//! the sealed one, never a mix. On a large table this runs inside the module operation (it is not
//! a post-commit schema step yet); its duration grows with the row count.
//!
//! The reverse (an encrypted field declared plain again) is refused by schema sync before any DDL.
//!
//! An `encrypted_if_keyed` field follows the node: [`Transaction::check_keyed_columns`] compares
//! its column with what this node's registry expects when a database is loaded.

use erp_fields::{Error, ErrorKind, Result};
use erp_registry::ModelSpec;

use super::{HOW_TO_GIVE_KEYS, Sealed, keys_for};
use crate::Transaction;

/// Rows read and written per round trip while sealing a converted column.
const SEAL_BATCH: i64 = 1_000;

/// An encrypted field whose column still holds clear values.
pub(crate) struct ClearColumn {
    table: String,
    column: &'static str,
    sealed: Sealed,
}

impl ClearColumn {
    /// Whether this is the column `column` of `table`.
    pub(crate) fn is(&self, table: &str, column: &str) -> bool {
        self.table == table && self.column == column
    }
}

fn db_error(what: &'static str) -> impl Fn(tokio_postgres::Error) -> Error {
    move |error| Error::new(ErrorKind::Database, what).with_source(error)
}

impl Transaction {
    /// The encrypted fields of `specs` whose existing column still has a clear type (read from
    /// the catalog before schema sync converts them).
    ///
    /// # Errors
    ///
    /// A database error; a `Programming` error when such a column exists and this process has no
    /// field keys (nothing is converted then).
    pub(crate) async fn clear_encrypted_columns(
        &mut self,
        specs: &[&ModelSpec],
    ) -> Result<Vec<ClearColumn>> {
        let mut out = Vec::new();
        for spec in specs {
            let fields: Vec<(&'static str, Sealed)> = spec
                .fields
                .iter()
                .filter_map(|f| Sealed::of(spec, f).map(|sealed| (f.name, sealed)))
                .collect();
            if fields.is_empty() {
                continue;
            }
            let names: Vec<&str> = fields.iter().map(|(name, _)| *name).collect();
            let rows = self
                .query(
                    "SELECT a.attname::text FROM pg_attribute a \
                     JOIN pg_type t ON t.oid = a.atttypid \
                     WHERE a.attrelid = to_regclass($1) AND a.attname = ANY($2) \
                     AND a.attnum > 0 AND NOT a.attisdropped \
                     AND t.typname = ANY($3)",
                    &[
                        &erp_sql::quote(&spec.table),
                        &names,
                        &erp_sql::ddl::CLEAR_SEALABLE_TYPES.as_slice(),
                    ],
                )
                .await?;
            for row in rows {
                let name: String = row.try_get(0).map_err(db_error(
                    "could not read the catalog of an encrypted column",
                ))?;
                let Some((column, sealed)) = fields.iter().find(|(n, _)| *n == name) else {
                    continue;
                };
                // refuse before any DDL: converting without a key would strand clear bytes
                keys_for(spec.name, column)?;
                out.push(ClearColumn {
                    table: spec.table.clone(),
                    column,
                    sealed: *sealed,
                });
            }
        }
        Ok(out)
    }

    /// Compare the column of every stored `encrypted_if_keyed` field with this node: a sealed
    /// column needs a node with field keys, and (with `serving`) a node with field keys needs the
    /// column sealed, which the next upgrade of the declaring addon does. A column that does
    /// not exist yet is skipped.
    ///
    /// # Errors
    ///
    /// A database error; `Programming` naming the first field whose column and node disagree.
    pub async fn check_keyed_columns(&mut self, serving: bool) -> Result<()> {
        let registry = std::sync::Arc::clone(self.registry());
        let fields: Vec<_> = registry
            .models()
            .iter()
            .flat_map(|model| model.fields.iter().map(move |field| (model, field)))
            .filter(|(_, field)| field.encrypted_if_keyed && field.has_column())
            .collect();
        if fields.is_empty() {
            return Ok(());
        }
        let tables: Vec<String> = fields
            .iter()
            .map(|(model, _)| erp_sql::quote(&model.table))
            .collect();
        let columns: Vec<&str> = fields.iter().map(|(_, field)| field.name).collect();
        let rows = self
            .query(
                "SELECT w.ord - 1, t.typname = 'bytea' \
                 FROM unnest($1::text[], $2::text[]) WITH ORDINALITY AS w(tbl, col, ord) \
                 JOIN pg_attribute a ON a.attrelid = to_regclass(w.tbl) AND a.attname = w.col \
                 AND a.attnum > 0 AND NOT a.attisdropped \
                 JOIN pg_type t ON t.oid = a.atttypid ORDER BY w.ord",
                &[&tables, &columns],
            )
            .await?;
        let read = db_error("could not read the catalog of an encrypted column");
        for row in rows {
            let at: i64 = row.try_get(0).map_err(&read)?;
            let sealed: bool = row.try_get(1).map_err(&read)?;
            let Some(&(model, field)) = usize::try_from(at).ok().and_then(|at| fields.get(at))
            else {
                continue;
            };
            if sealed && !field.encrypted {
                return Err(Error::programming(format!(
                    "{}.{}: the column holds encrypted values, but this process has no field \
                     keys: {HOW_TO_GIVE_KEYS}",
                    model.name, field.name
                )));
            }
            if serving && field.encrypted && !sealed {
                return Err(Error::programming(format!(
                    "{}.{}: this process has field keys, but the column still holds clear \
                     values: upgrade the addon that declares the field (`erp module upgrade`) \
                     to seal it, or start without field_key_file",
                    model.name, field.name
                )));
            }
        }
        Ok(())
    }

    /// Seal the clear values schema sync left in each of `columns` (now `bytea`), in batches of
    /// [`SEAL_BATCH`] rows by ascending id.
    ///
    /// # Errors
    ///
    /// A database error; a `Database` error naming the field when a value is not one of the
    /// field's type.
    pub(crate) async fn seal_clear_columns(&mut self, columns: &[ClearColumn]) -> Result<()> {
        for clear in columns {
            let table = erp_sql::quote(&clear.table);
            let column = erp_sql::quote(clear.column);
            let select = format!(
                "SELECT id, {column} FROM {table} WHERE {column} IS NOT NULL AND id > $1 \
                 ORDER BY id LIMIT $2"
            );
            let update = format!(
                "UPDATE {table} SET {column} = u.v FROM unnest($1::int8[], $2::bytea[]) \
                 AS u(id, v) WHERE {table}.id = u.id"
            );
            let mut after: i64 = 0;
            loop {
                let rows = self.query(&select, &[&after, &SEAL_BATCH]).await?;
                let Some(last) = rows.last() else {
                    break;
                };
                after = last
                    .try_get(0)
                    .map_err(db_error("could not read the id of a converted row"))?;
                let mut ids = Vec::with_capacity(rows.len());
                let mut envelopes = Vec::with_capacity(rows.len());
                for row in &rows {
                    let id: i64 = row
                        .try_get(0)
                        .map_err(db_error("could not read the id of a converted row"))?;
                    let bytes: Vec<u8> = row
                        .try_get(1)
                        .map_err(db_error("could not read a converted encrypted value"))?;
                    let sealed = clear.sealed.seal(clear.sealed.converted(&bytes)?)?;
                    let erp_fields::Cell::Bytes(envelope) = sealed else {
                        return Err(Error::invariant("sealing a value did not produce bytes"));
                    };
                    ids.push(id);
                    envelopes.push(envelope.to_vec());
                }
                self.execute(&update, &[&ids, &envelopes]).await?;
            }
        }
        Ok(())
    }
}
