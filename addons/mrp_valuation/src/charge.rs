// SPDX-License-Identifier: MIT OR Apache-2.0
//! Allocate posted WIP debits to the actual finished receipts. A posted GL source cannot be
//! consumed twice: the valuation engine reserves the debit atomically at independent approval.
use super::{Output, Production, arithmetic, budgets, db, share, today};
use erp_sdk::{Operation, prelude::*, serde_json::json};

erp_sdk::model_ref!(Adjustment = "stock.cost.adjustment");

#[model(name="mrp.cost.charge",description="Production conversion charge",rec_name="name",order="id desc",
    company_access=direct(field="company_id",branch="exact",empty="deny",parent="production_id"),
    constraints=[("_source","UNIQUE(production_id,book_id,source_line_id)","Allocate each source debit to the order once per book."),
    ("_amount","CHECK(amount>0)","A conversion charge must be positive.")])]
struct Charge {
    #[field(char, required)]
    name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "mrp.production",
        required,
        ondelete = "restrict",
        index = true
    )]
    production_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "res.company",
        related = "production_id.company_id",
        store = true,
        readonly = true
    )]
    company_id: Option<RecId>,
    #[field(many2one, comodel = "mrp.workorder", ondelete = "restrict")]
    workorder_id: Option<RecId>,
    #[field(selection,selection=[("labor","Labor"),("machine","Machine"),("overhead","Overhead"),("vendor","Subcontracted service")],required,default="labor")]
    cost_element: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "stock.posting.book",
        required,
        ondelete = "restrict"
    )]
    book_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "account.move.line",
        required,
        ondelete = "restrict",
        string = "Posted WIP debit"
    )]
    source_line_id: Option<RecId>,
    #[field(date, required)]
    date: Option<Date>,
    #[field(float, digits = 0, required)]
    amount: Decimal,
    #[field(
        one2many,
        comodel = "stock.cost.adjustment",
        inverse_name = "mrp_charge_id",
        readonly = true,
        string = "Receipt allocations"
    )]
    adjustment_ids: Vec<RecId>,
}
#[extend(Adjustment, addon = "mrp_valuation")]
struct ChargedAdjustment {
    #[field(
        many2one,
        comodel = "mrp.cost.charge",
        copy = false,
        readonly = true,
        ondelete = "restrict",
        index = true
    )]
    mrp_charge_id: Option<RecId>,
}
#[derive(Default)]
struct Allocating(bool);
#[methods(Adjustment, addon = "mrp_valuation")]
impl ChargedAdjustment {
    #[method(override)]
    async fn create(
        this: &RecordSet<Adjustment>,
        tx: &mut Transaction,
        vals: Vec<RawVals>,
        sup: Super,
    ) -> Result<Records> {
        if !tx.extension::<Allocating>().0
            && (this.env().context().contains("default_mrp_charge_id")
                || vals.iter().any(|v| v.contains("mrp_charge_id")))
        {
            return Err(Error::validation(
                "Receipt allocations originate from the production charge.",
            ));
        }
        sup.call(tx, this.as_records(), (vals,)).await
    }
    #[method(override)]
    async fn write(
        this: &RecordSet<Adjustment>,
        tx: &mut Transaction,
        vals: RawVals,
        sup: Super,
    ) -> Result<()> {
        if vals.contains("mrp_charge_id") || is_allocation(this.as_records(), tx).await? {
            return Err(Error::validation(
                "Recalculate the production charge to change its receipt allocations.",
            ));
        }
        sup.call(tx, this.as_records(), (vals,)).await
    }
    #[method(override)]
    async fn unlink(this: &RecordSet<Adjustment>, tx: &mut Transaction, sup: Super) -> Result<()> {
        if !tx.extension::<Allocating>().0 && is_allocation(this.as_records(), tx).await? {
            return Err(Error::validation(
                "Reset the charge to remove its draft allocations together.",
            ));
        }
        sup.call(tx, this.as_records(), ()).await
    }
}
async fn is_allocation(r: &Records, tx: &mut Transaction) -> Result<bool> {
    Ok(!tx.query("SELECT 1 FROM stock_cost_adjustment WHERE id=ANY($1) AND mrp_charge_id IS NOT NULL LIMIT 1",&[&r.ids()]).await?.is_empty())
}
async fn ensure_editable(r: &Records, tx: &mut Transaction) -> Result<()> {
    tx.query(
        "SELECT id FROM mrp_cost_charge WHERE id=ANY($1) ORDER BY id FOR UPDATE",
        &[&r.ids()],
    )
    .await?;
    if !tx
        .query(
            "SELECT 1 FROM stock_cost_adjustment WHERE mrp_charge_id=ANY($1) LIMIT 1",
            &[&r.ids()],
        )
        .await?
        .is_empty()
    {
        return Err(Error::validation(
            "Reset all draft allocations before editing this charge. Submitted and posted costs are retained.",
        ));
    }
    Ok(())
}
async fn open_order(r: &Records, tx: &mut Transaction) -> Result<()> {
    tx.flush().await?;
    let rows=tx.query("SELECT DISTINCT production_id FROM mrp_cost_charge WHERE id=ANY($1) ORDER BY production_id", &[&r.ids()]).await?;
    for row in rows {
        let id: i64 = row.try_get(0).map_err(db)?;
        let state = tx
            .query(
                "SELECT state FROM mrp_production WHERE id=$1 FOR UPDATE",
                &[&id],
            )
            .await?;
        if !matches!(
            state[0].try_get::<_, &str>(0).map_err(db)?,
            "released" | "progress" | "produced"
        ) {
            return Err(Error::validation(
                "Record conversion charges on a released, open production order.",
            ));
        }
    }
    Ok(())
}
#[methods(Charge, addon = "mrp_valuation")]
impl Charge {
    #[method(override)]
    async fn create(
        this: &RecordSet<Charge>,
        tx: &mut Transaction,
        vals: Vec<RawVals>,
        sup: Super,
    ) -> Result<Records> {
        tx.savepoint(async |tx| {
            let created: Records = sup.call(tx, this.as_records(), (vals,)).await?;
            open_order(&created, tx).await?;
            Ok(created)
        })
        .await
    }
    #[method(override)]
    async fn write(
        this: &RecordSet<Charge>,
        tx: &mut Transaction,
        vals: RawVals,
        sup: Super,
    ) -> Result<()> {
        let r = this.as_records();
        r.check_access(tx, Operation::Write).await?;
        tx.savepoint(async |tx| {
            ensure_editable(r, tx).await?;
            let (): () = sup.call(tx, r, (vals,)).await?;
            open_order(r, tx).await
        })
        .await
    }
    #[method(override)]
    async fn unlink(this: &RecordSet<Charge>, tx: &mut Transaction, sup: Super) -> Result<()> {
        let r = this.as_records();
        r.check_access(tx, Operation::Unlink).await?;
        ensure_editable(r, tx).await?;
        sup.call(tx, r, ()).await
    }
    #[method]
    #[rpc(effect=write)]
    async fn action_allocate(this: &RecordSet<Charge>, tx: &mut Transaction) -> Result<Value> {
        let r = this.ensure_one()?.as_records();
        r.check_access(tx, Operation::Write).await?;
        let ids = tx
            .savepoint(async |tx| {
                let old = std::mem::replace(&mut tx.extension::<Allocating>().0, true);
                let result = allocate(r, tx).await;
                tx.extension::<Allocating>().0 = old;
                result
            })
            .await?;
        Ok(Value::Json(Arc::new(
            json!({"type":"ir.actions.act_window","name":"Production charge allocations","res_model":"stock.cost.adjustment","views":[[false,"list"],[false,"form"]],"domain":[["id","in",ids]],"target":"current"}),
        )))
    }
    #[method]
    #[rpc(effect=write)]
    async fn action_reset(this: &RecordSet<Charge>, tx: &mut Transaction) -> Result<()> {
        let r = this.ensure_one()?.as_records();
        r.check_access(tx, Operation::Write).await?;
        tx.query(
            "SELECT id FROM mrp_cost_charge WHERE id=$1 FOR UPDATE",
            &[&r.int()?],
        )
        .await?;
        let rows=tx.query("SELECT id,state FROM stock_cost_adjustment WHERE mrp_charge_id=$1 ORDER BY id FOR UPDATE",&[&r.int()?]).await?;
        let mut ids = Vec::<i64>::new();
        for row in rows {
            if row.try_get::<_, &str>(1).map_err(db)? != "draft" {
                return Err(Error::validation(
                    "Only a completely draft charge can be reset.",
                ));
            }
            ids.push(row.try_get(0).map_err(db)?);
        }
        let drafts = r.env().records("stock.cost.adjustment")?.browse(ids)?;
        let old = std::mem::replace(&mut tx.extension::<Allocating>().0, true);
        let result = drafts.unlink(tx).await;
        tx.extension::<Allocating>().0 = old;
        result
    }
}
async fn allocate(r: &Records, tx: &mut Transaction) -> Result<Vec<i64>> {
    let order = r.related(tx, "production_id").await?;
    order.check_access(tx, Operation::Read).await?;
    let oid = order.int()?;
    let id = r.int()?;
    tx.flush().await?;
    let state = tx
        .query(
            "SELECT state FROM mrp_production WHERE id=$1 FOR UPDATE",
            &[&oid],
        )
        .await?;
    tx.query(
        "SELECT id FROM mrp_cost_charge WHERE id=$1 FOR UPDATE",
        &[&id],
    )
    .await?;
    let existing = tx
        .query(
            "SELECT id FROM stock_cost_adjustment WHERE mrp_charge_id=$1 ORDER BY id",
            &[&id],
        )
        .await?;
    if !existing.is_empty() {
        return existing.iter().map(|x| x.try_get(0).map_err(db)).collect();
    }
    if state[0].try_get::<_, &str>(0).map_err(db)? != "produced" {
        return Err(Error::user(
            "Finish production before allocating charges to actual receipts.",
        ));
    }
    let source = r.related(tx, "source_line_id").await?;
    source.check_access(tx, Operation::Read).await?;
    let cfg=tx.query("SELECT c.book_id,c.company_id,c.amount,c.date,c.cost_element,c.workorder_id,cur.rounding,l.account_id
        FROM mrp_cost_charge c JOIN account_move_line l ON l.id=c.source_line_id
        JOIN account_move m ON m.id=l.move_id AND m.company_id=c.company_id AND m.state='posted' AND m.date<=c.date
        JOIN stock_posting_book b ON b.id=c.book_id AND b.company_id=c.company_id
        JOIN res_company co ON co.id=c.company_id JOIN res_currency cur ON cur.id=co.currency_id
        WHERE c.id=$1 AND l.balance>=c.amount AND c.amount>0 AND (c.workorder_id IS NULL OR EXISTS(SELECT 1 FROM mrp_workorder w WHERE w.id=c.workorder_id AND w.production_id=c.production_id))",&[&id]).await?;
    let head=cfg.first().ok_or_else(||Error::validation("Choose an operation on this order, its valuation book, and a posted company debit covering the charge."))?;
    let book: i64 = head.try_get(0).map_err(db)?;
    let company: i64 = head.try_get(1).map_err(db)?;
    let amount: Decimal = head.try_get(2).map_err(db)?;
    let date: Date = head.try_get(3).map_err(db)?;
    if head.try_get::<_, &str>(4).map_err(db)? == "vendor" {
        let work = head
            .try_get::<_, Option<i64>>(5)
            .map_err(db)?
            .ok_or_else(|| Error::validation("Select the subcontracted operation."))?;
        let valid: bool = r
            .env()
            .records("mrp.workorder")?
            .browse([work])?
            .call(tx, "_mrp_vendor_charge_source", (source.int()?,))
            .await?;
        if !valid {
            return Err(Error::validation(
                "Choose the posted vendor bill line for this operation's accepted service PO.",
            ));
        }
    }
    let inc: Decimal = head.try_get(6).map_err(db)?;
    let account: i64 = head.try_get(7).map_err(db)?;
    if share(amount, Decimal::ONE, Decimal::ONE, inc)? != amount {
        return Err(Error::validation(
            "Enter the charge in the book currency's monetary increment.",
        ));
    }
    let outs=tx.query("SELECT m.id,m.role,m.fixed_cost,m.allocation_percent,SUM(d.quantity),bool_and(d.counterpart_account_id=$3)
        FROM mrp_material m JOIN mrp_event e ON e.material_id=m.id AND e.production_id=$1 AND e.kind='produce' AND e.state='posted'
        JOIN stock_cost_distribution d ON d.move_id=e.move_id AND d.book_id=$2 AND d.event='production_receipt'
        GROUP BY m.id ORDER BY m.id",&[&oid,&book,&account]).await?;
    let mut outputs = Vec::new();
    for row in outs {
        if !row.try_get::<_, bool>(5).map_err(db)? {
            return Err(Error::validation(
                "Use the WIP debit matched to this order's output receipts.",
            ));
        }
        let fixed: Decimal = row.try_get(2).map_err(db)?;
        outputs.push(Output {
            key: row.try_get(0).map_err(db)?,
            primary: row.try_get::<_, &str>(1).map_err(db)? == "primary",
            quantity: row.try_get(4).map_err(db)?,
            fixed: Decimal::ZERO,
            percent: if fixed.is_zero() {
                row.try_get(3).map_err(db)?
            } else {
                Decimal::ZERO
            },
        });
    }
    let portions = budgets(&outputs, amount, inc, true)?;
    let mut result = Vec::new();
    let docs = r.env().records("stock.cost.adjustment")?;
    for (out, (_, pool)) in outputs.iter().zip(portions) {
        if pool.is_zero() {
            continue;
        }
        let mut units = Decimal::ZERO;
        let mut paid = Decimal::ZERO;
        for row in tx.query("SELECT d.id,d.product_id,d.site_id,d.quantity FROM mrp_event e JOIN stock_cost_distribution d ON d.move_id=e.move_id WHERE e.material_id=$1 AND e.kind='produce' AND d.book_id=$2 AND d.event='production_receipt' ORDER BY d.id",&[&out.key,&book]).await?{
            units=units.checked_add(row.try_get(3).map_err(db)?).ok_or_else(arithmetic)?;
            let accrued=share(pool,units,out.quantity,inc)?;let value=accrued.checked_sub(paid).ok_or_else(arithmetic)?;paid=accrued;
            if value.is_zero(){continue;}
            let receipt:i64=row.try_get(0).map_err(db)?;
            let mut vals=RawVals::new().set_cell("name",r.cell(tx,"name").await?).set_cell("reason",Cell::Str(format!("Production charge #{id} on order #{oid}").into())).set_cell("kind",Cell::Str("conversion_cost".into())).set_cell("product_id",Cell::Id(row.try_get(1).map_err(db)?)).set_cell("company_id",Cell::Id(company)).set_cell("target_book_id",Cell::Id(book)).set_cell("receipt_id",Cell::Id(receipt)).set_cell("amount",Cell::Decimal(value)).set_cell("date",Cell::Date(date)).set_cell("opening_line_id",Cell::Id(source.int()?)).set_cell("mrp_charge_id",Cell::Id(id));
            if let Some(site)=row.try_get::<_,Option<i64>>(2).map_err(db)?{vals.insert("site_id".into(),Cell::Id(site));}
            result.push(docs.create(tx,vec![vals]).await?.int()?);
        }
    }
    Ok(result)
}
#[extend(Production, addon = "mrp_valuation")]
struct ChargeOrder {
    #[field(
        one2many,
        comodel = "mrp.cost.charge",
        inverse_name = "production_id",
        readonly = true
    )]
    mrp_charge_ids: Vec<RecId>,
}
#[methods(Production, addon = "mrp_valuation")]
impl ChargeOrder {
    #[method]
    #[rpc(effect=read)]
    async fn action_mrp_charge(
        this: &RecordSet<Production>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        let r = this.ensure_one()?.as_records();
        r.check_access(tx, Operation::Read).await?;
        r.env()
            .records("mrp.cost.charge")?
            .check_access(tx, Operation::Create)
            .await?;
        let company = r.related(tx, "company_id").await?.int()?;
        let date = today(tx, company).await?.to_string();
        Ok(Value::Json(Arc::new(
            json!({"type":"ir.actions.act_window","name":"Production conversion charge","res_model":"mrp.cost.charge","views":[[false,"form"]],"context":{"default_production_id":r.int()?,"default_date":date},"target":"current"}),
        )))
    }
}
