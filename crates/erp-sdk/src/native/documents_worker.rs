// SPDX-License-Identifier: MIT OR Apache-2.0
//! Isolated document processing capability supplied by the serving node.
use crate::{BoxFuture, Result, Transaction};
use std::sync::Arc;

pub enum Operation {
    Extract {
        bytes: Vec<u8>,
        mimetype: String,
        structured: bool,
    },
    Merge {
        inputs: Vec<Vec<u8>>,
    },
    Split {
        bytes: Vec<u8>,
        groups: Vec<Vec<u32>>,
    },
    Rotate {
        bytes: Vec<u8>,
        pages: Vec<u32>,
        degrees: u16,
    },
}
pub enum Output {
    Text {
        text: String,
        pages: crate::serde_json::Value,
    },
    Files(Vec<Vec<u8>>),
}
pub trait Processor: Send + Sync {
    fn execute(&self, operation: Operation) -> BoxFuture<'_, Result<Output>>;
}
pub struct Service(pub Arc<dyn Processor>);

pub async fn execute(tx: &mut Transaction, operation: Operation) -> Result<Output> {
    let service = tx.env().generation_attachment::<Service>()?;
    service.0.execute(operation).await
}
