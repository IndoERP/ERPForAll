// SPDX-License-Identifier: MIT OR Apache-2.0
//! List actions keep the approval, posting and history of each product on its own document.
use erp_addon_base::{
    ir_actions::IrActionsServer,
    server_action::{ActionResult, RunnerCtx},
};
use erp_sdk::prelude::*;
use erp_sdk::serde_json::json;
use erp_sdk::{BoxFuture, ErrorKind, Operation};

#[extend(IrActionsServer, addon = "valuation")]
struct InventoryActions {
    #[field(
        selection,
        selection_add = [
            ("valuation_submit", "Submit inventory openings and closes"),
            ("valuation_approve", "Approve inventory openings and closes"),
        ],
        ondelete = [("valuation_submit", "cascade"), ("valuation_approve", "cascade")]
    )]
    state: Option<Arc<str>>,
}

erp_addon_base::server_action_runner!(
    /// Submit each selected draft under the caller's identity.
    SUBMIT = { state: "valuation_submit", multi: true, run: submit }
);
erp_addon_base::server_action_runner!(
    /// Submit an independent decision for each selected adjustment.
    APPROVE = { state: "valuation_approve", multi: true, run: approve }
);

fn submit(ctx: RunnerCtx<'_>) -> BoxFuture<'_, Result<Option<ActionResult>>> {
    Box::pin(review(ctx, "action_submit"))
}

fn approve(ctx: RunnerCtx<'_>) -> BoxFuture<'_, Result<Option<ActionResult>>> {
    Box::pin(review(ctx, "action_approve"))
}

fn db(err: impl std::fmt::Display) -> Error {
    Error::db(format!("Reading selected inventory adjustments: {err}"))
}

async fn review(mut ctx: RunnerCtx<'_>, method: &'static str) -> Result<Option<ActionResult>> {
    let selected = ctx.records();
    if selected.model_name() != "stock.cost.adjustment" || selected.ids().is_empty() {
        return Err(Error::validation(
            "Choose inventory openings or closes first.",
        ));
    }
    let tx = ctx.tx();
    selected.check_access(tx, Operation::Write).await?;
    let rows = tx
        .query(
            "SELECT a.id,a.kind,concat(t.name->>'en_US',' (#',a.product_id,', ',a.name,')')
         FROM stock_cost_adjustment a JOIN product_product p ON p.id=a.product_id
         JOIN product_template t ON t.id=p.product_tmpl_id
         WHERE a.id=ANY($1) ORDER BY a.company_id,a.product_id,a.date,a.id",
            &[&selected.ids()],
        )
        .await?;
    if rows.len() != selected.ids().len() {
        return Err(Error::validation(
            "Refresh the list of inventory adjustments.",
        ));
    }
    let mut failures = Vec::new();
    let mut processed = 0;
    for row in rows {
        let id: i64 = row.try_get(0).map_err(db)?;
        let kind: &str = row.try_get(1).map_err(db)?;
        let name: &str = row.try_get(2).map_err(db)?;
        if !matches!(kind, "opening" | "opening_import" | "period_close") {
            failures.push(format!("{name}: choose an opening or a period close."));
            continue;
        }
        let record = selected.browse([id])?;
        match tx
            .savepoint(async |tx| record.call::<_, ()>(tx, method, ()).await)
            .await
        {
            Ok(()) => processed += 1,
            Err(e) if matches!(e.kind(), ErrorKind::Validation | ErrorKind::UserError) => {
                failures.push(format!("{name}: {}", e.message()));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(Some(ActionResult::new(json!({
        "type":"ir.actions.client","tag":"display_notification","params":{
            "title":"Inventory openings and closes",
            "message":format!("Processed {processed}. Failed {}. {}",failures.len(),failures.join("\n")),
            "type":if failures.is_empty() {"success"} else {"warning"},
            "sticky":!failures.is_empty()
        }
    }))?))
}
