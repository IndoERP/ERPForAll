// SPDX-License-Identifier: MIT OR Apache-2.0
//! Recruitment from an open job through selection, hire and onboarding.
erp_sdk::addon!(
    name = "hr_recruitment",
    depends = ["base", "hr", "mail", "utm", "web"]
);
mod applicant;
mod job;
mod onboarding;
mod resume;

use erp_sdk::{Operation, PrincipalKind, prelude::*};

const HR: &str = "hr.group_hr_user";
fn system(env: &Env) -> bool {
    env.principal().kind() == PrincipalKind::System && env.principal().actor().is_none()
}
async fn hr(tx: &mut Transaction, env: &Env) -> Result<bool> {
    Ok(system(env) || tx.has_group(env, HR).await?)
}
async fn require_hr(tx: &mut Transaction, env: &Env) -> Result<()> {
    if !hr(tx, env).await? {
        return Err(Error::access("Only HR staff can manage recruitment."));
    }
    Ok(())
}
async fn lock_for_write(tx: &mut Transaction, rows: &Records, fields: &[&str]) -> Result<()> {
    rows.check_access(tx, Operation::Write).await?;
    rows.lock_for_update(tx, true).await?;
    tx.invalidate_records(rows, Some(fields)).await
}
async fn state(tx: &mut Transaction, row: &Records) -> Result<Arc<str>> {
    if let Cell::Str(s) = row.cell(tx, "state").await? {
        Ok(s)
    } else {
        Err(Error::invariant("Missing recruitment state."))
    }
}

#[derive(Default)]
struct HireWrite(Option<i64>);

erp_sdk::model_ref!(pub UtmMixin = "utm.mixin");
erp_sdk::model_ref!(pub Job = "hr.job");
erp_sdk::model_ref!(pub MailThread = "mail.thread");
