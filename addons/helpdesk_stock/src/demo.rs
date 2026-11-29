// SPDX-License-Identifier: MIT OR Apache-2.0
//! Demonstrate a real returned delivery using the demo catalogue and warehouse.
use super::{Ticket, transfer_id};
use erp_sdk::prelude::*;

async fn completed_transfer(
    tx: &mut Transaction,
    operation: &Records,
    partner: Cell,
    company: i64,
    product: i64,
) -> Result<Records> {
    let env = operation.env();
    let from = operation.cell(tx, "default_location_src_id").await?;
    let to = operation.cell(tx, "default_location_dest_id").await?;
    let transfer = env
        .records("stock.picking")?
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell(
                        "picking_type_id",
                        Cell::Id(operation.ensure_one()?.ids()[0]),
                    )
                    .set_cell("partner_id", partner)
                    .set_cell("location_id", from.clone())
                    .set_cell("location_dest_id", to.clone())
                    .set_cell("origin", Cell::Str("Helpdesk demo delivery".into())),
            ],
        )
        .await?;
    env.records("stock.move")?
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("company_id", Cell::Id(company))
                    .set_cell("product_id", Cell::Id(product))
                    .set_cell("picking_id", Cell::Id(transfer.ids()[0]))
                    .set_cell("location_id", from)
                    .set_cell("location_dest_id", to)
                    .set_cell("product_uom_qty", Cell::Decimal(Decimal::ONE)),
            ],
        )
        .await?;
    for action in ["action_confirm", "action_assign", "button_validate"] {
        transfer.call::<(), ()>(tx, action, ()).await?;
    }
    Ok(transfer)
}

#[methods(Ticket, addon = "helpdesk_stock")]
impl Ticket {
    #[method]
    #[data_callable(model)]
    async fn _demo_damaged_delivery_return(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
        template_id: i64,
    ) -> Result<()> {
        if !this.env().su() {
            return Err(Error::access("Demo data is loaded by the installer only."));
        }
        let ticket = this.as_records().browse([ticket_id])?;
        if !ticket.related(tx, "followup_delivery_id").await?.is_empty() {
            return Ok(());
        }
        let Cell::Id(company) = ticket.cell(tx, "company_id").await? else {
            return Err(Error::invariant("The demo ticket needs a company."));
        };
        let env = this
            .env()
            .with_company(company)?
            .without_default_overrides();
        let ticket = ticket.with_env(env.clone());
        let product = env
            .records("product.product")?
            .search(
                tx,
                &Domain::condition("product_tmpl_id", Operator::Eq, template_id)?,
            )
            .await?;
        let product = product.ensure_one()?.ids()[0];
        let warehouse = env
            .records("stock.warehouse")?
            .search_with(
                tx,
                &Domain::condition("company_id", Operator::Eq, company)?,
                &SearchOptions::default().limit(1),
            )
            .await?;
        let incoming = warehouse.ensure_one()?.related(tx, "in_type_id").await?;
        let outgoing = warehouse.related(tx, "out_type_id").await?;
        completed_transfer(tx, &incoming, Cell::Null, company, product).await?;
        let customer = ticket.cell(tx, "partner_id").await?;
        let delivery = completed_transfer(tx, &outgoing, customer, company, product).await?;
        ticket
            .write(
                tx,
                RawVals::new().set_cell("followup_delivery_id", Cell::Id(delivery.ids()[0])),
            )
            .await?;
        let action: Value = ticket.call(tx, "action_helpdesk_return", ()).await?;
        let returned = delivery.browse([transfer_id(&action)?])?;
        for method in [
            "action_return_all",
            "action_confirm",
            "action_assign",
            "button_validate",
        ] {
            returned.call::<(), ()>(tx, method, ()).await?;
        }
        Ok(())
    }
}
