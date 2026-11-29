// SPDX-License-Identifier: MIT OR Apache-2.0
erp_sdk::addon!(
    name = "documents_hr",
    depends = ["base", "documents_business", "hr"]
);

use erp_sdk::access::{AccessCtx, AccessSuper, Operation};
use erp_sdk::prelude::*;
erp_sdk::model_ref!(Document = "documents.document");

erp_sdk::model_ref!(Employee = "hr.employee");

#[extend(Document, addon = "documents_hr")]
pub struct EmployeeDocument {
    #[field(
        many2one,
        comodel = "hr.employee",
        ondelete = "restrict",
        check_company,
        copy = false,
        index,
        string = "Employee"
    )]
    pub source_employee_id: Option<RecId>,
}
#[extend(Employee, addon = "documents_hr")]
pub struct EmployeeDocuments {
    #[field(
        one2many,
        comodel = "documents.document",
        inverse_name = "source_employee_id",
        readonly,
        copy = false,
        groups = "hr.group_hr_user"
    )]
    pub managed_document_ids: Vec<RecId>,
}

struct EmployeeDocumentPolicy;
#[methods(Document, addon = "documents_hr")]
impl EmployeeDocumentPolicy {
    #[access_domain]
    fn _access_domain(ctx: &AccessCtx, operation: Operation, sup: AccessSuper) -> Result<Domain> {
        let base = sup.call(ctx, operation)?;
        if ctx.has_group("hr.group_hr_user")? {
            return Ok(base);
        }
        Ok(base & Domain::condition("source_employee_id", Operator::Eq, false)?)
    }

    #[constrains("source_employee_id", "folder_id")]
    async fn _check_employee_folder(
        this: &RecordSet<Document>,
        tx: &mut Transaction,
    ) -> Result<()> {
        for record in this.as_records().iter() {
            if !matches!(record.cell(tx, "source_employee_id").await?, Cell::Id(_)) {
                continue;
            }
            let Cell::Id(folder) = record.cell(tx, "folder_id").await? else {
                return Err(Error::validation(
                    "Employee files require a confidential folder.",
                ));
            };
            let folder = record.env().records("documents.folder")?.browse([folder])?;
            if folder.cell(tx, "confidential").await? != Cell::Bool(true) {
                return Err(Error::validation(
                    "Employee files require a confidential folder.",
                ));
            }
        }
        Ok(())
    }
}
