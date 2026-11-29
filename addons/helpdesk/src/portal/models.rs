// SPDX-License-Identifier: MIT OR Apache-2.0
//! Customer-visible documents are stored separately from staff chatter and its attachments.

use erp_sdk::prelude::*;

#[model(name = "helpdesk.portal.grant", description = "Customer Ticket Supervisor", rec_name = "contact_id",
    company_access = direct(field = "company_id", branch = "exact", empty = "deny"),
    constraints = [("_unique_contact", "unique(company_id, organization_id, contact_id)", "This customer contact already has a mandate.")])]
pub struct PortalGrant {
    #[field(
        many2one,
        comodel = "res.company",
        required,
        ondelete = "cascade",
        string = "ERP Company"
    )]
    pub company_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "res.partner",
        required,
        ondelete = "cascade",
        string = "Customer Organization"
    )]
    pub organization_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "res.partner",
        required,
        ondelete = "cascade",
        string = "Supervising Contact"
    )]
    pub contact_id: Option<RecId>,
}

#[methods(PortalGrant, addon = "helpdesk")]
impl PortalGrant {
    #[constrains("company_id", "contact_id", "organization_id")]
    async fn _check_customer(this: &RecordSet<PortalGrant>, tx: &mut Transaction) -> Result<()> {
        for grant in this.as_records().iter() {
            let contact = grant.related(tx, "contact_id").await?;
            let organization = grant.related(tx, "organization_id").await?;
            let company = grant.cell(tx, "company_id").await?;
            for partner in [&contact, &organization] {
                partner.check_access(tx, erp_sdk::Operation::Read).await?;
                let owner = partner.cell(tx, "company_id").await?;
                if owner != Cell::Null && owner != company {
                    return Err(Error::validation(
                        "Choose contacts available to the mandate's ERP company.",
                    ));
                }
            }
            if organization.cell(tx, "parent_id").await? != Cell::Null
                || contact.cell(tx, "commercial_partner_id").await? != Cell::Id(organization.int()?)
            {
                return Err(Error::validation(
                    "Choose a supervising contact belonging to this customer organization.",
                ));
            }
        }
        Ok(())
    }
}

#[model(name = "helpdesk.update", description = "Public Ticket Update", rec_name = "kind",
    company_access = parent(edge = "ticket_id"), order = "id desc")]
pub struct PublicUpdate {
    #[field(
        many2one,
        comodel = "helpdesk.ticket",
        required,
        ondelete = "cascade",
        index = true
    )]
    pub ticket_id: Option<RecId>,
    #[field(selection, required, selection = [
        ("customer", "Customer"), ("agent", "Support"), ("status", "Status"),
        ("promise", "Update commitment"), ("milestone", "After-sales progress")])]
    pub kind: Option<Arc<str>>,
    #[field(text, required)]
    pub body: Option<Arc<str>>,
    #[field(char)]
    pub reference: Option<Arc<str>>,
    #[field(datetime, required)]
    pub occurred_at: Option<DateTime>,
}

#[model(name = "helpdesk.public.file", description = "Public Reply Attachment", rec_name = "filename",
    company_access = parent(edge = "update_id"))]
pub struct PublicFile {
    #[field(many2one, comodel = "helpdesk.update", required, ondelete = "cascade")]
    pub update_id: Option<RecId>,
    #[field(char, required)]
    pub filename: Option<Arc<str>>,
    #[field(binary, required, groups = ".")]
    pub content: Option<Blob>,
}
