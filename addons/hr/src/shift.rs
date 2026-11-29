// SPDX-License-Identifier: MIT OR Apache-2.0
//! Planned employee shifts are independent of attendance punches and register sessions.
use erp_sdk::Operation;
use erp_sdk::client_actions::ClientActionDecl;
use erp_sdk::prelude::*;

/// One employee's planned work, stored as a half-open interval in UTC.
#[model(
    name = "hr.employee.shift",
    description = "Employee Shift",
    order = "start_at, employee_id, id",
    company_access = direct(field = "company_id", branch = "exact", empty = "deny", parent = "employee_id"),
    constraints = [(
        "_positive_duration",
        "CHECK (end_at > start_at)",
        "A shift must end after it starts."
    )],
    exclusions = [exclude(
        name = "_employee_overlap",
        equal = ["employee_id"],
        period = ("start_at", "end_at"),
        bounds = "[)",
        message = "This employee already has a shift during this period."
    )],
    indexes = [("_company_end_start", "(company_id, end_at, start_at)")]
)]
pub struct HrEmployeeShift {
    #[field(char, required, string = "Shift")]
    pub name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "hr.employee",
        required,
        ondelete = "restrict",
        index = true,
        string = "Employee"
    )]
    pub employee_id: Option<RecId>,
    // The employee owns the assignment. Both the relation and the company rule follow a transfer.
    #[field(
        many2one,
        comodel = "res.company",
        related = "employee_id.company_id",
        store = true,
        readonly = true,
        string = "Company"
    )]
    pub company_id: Option<RecId>,
    #[field(datetime, required, string = "Starts at")]
    pub start_at: Option<DateTime>,
    #[field(datetime, required, string = "Ends at")]
    pub end_at: Option<DateTime>,
}

fn actions() -> Result<Vec<ClientActionDecl>> {
    Ok(vec![ClientActionDecl::new(
        "hr.shift_roster",
        "Shift Schedule",
        |env, tx, params| {
            Box::pin(async move {
                if !params.is_empty() {
                    return Err(Error::validation(
                        "Shift Schedule takes no action parameters.",
                    ));
                }
                crate::overview::ensure_internal(env, tx).await?;
                let shifts = env.records("hr.employee.shift")?;
                shifts.check_access(tx, Operation::Read).await?;
                let can_manage = shifts.has_access(tx, Operation::Create).await?;
                Ok([("can_manage".into(), can_manage.into())]
                    .into_iter()
                    .collect())
            })
        },
    )?])
}
erp_sdk::client_action_declarations!(actions);
