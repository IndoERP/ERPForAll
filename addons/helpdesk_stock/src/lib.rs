// SPDX-License-Identifier: MIT OR Apache-2.0
//! Returns and replacement shipments for customer support tickets.
use erp_sdk::prelude::*;

mod demo;

erp_sdk::addon!(
    name = "helpdesk_stock",
    depends = ["base", "helpdesk", "stock"]
);
erp_sdk::model_ref!(Ticket = "helpdesk.ticket");

erp_sdk::model_ref!(Picking = "stock.picking");

#[extend(Ticket, addon = "helpdesk_stock")]
pub struct StockFollowup {
    #[field(
        many2one,
        comodel = "stock.picking",
        ondelete = "set null",
        copy = false,
        groups = "stock.group_stock_user",
        string = "Original delivery"
    )]
    pub followup_delivery_id: Option<RecId>,
}

fn transfer_id(action: &Value) -> Result<i64> {
    match action {
        Value::Json(value) => value.get("res_id").and_then(|id| id.as_i64()),
        Value::Map(map) => match map.get("res_id") {
            Some(Value::Int(id)) => Some(*id),
            _ => None,
        },
        _ => None,
    }
    .filter(|id| *id > 0)
    .ok_or_else(|| Error::invariant("Stock did not return the created transfer."))
}

async fn followup(ticket: &Records, tx: &mut Transaction, exchange: bool) -> Result<Value> {
    ticket
        .ensure_one()?
        .check_access(tx, erp_sdk::Operation::Write)
        .await?;
    let source = ticket.related(tx, "followup_delivery_id").await?;
    let key = source
        .ids()
        .first()
        .copied()
        .ok_or_else(|| Error::user("Choose a completed delivery."))?;
    let kind = if exchange {
        "stock_exchange"
    } else {
        "stock_return"
    }
    .to_owned();
    ticket
        .call::<_, ()>(tx, "_helpdesk_validate_document", (source.clone(),))
        .await?;
    if source.cell(tx, "state").await? != Cell::Str("done".into())
        || source
            .related(tx, "picking_type_id")
            .await?
            .cell(tx, "code")
            .await?
            != Cell::Str("outgoing".into())
    {
        return Err(Error::validation(
            "Returns start from a completed outbound delivery.",
        ));
    }
    if let Some(result) = ticket
        .call::<_, Option<Value>>(tx, "_helpdesk_begin_followup", (kind.clone(), key))
        .await?
    {
        return Ok(result);
    }
    let created: Value = if exchange {
        let prior: Option<Value> = ticket
            .call(
                tx,
                "_helpdesk_begin_followup",
                ("stock_return".to_owned(), key),
            )
            .await?;
        let prior = prior.ok_or_else(|| {
            Error::user("Create the ticket's return before arranging a replacement.")
        })?;
        let reversal = source.browse([transfer_id(&prior)?])?;
        reversal.call(tx, "action_exchange", ()).await?
    } else {
        source.call(tx, "action_return", ()).await?
    };
    let doc = source.browse([transfer_id(&created)?])?;
    ticket
        .call(tx, "_helpdesk_finish_followup", (kind, key, doc))
        .await
}

#[methods(Ticket, addon = "helpdesk_stock")]
impl StockFollowup {
    #[method]
    #[rpc(effect = write)]
    async fn action_helpdesk_return(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        tx.savepoint(async |tx| followup(this.as_records(), tx, false).await)
            .await
    }
    #[method]
    #[rpc(effect = write)]
    async fn action_helpdesk_exchange(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        tx.savepoint(async |tx| followup(this.as_records(), tx, true).await)
            .await
    }
}

fn public_status(kind: &str, state: &str) -> Option<&'static str> {
    match (kind, state) {
        ("stock_return", "done") => Some("Return received"),
        ("stock_exchange", "done") => Some("Replacement shipped"),
        _ => None,
    }
}

#[extend(Picking, addon = "helpdesk_stock")]
pub struct PublicProgress {}

#[methods(Picking, addon = "helpdesk_stock")]
impl PublicProgress {
    #[method]
    async fn _helpdesk_progress_label(
        _this: &RecordSet<Picking>,
        _tx: &mut Transaction,
        kind: String,
        state: String,
    ) -> Result<Option<(String, bool)>> {
        Ok(public_status(&kind, &state).map(|label| (label.to_owned(), true)))
    }
}

/// Publish source state changes even when domain services complete them using SQL.
pub static SQL_MANIFEST: erp_sdk::sql_objects::SqlObjectManifest =
    erp_sdk::sql_objects::SqlObjectManifest::new("helpdesk_stock", &["followup_state"]);
#[erp_sdk::sql_objects::linkme::distributed_slice(erp_sdk::sql_objects::SQL_OBJECT_DECLS)]
#[linkme(crate = erp_sdk::sql_objects::linkme)]
static FOLLOWUP_STATE: erp_sdk::sql_objects::SqlObjectDecl = {
    use erp_sdk::sql_objects::{SqlEvent, SqlLevel, SqlObjectDecl, SqlTiming, SqlTriggerDecl};
    SqlObjectDecl::trigger(
        "helpdesk_stock",
        "followup_state",
        SqlTriggerDecl::new(
            "helpdesk_stock_followup_state",
            "stock.picking",
            ("helpdesk", "record_followup"),
            SqlTiming::After,
            &[SqlEvent::Update],
            SqlLevel::Statement,
        )
        .old_table("old_rows")
        .new_table("new_rows"),
    )
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_only_customer_facing_progress() {
        assert_eq!(public_status("stock_return", "assigned"), None);
        assert_eq!(
            public_status("stock_return", "done"),
            Some("Return received")
        );
        assert_eq!(
            public_status("stock_exchange", "done"),
            Some("Replacement shipped")
        );
    }
}
