// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bind the approval engine's release operation to one immutable document version.
use erp_sdk::prelude::*;
use erp_sdk::{Load, Operation};

erp_sdk::addon!(
    name = "documents_approvals",
    depends = ["base", "documents", "approvals"]
);
erp_sdk::model_ref!(Document = "documents.document");
erp_sdk::model_ref!(Version = "documents.version");

#[extend(Document)]
struct DocumentRelease {
    #[field(
        many2one,
        comodel = "documents.version",
        readonly,
        copy = false,
        ondelete = "restrict"
    )]
    released_version_id: Option<RecId>,
}

#[extend(Version)]
struct VersionRelease {}

#[derive(Default)]
struct ReleaseWrite(Option<i64>);

#[methods(Document, addon = "documents_approvals")]
impl Document {
    #[method(override)]
    async fn create(
        this: &RecordSet<Document>,
        tx: &mut Transaction,
        mut vals_list: Vec<RawVals>,
        sup: Super,
    ) -> Result<Records> {
        for vals in &mut vals_list {
            if vals.contains("released_version_id") {
                return Err(Error::access(
                    "Use the version release action to release a document.",
                ));
            }
            *vals = std::mem::take(vals).set_cell("released_version_id", Cell::Null);
        }
        sup.call(tx, this.as_records(), (vals_list,)).await
    }

    #[method(override)]
    async fn write(
        this: &RecordSet<Document>,
        tx: &mut Transaction,
        vals: RawVals,
        sup: Super,
    ) -> Result<()> {
        let records = this.as_records();
        if vals.contains("released_version_id")
            && tx.extension::<ReleaseWrite>().0 != Some(records.ensure_one()?.int()?)
        {
            return Err(Error::access(
                "Use the version release action to release a document.",
            ));
        }
        sup.call(tx, records, (vals,)).await
    }
}

#[methods(Version, addon = "documents_approvals")]
impl Version {
    #[method]
    #[rpc(effect = write)]
    async fn erp_release_document(this: &RecordSet<Version>, tx: &mut Transaction) -> Result<bool> {
        let version = this.as_records();
        let version_id = version.ensure_one()?.int()?;
        let row = version
            .read_with(tx, &["document_id", "sealed"], Load::Raw)
            .await?
            .pop();
        let data = row.ok_or_else(|| Error::access("This document version is unavailable."))?;
        let Some(Value::Int(document_id)) = data.get("document_id") else {
            return Err(Error::invariant("This document version has no document."));
        };
        if !matches!(data.get("sealed"), Some(Value::Bool(true))) {
            return Err(Error::validation("Only sealed versions can be released."));
        }
        let document = this
            .env()
            .records("documents.document")?
            .browse([*document_id])?;
        document.check_access(tx, Operation::Write).await?;
        tx.flush_model(document.model_id()).await?;
        tx.query(
            "SELECT id FROM documents_document WHERE id=$1 FOR UPDATE",
            &[document_id],
        )
        .await?;
        let row = document
            .read_with(tx, &["current_version_id", "active"], Load::Raw)
            .await?
            .pop();
        let row = row.ok_or_else(|| Error::access("This document is unavailable."))?;
        if !matches!(row.get("active"), Some(Value::Bool(true)))
            || row.get("current_version_id") != Some(&Value::Int(version_id))
        {
            return Err(Error::validation(
                "Release the active document's current version.",
            ));
        }
        tx.extension::<ReleaseWrite>().0 = Some(*document_id);
        let write = document
            .write(
                tx,
                RawVals::new().set_cell("released_version_id", Cell::Id(version_id)),
            )
            .await;
        tx.extension::<ReleaseWrite>().0 = None;
        write?;
        Ok(true)
    }
}
