// SPDX-License-Identifier: MIT OR Apache-2.0
//! Campaigns freeze recipients into the existing mail queue. Consent is checked again before relay submission.
use erp_sdk::Operation;
use erp_sdk::prelude::*;

erp_sdk::addon!(
    name = "mass_mailing",
    depends = ["base", "mail", "link_tracker", "sales_team", "utm"]
);
erp_sdk::model_ref!(Attribution = "utm.mixin");
erp_sdk::model_ref!(Thread = "mail.thread");

mod audience;
mod campaign;
mod performance;
pub mod tracking;
pub use campaign::job_kinds;

fn company(env: &Env) -> Result<i64> {
    env.company_id()?
        .ok_or_else(|| Error::validation("Select the company that owns the mailing."))
}
fn company_default(env: &Env, vals: &mut RawVals) -> Result<()> {
    if !vals.contains("company_id") {
        vals.insert("company_id".into(), Cell::Id(company(env)?));
    }
    Ok(())
}
fn email(address: &str) -> Result<String> {
    erp_addon_mail::outgoing::single_address(address.trim()).map(|a| a.to_ascii_lowercase())
}
fn normalize(vals: &mut RawVals) -> Result<()> {
    if let Some(raw) = vals.get("email") {
        let Cell::Str(raw) = raw else {
            return Err(Error::validation("Enter an email address."));
        };
        vals.insert("email".into(), Cell::Str(email(raw)?.into()));
    }
    Ok(())
}
fn invalid() -> Error {
    Error::invariant("Invalid mailing record.")
}
async fn text(tx: &mut Transaction, r: &Records, field: &str) -> Result<String> {
    match r.cell(tx, field).await? {
        Cell::Str(s) => Ok(s.to_string()),
        _ => Err(Error::validation(format!("Enter a value for {field}."))),
    }
}
