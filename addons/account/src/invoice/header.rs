// SPDX-License-Identifier: MIT OR Apache-2.0
//! The salesperson of a customer invoice or credit note (`invoice_user_id`): the partner's
//! salesperson, else that of its commercial partner, else the internal user who creates the
//! document. Vendor bills and journal entries have none. The source document (`invoice_origin`)
//! is written by the flows that create invoices and bills from orders.
//!
//! The salesperson is not recomputed: a bill retyped to a customer invoice gets none by itself,
//! only the partner onchange proposes one.

use erp_sdk::prelude::*;

use super::onchange::id_of;
use super::{is_sale, text_of};
use crate::moves::{AccountMove, id_cell};

/// The refusal of a salesperson on a document that is not a customer invoice or credit note.
const NOT_CUSTOMER: &str = "Only customer invoices and credit notes have a salesperson; remove it \
     from this vendor bill or journal entry.";

/// The salesperson a customer document of `partner` gets: the partner's salesperson, else that of
/// its commercial partner, else the current user when they are an internal user. The system
/// principal is nobody's salesperson; superuser mode keeps the user, so it is not the test.
async fn salesperson_for(
    tx: &mut Transaction,
    env: &Env,
    partner: Option<i64>,
) -> Result<Option<i64>> {
    if let Some(partner) = partner {
        let partners = env.records("res.partner")?;
        let record = partners.browse([partner])?;
        if let Some(user) = id_cell(Some(&record.cell(tx, "user_id").await?), "user_id")? {
            return Ok(Some(user));
        }
        let commercial = record.cell(tx, "commercial_partner_id").await?;
        if let Some(commercial) = id_cell(Some(&commercial), "commercial_partner_id")?
            && commercial != partner
        {
            let cell = partners.browse([commercial])?.cell(tx, "user_id").await?;
            if let Some(user) = id_cell(Some(&cell), "user_id")? {
                return Ok(Some(user));
            }
        }
    }
    if env.uid() != erp_sdk::SUPERUSER_ID.get() && tx.has_group(env, "base.group_user").await? {
        return Ok(Some(env.uid()));
    }
    Ok(None)
}

/// Gives a new customer document its salesperson when the caller names none (neither in the
/// values nor as a context default). An explicit empty salesperson stays empty.
pub(crate) async fn fill_create_salesperson(
    tx: &mut Transaction,
    env: &Env,
    vals: &mut RawVals,
) -> Result<()> {
    if vals.contains("invoice_user_id") || env.context().contains("default_invoice_user_id") {
        return Ok(());
    }
    if !text_of(vals.get("move_type")).is_some_and(|kind| is_sale(&kind)) {
        return Ok(());
    }
    let partner = if vals.contains("partner_id") {
        id_cell(vals.get("partner_id"), "partner_id")?
    } else {
        let defaults = env
            .records("account.move")?
            .default_get(tx, &["partner_id"])
            .await?;
        match defaults.get("partner_id") {
            Some(Value::Int(id)) => Some(*id),
            Some(Value::False | Value::Bool(false)) | None => None,
            _ => {
                return Err(Error::validation(
                    "Invalid default partner for the invoice.",
                ));
            }
        }
    };
    if let Some(user) = salesperson_for(tx, env, partner).await? {
        vals.insert("invoice_user_id".into(), Cell::Id(user));
    }
    Ok(())
}

/// A draft turned into a vendor bill or a journal entry loses its salesperson, unless the write
/// names one (then the constraint refuses it).
pub(crate) fn clear_salesperson_on_type_change(vals: &mut RawVals) {
    if let Some(kind) = text_of(vals.get("move_type"))
        && !is_sale(&kind)
        && !vals.contains("invoice_user_id")
    {
        vals.insert("invoice_user_id".into(), Cell::Null);
    }
}

#[methods(AccountMove, addon = "account")]
impl AccountMove {
    /// Only customer invoices and credit notes have a salesperson. Whether the salesperson is
    /// still an internal user is not checked: a credit note keeps an archived salesperson.
    #[constrains("invoice_user_id", "move_type")]
    async fn _check_invoice_salesperson(
        this: &RecordSet<AccountMove>,
        tx: &mut Transaction,
    ) -> Result<()> {
        for entry in this.iter() {
            if entry.get(tx, AccountMove::INVOICE_USER_ID).await?.is_some()
                && !entry
                    .get(tx, AccountMove::MOVE_TYPE)
                    .await?
                    .is_some_and(|kind| is_sale(&kind))
            {
                return Err(Error::validation(NOT_CUSTOMER).with_fields(["invoice_user_id"]));
            }
        }
        Ok(())
    }

    /// Live `onchange` when `partner_id` changes on a draft customer document without a
    /// salesperson: proposes the one [`salesperson_for`] gives.
    #[onchange("partner_id")]
    async fn _onchange_invoice_salesperson(
        this: &RecordSet<AccountMove>,
        tx: &mut Transaction,
    ) -> Result<OnchangeResult> {
        let entry = this.as_records();
        let draft = matches!(entry.cell(tx, "state").await?, Cell::Str(s) if s.as_ref() == "draft");
        let customer =
            text_of(Some(&entry.cell(tx, "move_type").await?)).is_some_and(|kind| is_sale(&kind));
        let empty = id_of(&entry.cell(tx, "invoice_user_id").await?, "invoice_user_id")?.is_none();
        if !(draft && customer && empty) {
            return Ok(OnchangeResult::none());
        }
        let Some(partner) = id_of(&entry.cell(tx, "partner_id").await?, "partner_id")? else {
            return Ok(OnchangeResult::none());
        };
        if let Some(user) = salesperson_for(tx, this.env(), Some(partner)).await? {
            entry
                .write_base(
                    tx,
                    RawVals::new().set_cell("invoice_user_id", Cell::Id(user)),
                )
                .await?;
        }
        Ok(OnchangeResult::none())
    }
}
