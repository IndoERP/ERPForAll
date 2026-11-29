// SPDX-License-Identifier: MIT OR Apache-2.0
//! Customer support tickets and their service commitments.
erp_sdk::addon!(name = "helpdesk", depends = ["base", "web", "mail"]);

mod bridge;
pub use bridge::BRIDGE_SQL;
mod calendar;
mod inbound;
mod models;
mod policy;
pub mod portal;
mod staffing;
mod workflow;

pub use models::Ticket;
erp_sdk::model_ref!(pub MailThread = "mail.thread");
erp_sdk::model_ref!(pub MailActivityMixin = "mail.activity.mixin");
