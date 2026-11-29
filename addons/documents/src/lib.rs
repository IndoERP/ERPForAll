// SPDX-License-Identifier: MIT OR Apache-2.0
//! Company-scoped document folders, files, and immutable versions.
erp_sdk::addon!(name = "documents", depends = ["base", "web"]);

mod actions;
mod favorites;
mod models;
mod operations;
mod processing;
pub mod public;
mod requests;
mod rules;

pub use models::{Document, Folder, Tag, Version};
pub use operations::{VersionReceipt, append_file, create_file};
pub use processing::job_kinds;
pub use requests::FileRequest;
