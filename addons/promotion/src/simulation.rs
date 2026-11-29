// SPDX-License-Identifier: MIT OR Apache-2.0
//! A native transient basket for merchandising staff; simulated unit prices are hypothetical.
use crate::{engine, service};
use erp_sdk::prelude::*;
use erp_sdk::{
    Operation,
    serde_json::{Value as Json, json},
};

#[model(name="promotion.simulation",description="Promotion Simulation",kind="transient",
company_access=direct(field="company_id",branch="exact",empty="deny"),transient_max_age_seconds=7200,transient_max_count=1000)]
pub struct Simulation {
    #[field(
        many2one,
        comodel = "res.company",
        required = true,
        ondelete = "restrict"
    )]
    pub company_id: Option<RecId>,
    #[field(char, size = 96, required = true)]
    pub store_code: Option<Arc<str>>,
    #[field(date, required = true)]
    pub date: Option<Date>,
    #[field(boolean, string = "Member purchase")]
    pub member: bool,
    #[field(char, size = 128, string = "Promotion code")]
    pub code: Option<Arc<str>>,
    #[field(
        one2many,
        comodel = "promotion.simulation.item",
        inverse_name = "simulation_id",
        string = "Basket"
    )]
    pub item_ids: Vec<RecId>,
    #[field(
        one2many,
        comodel = "promotion.simulation.tender",
        inverse_name = "simulation_id",
        string = "Payments"
    )]
    pub tender_ids: Vec<RecId>,
    #[field(text, readonly = true, string = "Pricing breakdown")]
    pub result: Option<Arc<str>>,
}
#[model(name="promotion.simulation.item",description="Simulated Basket Item",kind="transient",
company_access=parent(edge="simulation_id"),transient_max_age_seconds=7200,transient_max_count=5000)]
pub struct SimulationItem {
    #[field(
        many2one,
        comodel = "promotion.simulation",
        required = true,
        ondelete = "cascade",
        index = true
    )]
    pub simulation_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "product.product",
        required = true,
        ondelete = "restrict"
    )]
    pub product_id: Option<RecId>,
    #[field(float,digits=(24,6),default=1.0,required=true)]
    pub qty: Decimal,
    #[field(float,digits=(24,6),required=true)]
    pub unit_price: Decimal,
}
#[model(name="promotion.simulation.tender",description="Simulated Payment",kind="transient",
company_access=parent(edge="simulation_id"),transient_max_age_seconds=7200,transient_max_count=5000)]
pub struct SimulationTender {
    #[field(
        many2one,
        comodel = "promotion.simulation",
        required = true,
        ondelete = "cascade",
        index = true
    )]
    pub simulation_id: Option<RecId>,
    #[field(char, size = 96, required = true, string = "Payment method code")]
    pub method: Option<Arc<str>>,
    #[field(float,digits=(24,6),required=true)]
    pub amount: Decimal,
}
fn remaining(offer: &Json) -> String {
    let uses = offer["uses_remaining"].as_i64().map(|n| n.to_string());
    let units = offer["qty_remaining"].as_str();
    match (uses, units) {
        (Some(n), Some(q)) => format!(" · Remaining: {n} redemptions, {q} units"),
        (Some(n), None) => format!(" · Remaining: {n} redemptions"),
        (None, Some(q)) => format!(" · Remaining: {q} units"),
        (None, None) => String::new(),
    }
}

#[methods(Simulation, addon = "promotion")]
impl Simulation {
    #[method(override)]
    async fn default_get(
        this: &RecordSet<Simulation>,
        tx: &mut Transaction,
        fields: Vec<String>,
        sup: Super,
    ) -> Result<erp_sdk::ValueMap> {
        let mut v: erp_sdk::ValueMap = sup.call(tx, this.as_records(), (fields.clone(),)).await?;
        if fields.iter().any(|s| s == "company_id")
            && !v.contains_key("company_id")
            && let Some(id) = this.env().company_id()?
        {
            v.insert("company_id".into(), Value::Int(id));
        }
        if fields.iter().any(|s| s == "date") && !v.contains_key("date") {
            v.insert("date".into(), Value::Date(this.env().context_today()?));
        }
        Ok(v)
    }
    #[method]
    #[rpc(effect=write)]
    pub async fn action_simulate(
        this: &RecordSet<Simulation>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        let rec = this.as_records();
        rec.ensure_one()?;
        rec.check_access(tx, Operation::Write).await?;
        let co = rec.related(tx, "company_id").await?;
        let currency = co.related(tx, "currency_id").await?;
        let Cell::Date(at) = rec.cell(tx, "date").await? else {
            return Err(Error::validation("Select a simulation date."));
        };
        let mut items = Vec::new();
        let mut payments = Vec::new();
        for item in rec.related(tx, "item_ids").await?.iter() {
            items.push(json!({
                "key": item.int()?.to_string(),
                "product_id": item.related(tx, "product_id").await?.int()?,
                "qty": engine::s(service::decimal(&item, tx, "qty").await?),
                "unit_price": engine::s(service::decimal(&item, tx, "unit_price").await?),
            }));
        }
        for tender in rec.related(tx, "tender_ids").await?.iter() {
            payments.push(json!({
                "method": service::string(&tender, tx, "method").await?,
                "amount": engine::s(service::decimal(&tender, tx, "amount").await?),
            }));
        }
        let cart = json!({
            "company_id": co.int()?, "store_code": service::string(rec, tx, "store_code").await?,
            "date": at.to_string(), "currency_id": currency.int()?,
            "rounding": engine::s(service::decimal(&currency, tx, "rounding").await?),
            "code": service::string(rec, tx, "code").await?,
            "member": rec.cell(tx, "member").await? == Cell::Bool(true), "offline": false,
            "lines": items, "payments": payments,
        });
        let raw: String = this
            .env()
            .records("promotion.campaign")?
            .call(tx, "_quote_v1", (cart.to_string(),))
            .await?;
        let q: Json = erp_sdk::serde_json::from_str(&raw)
            .map_err(|_| Error::invariant("Invalid promotion quote."))?;
        let mut lines = Vec::new();
        for a in q["applications"]
            .as_array()
            .ok_or_else(|| Error::invariant("Missing applications."))?
        {
            lines.push(format!(
                "{} · {} units · discount {}{}",
                engine::text(a, "name")?,
                engine::text(a, "qty")?,
                engine::text(a, "discount")?,
                remaining(a)
            ));
            for allocation in a["allocations"]
                .as_array()
                .ok_or_else(|| Error::invariant("Missing offer allocations."))?
            {
                let Some(id) = allocation["product_id"].as_i64() else {
                    continue;
                };
                let product = this.env().records("product.product")?.browse([id])?;
                lines.push(format!(
                    "  {} × {} · discount {}",
                    engine::text(allocation, "qty")?,
                    service::string(&product, tx, "display_name").await?,
                    engine::text(allocation, "discount")?
                ));
            }
        }
        for g in q["gifts"]
            .as_array()
            .ok_or_else(|| Error::invariant("Missing gifts."))?
        {
            let product = this
                .env()
                .records("product.product")?
                .browse([engine::id(g, "product_id")?])?;
            lines.push(format!(
                "Gift · {} × {}",
                engine::text(g, "qty")?,
                service::string(&product, tx, "display_name").await?
            ));
        }
        for r in q["rejected"]
            .as_array()
            .ok_or_else(|| Error::invariant("Missing exclusions."))?
        {
            let offer = this
                .env()
                .records("promotion.rule")?
                .browse([engine::id(r, "rule_id")?])?;
            lines.push(format!(
                "{} · {}{}",
                service::string(&offer, tx, "name").await?,
                engine::text(r, "reason")?.replace('_', " "),
                remaining(r)
            ));
        }
        lines.push(format!(
            "Total discount {} · Net total {}",
            engine::text(&q, "discount")?,
            engine::text(&q, "total")?
        ));
        rec.write(
            tx,
            RawVals::new().set_cell("result", Cell::Str(lines.join("\n").into())),
        )
        .await?;
        Ok(Value::Json(Arc::new(
            json!({"type":"ir.actions.act_window","name":"Promotion simulation","res_model":"promotion.simulation","res_id":rec.int()?,"views":[[false,"form"]],"target":"current"}),
        )))
    }
}
