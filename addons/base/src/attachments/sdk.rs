// SPDX-License-Identifier: MIT OR Apache-2.0
use super::{AttachmentContent, NewAttachment, ParentRef, UploadId, Uploader};
use erp_sdk::attachments::{AttachmentService, StoredFile};
use erp_sdk::{BoxFuture, Error, Records, Result, Transaction};
use std::io::Cursor;

struct BaseFiles;

#[erp_sdk::__private::linkme::distributed_slice(erp_sdk::attachments::SERVICES)]
#[linkme(crate = erp_sdk::__private::linkme)]
static SERVICE: &'static dyn AttachmentService = &BaseFiles;

async fn descriptor(tx: &mut Transaction, id: i64, name: &str) -> Result<StoredFile> {
    let handle = super::open(tx, id).await?;
    Ok(StoredFile {
        id,
        name: name.to_owned(),
        size: i64::try_from(handle.size())
            .map_err(|_| Error::internal("Invalid stored file size."))?,
        mimetype: handle.mimetype().to_owned(),
        sha256: erp_sdk::blob::to_hex(handle.sha256()),
    })
}

impl AttachmentService for BaseFiles {
    fn copy<'a>(
        &self,
        tx: &'a mut Transaction,
        id: i64,
        parent_model: &'a str,
        parent_id: i64,
    ) -> BoxFuture<'a, Result<StoredFile>> {
        Box::pin(async move {
            let ids = super::copy(tx, &[id], Some(ParentRef::new(parent_model, parent_id))).await?;
            let [file] = ids.as_slice() else {
                return Err(Error::invariant("Expected one copied attachment."));
            };
            BaseFiles.describe(tx, file.get()).await
        })
    }
    fn describe<'a>(&self, tx: &'a mut Transaction, id: i64) -> BoxFuture<'a, Result<StoredFile>> {
        Box::pin(async move {
            let mut file = descriptor(tx, id, "").await?;
            let row = tx
                .query("SELECT name FROM ir_attachment WHERE id=$1", &[&id])
                .await?;
            file.name = row
                .first()
                .ok_or_else(|| Error::access("Attachment unavailable."))?
                .try_get(0)
                .map_err(|_| Error::internal("Invalid attachment name."))?;
            Ok(file)
        })
    }

    fn bind_upload<'a>(
        &self,
        tx: &'a mut Transaction,
        model: &'a str,
        id: i64,
        name: &'a str,
        upload: &'a str,
    ) -> BoxFuture<'a, Result<StoredFile>> {
        Box::pin(async move {
            let item =
                NewAttachment::new(name, AttachmentContent::Upload(UploadId::parse(upload)?))
                    .on(ParentRef::new(model, id));
            let ids = super::create(tx, vec![item]).await?;
            let [attachment] = ids.as_slice() else {
                return Err(Error::internal("Expected one stored attachment."));
            };
            descriptor(tx, attachment.get(), name).await
        })
    }

    fn store<'a>(
        &self,
        tx: &'a mut Transaction,
        model: &'a str,
        id: i64,
        name: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<StoredFile>> {
        Box::pin(async move {
            let uploader = tx.env().generation_attachment::<Uploader>()?;
            let item =
                NewAttachment::new(name, AttachmentContent::Empty).on(ParentRef::new(model, id));
            let length = bytes.len() as u64;
            let attachment = uploader
                .create(tx, item, &mut Cursor::new(bytes), Some(length))
                .await?;
            descriptor(tx, attachment.get(), name).await
        })
    }

    fn store_field<'a>(
        &self,
        tx: &'a mut Transaction,
        parent: &'a Records,
        field: &'a str,
        name: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<i64>> {
        Box::pin(async move {
            let parent_id = parent.ensure_one()?.int()?;
            let uploader = tx.env().generation_attachment::<Uploader>()?;
            let item = NewAttachment::new(name, AttachmentContent::Empty)
                .on(ParentRef::new(parent.model_name(), parent_id))
                .field(field);
            let length = bytes.len() as u64;
            Ok(uploader
                .create_as(
                    tx,
                    parent.env(),
                    item,
                    &mut Cursor::new(bytes),
                    Some(length),
                )
                .await?
                .get())
        })
    }

    fn read<'a>(
        &self,
        tx: &'a mut Transaction,
        id: i64,
        limit: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move { super::open(tx, id).await?.read_to_vec(limit).await })
    }
}
