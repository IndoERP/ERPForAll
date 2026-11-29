// SPDX-License-Identifier: MIT OR Apache-2.0
//! The authenticated caller must be able to read the ledger, the source line and its parent.
use erp_sdk::Operation;
use erp_sdk::prelude::*;

erp_sdk::model_ref!(pub Commitment = "account.budget.commitment");
erp_sdk::model_ref!(pub Reservation = "account.budget.reservation");

#[extend(Commitment, addon = "purchase")]
struct PurchaseCommitment {}
#[methods(Commitment, addon = "purchase")]
impl PurchaseCommitment {
    #[method]
    #[rpc(effect = read)]
    async fn action_open_purchase_source(
        this: &RecordSet<Commitment>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        open(
            tx,
            this.as_records(),
            "purchase.order.line",
            "order_id",
            "purchase.order",
            "Purchase Order",
        )
        .await
    }
}

#[extend(Reservation, addon = "purchase")]
struct PurchaseReservation {}
#[methods(Reservation, addon = "purchase")]
impl PurchaseReservation {
    #[method]
    #[rpc(effect = read)]
    async fn action_open_purchase_source(
        this: &RecordSet<Reservation>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        open(
            tx,
            this.as_records(),
            "purchase.request.line",
            "request_id",
            "purchase.request",
            "Purchase Request",
        )
        .await
    }
}

async fn open(
    tx: &mut Transaction,
    ledger: &Records,
    source_model: &str,
    parent_field: &str,
    parent_model: &str,
    title: &str,
) -> Result<Value> {
    ledger.ensure_one()?;
    ledger.check_access(tx, Operation::Read).await?;
    if source_model == "purchase.order.line"
        && ledger.cell(tx, "source_model").await? != Cell::Str(source_model.into())
    {
        return Err(Error::validation(
            "This ledger entry has no matching purchase source.",
        ));
    }
    let Cell::BigInt(id) = ledger.cell(tx, "source_id").await? else {
        return Err(Error::invariant("The budget entry has no source id."));
    };
    let line = ledger.env().records(source_model)?.browse([id.get()])?;
    line.check_access(tx, Operation::Read).await?;
    let company = ledger.cell(tx, "company_id").await?;
    if !matches!(company, Cell::Id(_)) || company != line.cell(tx, "company_id").await? {
        return Err(Error::access(
            "The source document is outside the ledger company.",
        ));
    }
    let Cell::Id(parent_id) = line.cell(tx, parent_field).await? else {
        return Err(Error::validation(
            "The source document is no longer available.",
        ));
    };
    let parent = ledger.env().records(parent_model)?.browse([parent_id])?;
    parent.check_access(tx, Operation::Read).await?;
    if company != parent.cell(tx, "company_id").await? {
        return Err(Error::access(
            "The source document is outside the ledger company.",
        ));
    }
    Ok(crate::request::form_action(parent_model, parent_id, title))
}
