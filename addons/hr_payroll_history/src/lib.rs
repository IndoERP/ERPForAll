// SPDX-License-Identifier: MIT OR Apache-2.0
//! Imported payroll records retain source amounts, status and relationships independently of
//! subsequent live rule revisions. Importers use the normal ACL-checked bulk load API.
erp_sdk::addon!(
    name = "hr_payroll_history",
    depends = ["base", "web", "hr_payroll", "account"]
);

mod review;
use erp_sdk::prelude::*;
use review::Review;

#[model(name = "hr.payroll.history.reference", description = "Historical payroll reference",
    company_access = direct(field = "company_id", branch = "exact", empty = "deny"),
    check_company_auto = true, order = "kind,name,id",
    constraints = [("_source_identity", "UNIQUE(company_id,source_system,kind,source_key)", "This source payroll record has already been imported.")])]
pub struct Reference {
    #[field(char, required, string = "Name")]
    pub name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "res.company",
        index,
        ondelete = "restrict",
        required,
        string = "Company"
    )]
    pub company_id: Option<RecId>,
    #[field(char, required, string = "Source system")]
    pub source_system: Option<Arc<str>>,
    #[field(char, required, string = "Source record ID")]
    pub source_key: Option<Arc<str>>,
    #[field(text, required, string = "Source snapshot")]
    pub evidence: Option<Arc<str>>,
    #[field(selection, required, selection = [("employee", "Employee at source"), ("journal", "Journal entry"), ("contract", "Contract"), ("run", "Batch"), ("structure", "Structure"), ("rule", "Rule")])]
    pub kind: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "account.move",
        index,
        ondelete = "restrict",
        check_company,
        string = "Linked journal entry"
    )]
    pub move_id: Option<RecId>,
}

#[model(name = "hr.payroll.history.slip", description = "Historical payslip",
    company_access = direct(field = "company_id", branch = "exact", empty = "deny"),
    check_company_auto = true, order = "date_to desc,id desc",
    constraints = [("_source_identity", "UNIQUE(company_id,source_system,source_key)", "This source payroll record has already been imported."), ("_period", "CHECK(date_to >= date_from)", "The period end precedes its start.")])]
pub struct Slip {
    #[field(char, required, string = "Name")]
    pub name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "res.company",
        index,
        ondelete = "restrict",
        required,
        string = "Company"
    )]
    pub company_id: Option<RecId>,
    #[field(char, required, string = "Source system")]
    pub source_system: Option<Arc<str>>,
    #[field(char, required, string = "Source record ID")]
    pub source_key: Option<Arc<str>>,
    #[field(text, required, string = "Source snapshot")]
    pub evidence: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "hr.employee",
        index,
        ondelete = "restrict",
        check_company,
        string = "Employee"
    )]
    pub employee_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "hr.payroll.history.reference",
        check_company,
        required,
        index,
        ondelete = "restrict",
        string = "Employee at source"
    )]
    pub source_employee_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "hr.payroll.history.reference",
        index,
        ondelete = "restrict",
        check_company,
        string = "Source batch"
    )]
    pub run_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "hr.payroll.history.reference",
        index,
        ondelete = "restrict",
        check_company,
        string = "Source journal entry"
    )]
    pub journal_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "hr.payroll.history.reference",
        index,
        ondelete = "restrict",
        check_company,
        string = "Salary structure"
    )]
    pub structure_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "hr.payroll.history.reference",
        index,
        ondelete = "restrict",
        check_company,
        string = "Source contract"
    )]
    pub contract_id: Option<RecId>,
    #[field(char, required, string = "Source status")]
    pub state: Option<Arc<str>>,
    #[field(date, required, string = "Period start")]
    pub date_from: Option<Date>,
    #[field(date, required, index, string = "Period end")]
    pub date_to: Option<Date>,
    #[field(boolean, string = "Paid at source")]
    pub paid: bool,
    #[field(boolean, string = "Refund")]
    pub credit_note: bool,
    #[field(boolean, string = "Tax contributions classified")]
    pub tax_totals_verified: bool,
    #[field(
        float,
        digits = 0,
        string = "Source gross",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub gross_amount: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Source net",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub net_amount: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Source income tax",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub source_tax_amount: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Taxable gross for YTD",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub taxable_gross: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Tax withheld for YTD",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub tax_withheld: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Employee pension deduction",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub pension_deduction: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Employment expense deduction",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub job_expense: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Eligible religious contribution",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub religious_deduction: Decimal,
    #[field(
        one2many,
        comodel = "hr.payroll.history.detail",
        inverse_name = "slip_id",
        readonly,
        string = "Original slip details"
    )]
    pub detail_ids: Vec<RecId>,
    #[field(
        one2many,
        comodel = "hr.payroll.history.tax.review",
        inverse_name = "slip_id",
        readonly,
        string = "Tax basis reviews"
    )]
    pub tax_review_ids: Vec<RecId>,
}

#[model(name = "hr.payroll.history.detail", description = "Historical payslip detail",
    company_access = direct(field = "company_id", branch = "exact", empty = "deny"),
    check_company_auto = true, order = "sequence,id",
    constraints = [("_source_identity", "UNIQUE(company_id,source_system,kind,source_key)", "This source payroll record has already been imported.")])]
pub struct Detail {
    #[field(char, required, string = "Name")]
    pub name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "res.company",
        index,
        ondelete = "restrict",
        required,
        string = "Company"
    )]
    pub company_id: Option<RecId>,
    #[field(char, required, string = "Source system")]
    pub source_system: Option<Arc<str>>,
    #[field(char, required, string = "Source record ID")]
    pub source_key: Option<Arc<str>>,
    #[field(text, required, string = "Source snapshot")]
    pub evidence: Option<Arc<str>>,
    #[field(selection, required, selection = [("line", "Salary line"), ("work", "Worked days"), ("input", "Input")])]
    pub kind: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "hr.payroll.history.slip",
        index,
        ondelete = "restrict",
        required,
        check_company,
        string = "Payslip"
    )]
    pub slip_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "hr.payroll.history.reference",
        index,
        ondelete = "restrict",
        check_company,
        string = "Source salary rule"
    )]
    pub rule_id: Option<RecId>,
    #[field(char, string = "Source code")]
    pub code: Option<Arc<str>>,
    #[field(integer, string = "Source sequence")]
    pub sequence: i32,
    #[field(
        float,
        digits = 0,
        string = "Source total",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub amount: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Source unit amount",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub unit_amount: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Quantity",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub quantity: Decimal,
    #[field(
        float,
        digits = 0,
        string = "Rate",
        encrypted_if_keyed = true,
        vault = "hr_payroll.payroll"
    )]
    pub rate: Decimal,
    #[field(float, digits = 0, string = "Worked days")]
    pub days: Decimal,
    #[field(float, digits = 0, string = "Worked hours")]
    pub hours: Decimal,
}

erp_sdk::model_ref!(Employee = "hr.employee");

#[extend(Employee, addon = "hr_payroll_history")]
pub struct EmployeeHistory {
    #[field(
        one2many,
        comodel = "hr.payroll.history.slip",
        inverse_name = "employee_id",
        groups = "hr_payroll.group_payroll_user",
        readonly,
        copy = false,
        string = "Historical payslips"
    )]
    pub historical_payslip_ids: Vec<RecId>,
}

// The standard load API requires create and write permission. Allow the initial insertion
// but reject replacement of a verified source record even via a direct RPC call.
macro_rules! frozen {
    ($model:ident) => {
        #[methods($model, addon = "hr_payroll_history")]
        impl $model {
            #[method(override)]
            async fn write(
                this: &RecordSet<$model>,
                tx: &mut Transaction,
                vals: RawVals,
                sup: Super,
            ) -> Result<()> {
                let _ = (this, tx, vals, sup);
                Err(Error::validation("Imported payroll history is immutable."))
            }
            #[method(override)]
            async fn unlink(
                this: &RecordSet<$model>,
                tx: &mut Transaction,
                sup: Super,
            ) -> Result<()> {
                let _ = (this, tx, sup);
                Err(Error::validation("Imported payroll history is immutable."))
            }
        }
    };
}

frozen!(Reference);
frozen!(Slip);
frozen!(Detail);

frozen!(Review);

#[erp_sdk::__private::linkme::distributed_slice(erp_sdk::access::GOVERNANCE)]
#[linkme(crate = erp_sdk::__private::linkme)]
static ACCESS_PROTECTION: erp_sdk::access::GovernanceDecl = erp_sdk::access::GovernanceDecl {
    addon: "hr_payroll_history",
    groups: &[],
    models: true,
};
