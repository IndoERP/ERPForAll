// SPDX-License-Identifier: MIT OR Apache-2.0
//! The same rule reader serves backoffice previews, online posting and terminal catalogues.
//! Only native callers may commit/reverse allocations or supply a stored catalogue for replay.
use crate::engine::{self, Cart, Quote, Rule};
use crate::models::{Campaign, Offer};
use erp_sdk::SearchOptions;
use erp_sdk::prelude::*;
use erp_sdk::serde_json::{Value as Json, json};

fn eq(name: &str, value: i64) -> Result<Domain> {
    Ok(Domain::condition(name, Operator::Eq, value)?)
}
fn real(cell: Cell) -> Result<i64> {
    if let Cell::Id(id) = cell {
        Ok(id)
    } else {
        Err(Error::validation("Missing promotion relation."))
    }
}
pub(crate) async fn string(r: &Records, tx: &mut Transaction, field: &str) -> Result<String> {
    match r.cell(tx, field).await? {
        Cell::Str(v) => Ok(v.to_string()),
        Cell::Null => Ok(String::new()),
        _ => Err(Error::invariant(format!(
            "Expected promotion text {field}."
        ))),
    }
}
async fn integer(r: &Records, tx: &mut Transaction, field: &str) -> Result<i32> {
    match r.cell(tx, field).await? {
        Cell::Int(n) => Ok(n),
        _ => Err(Error::invariant(format!(
            "Expected promotion integer {field}."
        ))),
    }
}
pub(crate) async fn decimal(r: &Records, tx: &mut Transaction, field: &str) -> Result<Decimal> {
    match r.cell(tx, field).await? {
        Cell::Decimal(n) => Ok(n),
        _ => Err(Error::invariant(format!("Expected exact decimal {field}."))),
    }
}
fn codes(s: &str) -> Result<Vec<String>> {
    if s.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut codes = std::collections::BTreeSet::new();
    for code in s.split(',') {
        let value = engine::bounded(code.trim(), 96)?;
        if !codes.insert(value.to_owned()) {
            return Err(Error::validation(
                "Remove duplicated store or payment codes.",
            ));
        }
    }
    Ok(codes.into_iter().collect())
}
fn covers_store(stores: &[String], store: &str) -> bool {
    stores.is_empty() || stores.iter().any(|candidate| candidate == store)
}
async fn date_field(record: &Records, tx: &mut Transaction, field: &str) -> Result<Option<String>> {
    match record.cell(tx, field).await? {
        Cell::Date(at) => Ok(Some(at.to_string())),
        Cell::Null => Ok(None),
        _ => Err(Error::invariant(format!("Invalid promotion date {field}."))),
    }
}
async fn in_period(rec: &Records, tx: &mut Transaction, at: Date) -> Result<bool> {
    Ok(
        !matches!(rec.cell(tx,"date_from").await?,Cell::Date(start) if start>at)
            && !matches!(rec.cell(tx,"date_to").await?,Cell::Date(end) if end<at),
    )
}
#[methods(Offer, addon = "promotion")]
impl Offer {
    #[method(override)]
    async fn create(
        this: &RecordSet<Offer>,
        tx: &mut Transaction,
        values: Vec<RawVals>,
        sup: Super,
    ) -> Result<Records> {
        let created: Records = sup.call(tx, this.as_records(), (values,)).await?;
        let counters = created
            .ids()
            .into_iter()
            .map(|id| RawVals::new().set_cell("rule_id", Cell::Id(id)))
            .collect();
        privileged(this.env())
            .records("promotion.balance")?
            .create(tx, counters)
            .await?;
        Ok(created)
    }

    #[method]
    #[rpc(effect=read)]
    async fn action_products(this: &RecordSet<Offer>, tx: &mut Transaction) -> Result<Value> {
        let rule = this.ensure_one()?.as_records();
        rule.check_access(tx, erp_sdk::Operation::Read).await?;
        let company = real(rule.cell(tx, "company_id").await?)?;
        let mut domain = vec![
            json!("|"),
            json!(["company_id", "=", false]),
            json!(["company_id", "=", company]),
        ];
        match string(rule, tx, "scope").await?.as_str() {
            "all" => {}
            "category" => domain.push(json!([
                "categ_id",
                "child_of",
                real(rule.cell(tx, "category_id").await?)?
            ])),
            "products" => domain.push(json!([
                "id",
                "in",
                rule.related(tx, "product_ids").await?.ids()
            ])),
            "tag" => domain.push(json!([
                "id",
                "in",
                rule.related(tx, "tag_id")
                    .await?
                    .related(tx, "product_ids")
                    .await?
                    .ids()
            ])),
            _ => return Err(Error::invariant("Unknown promotion product scope.")),
        }
        Ok(Value::Json(Arc::new(json!({
            "type": "ir.actions.act_window", "name": "Qualifying products", "res_model": "product.product",
            "views":[[false, "list"], [false, "form"]], "domain": domain, "target": "current"
        }))))
    }
    #[onchange("kind")]
    async fn _onchange_kind(
        this: &RecordSet<Offer>,
        tx: &mut Transaction,
    ) -> Result<OnchangeResult> {
        let change = OnchangeResult::none();
        Ok(
            match string(this.as_records(), tx, "kind").await?.as_str() {
                "fixed" => change.value("percent", Value::Decimal(Decimal::ZERO)),
                "percent" => change.value("fixed", Value::Decimal(Decimal::ZERO)),
                "buy" | "spend" => change
                    .value("percent", Value::Decimal(Decimal::ZERO))
                    .value("fixed", Value::Decimal(Decimal::ZERO)),
                _ => change,
            },
        )
    }
    #[constrains(
        "scope",
        "product_ids",
        "category_id",
        "tag_id",
        "kind",
        "payment_codes",
        "store_codes",
        "code"
    )]
    async fn _check_target(this: &RecordSet<Offer>, tx: &mut Transaction) -> Result<()> {
        for rule in this.as_records().iter() {
            let valid = match string(&rule, tx, "scope").await?.as_str() {
                "all" => true,
                "products" => !rule.related(tx, "product_ids").await?.is_empty(),
                "category" => !rule.cell(tx, "category_id").await?.is_null(),
                "tag" => !rule.cell(tx, "tag_id").await?.is_null(),
                _ => false,
            };
            if !valid {
                return Err(Error::validation(
                    "Choose the products, category or tag required by the offer.",
                ));
            }
            codes(&string(&rule, tx, "store_codes").await?)?;
            let methods = codes(&string(&rule, tx, "payment_codes").await?)?;
            if string(&rule, tx, "kind").await? == "payment" && methods.is_empty() {
                return Err(Error::validation("Select at least one payment method."));
            }
        }
        Ok(())
    }
    #[method(override)]
    async fn write(
        this: &RecordSet<Offer>,
        tx: &mut Transaction,
        values: RawVals,
        sup: Super,
    ) -> Result<()> {
        if let Some(campaign) = values.get("campaign_id") {
            for r in this.as_records().iter() {
                if r.cell(tx, "campaign_id").await? != *campaign {
                    return Err(Error::validation(
                        "An offer stays with its original campaign.",
                    ));
                }
            }
        }
        sup.call(tx, this.as_records(), (values,)).await
    }
}
fn privileged(env: &Env) -> Env {
    env.without_default_overrides().sudo(true)
}
async fn authorize(
    env: &Env,
    tx: &mut Transaction,
    company: i64,
    currency: i64,
) -> Result<Decimal> {
    if env.company_id()? != Some(company) {
        return Err(Error::access(
            "Select the issuing company before pricing a basket.",
        ));
    }
    if !env.su() && !tx.has_group(env, "promotion.group_promotion_user").await? {
        return Err(Error::access("Promotion pricing access is required."));
    }
    let rec = env.records("res.company")?.browse([company])?;
    if rec.cell(tx, "currency_id").await? != Cell::Id(currency) {
        return Err(Error::validation(
            "Promotion currency differs from the company currency.",
        ));
    }
    decimal(
        &env.records("res.currency")?.browse([currency])?,
        tx,
        "rounding",
    )
    .await
}
async fn revision(rec: &Records, tx: &mut Transaction) -> Result<i64> {
    // Stored rows may predate ordinary writes. Include the original creation stamp in that case.
    for field in ["write_date", "create_date"] {
        if let Cell::DateTime(d) = rec.cell(tx, field).await? {
            return Ok(d.micros());
        }
    }
    Err(Error::invariant("Missing promotion definition timestamp."))
}
async fn offers(
    env: &Env,
    tx: &mut Transaction,
    company: i64,
    store: &str,
    currency: i64,
    at: Date,
    offline: bool,
) -> Result<Json> {
    let rounding = authorize(env, tx, company, currency).await?;
    engine::bounded(store, 96)?;
    let campaigns = env
        .records("promotion.campaign")?
        .search(
            tx,
            &(eq("company_id", company)? & Domain::condition("active", Operator::Eq, true)?),
        )
        .await?;
    let mut rules = Vec::new();
    for campaign in campaigns.iter() {
        let stores = codes(&string(&campaign, tx, "store_codes").await?)?;
        if !covers_store(&stores, store) || !in_period(&campaign, tx, at).await? {
            continue;
        }
        let definitions = env
            .records("promotion.rule")?
            .search(
                tx,
                &(eq("campaign_id", campaign.int()?)?
                    & Domain::condition("active", Operator::Eq, true)?),
            )
            .await?;
        let parent_version = revision(&campaign, tx).await?;
        let campaign_from = date_field(&campaign, tx, "date_from").await?;
        let campaign_to = date_field(&campaign, tx, "date_to").await?;
        for offer in definitions.iter() {
            let offer_stores = codes(&string(&offer, tx, "store_codes").await?)?;
            if !covers_store(&offer_stores, store) || !in_period(&offer, tx, at).await? {
                continue;
            }
            let uses_limit = integer(&offer, tx, "uses_limit").await?;
            let quantity_limit = decimal(&offer, tx, "quantity_limit").await?;
            if offline && (uses_limit > 0 || quantity_limit > Decimal::ZERO) {
                continue;
            }
            let rule_id = offer.int()?;
            let target = string(&offer, tx, "scope").await?;
            let mut product_ids = match target.as_str() {
                "all" => Vec::new(),
                "products" => offer.related(tx, "product_ids").await?.ids(),
                "tag" => offer
                    .related(tx, "tag_id")
                    .await?
                    .related(tx, "product_ids")
                    .await?
                    .ids(),
                "category" => {
                    let category = real(offer.cell(tx, "category_id").await?)?;
                    let domain = Domain::condition("categ_id", Operator::ChildOf, category)?;
                    env.records("product.product")?
                        .search_with(tx, &domain, &SearchOptions::new().limit(100_001))
                        .await?
                        .ids()
                }
                _ => return Err(Error::invariant("Unknown promotion product scope.")),
            };
            if product_ids.len() > 100_000 {
                return Err(Error::validation(
                    "Narrow the promotion product scope to at most 100,000 variants.",
                ));
            }
            product_ids.sort_unstable();
            product_ids.dedup();
            let balance = env
                .records("promotion.balance")?
                .search(tx, &eq("rule_id", rule_id)?)
                .await?;
            balance.ensure_one()?;
            let uses = integer(&balance, tx, "uses").await?;
            let quantity_used = decimal(&balance, tx, "used_qty").await?;
            let mut row = json!({
                "id": rule_id,
                "campaign_id": campaign.int()?,
                "name": string(&offer, tx, "name").await?,
                "schema": 1, "company_id": company, "currency_id": currency,
                "rule_revision": revision(&offer, tx).await?, "campaign_revision": parent_version,
                "campaign_from": campaign_from, "campaign_to": campaign_to,
                "offer_from": date_field(&offer, tx, "date_from").await?,
                "offer_to": date_field(&offer, tx, "date_to").await?,
                "campaign_stores": stores, "offer_stores": offer_stores,
                "scope": target,
                "kind": string(&offer, tx, "kind").await?,
                "sequence": integer(&offer, tx, "sequence").await?,
                "stack": offer.cell(tx, "stackable").await? == Cell::Bool(true),
                "products": product_ids,
                "any_product": target == "all",
                "code": string(&offer, tx, "code").await?,
                "member_only": offer.cell(tx, "member_only").await? == Cell::Bool(true),
                "methods": codes(&string(&offer, tx, "payment_codes").await?)?,
                "gift_id": match offer.cell(tx, "gift_product_id").await? {
                    Cell::Id(id) => Some(id), _ => None
                },
                "uses_limit": uses_limit, "quantity_limit": engine::s(quantity_limit)
            });
            for field in [
                "min_qty",
                "minimum",
                "fixed",
                "percent",
                "max_discount",
                "gift_qty",
            ] {
                row[field] = json!(engine::s(decimal(&offer, tx, field).await?));
            }
            rules.push(json!({
                "version": engine::version(&row), "definition": row,
                "uses": uses, "quantity_used": engine::s(quantity_used)
            }));
        }
    }
    Ok(json!({
        "schema": 1, "company_id": company, "store_code": store, "currency_id": currency,
        "date": at.to_string(), "rounding": engine::s(rounding), "offline": offline, "rules": rules,
    }))
}
fn evaluate_snapshot(snapshot: &Json, cart: &Cart) -> Result<Quote> {
    if snapshot["schema"] != 1
        || snapshot["company_id"] != cart.company_id
        || snapshot["store_code"] != cart.store_code
        || snapshot["date"] != cart.date.to_string()
        || snapshot["currency_id"] != cart.currency_id
        || snapshot["rounding"] != engine::s(cart.rounding)
        || snapshot["offline"] != cart.offline
    {
        return Err(Error::validation(
            "The promotion catalogue does not match this company, store, date, currency or mode.",
        ));
    }
    let rules = snapshot["rules"]
        .as_array()
        .ok_or_else(|| Error::validation("Invalid promotion catalogue."))?
        .iter()
        .map(Rule::from_snapshot)
        .collect::<Result<Vec<_>>>()?;
    engine::evaluate(cart, rules)
}
async fn quote(
    env: &Env,
    tx: &mut Transaction,
    cart: &Cart,
    snapshot: Option<&str>,
) -> Result<Quote> {
    let definitions = match snapshot {
        Some(text) => {
            if !cart.offline {
                return Err(Error::validation(
                    "Stored catalogues are only for offline sales.",
                ));
            }
            authorize(env, tx, cart.company_id, cart.currency_id).await?;
            erp_sdk::serde_json::from_str(text)
                .map_err(|_| Error::validation("Invalid offline promotion catalogue."))?
        }
        None => {
            if cart.offline {
                return Err(Error::validation(
                    "An offline sale requires its original catalogue.",
                ));
            }
            offers(
                env,
                tx,
                cart.company_id,
                &cart.store_code,
                cart.currency_id,
                cart.date,
                false,
            )
            .await?
        }
    };
    evaluate_snapshot(&definitions, cart)
}
async fn adjust(
    env: &Env,
    tx: &mut Transaction,
    rule: i64,
    delta: i32,
    units: Decimal,
) -> Result<()> {
    let balances = env.records("promotion.balance")?;
    let row = balances.search(tx, &eq("rule_id", rule)?).await?;
    row.ensure_one()?;
    row.lock_for_update(tx, true).await?;
    let uses = integer(&row, tx, "uses").await?;
    let qty = decimal(&row, tx, "used_qty").await?;
    let qty = qty
        .checked_add(units)
        .ok_or_else(|| Error::validation("Promotion unit counter overflow."))?;
    let uses = uses
        .checked_add(delta)
        .ok_or_else(|| Error::validation("Promotion usage counter overflow."))?;
    let vals = RawVals::new()
        .set_cell("uses", Cell::Int(uses))
        .set_cell("used_qty", Cell::Decimal(qty));
    row.write(tx, vals).await?;
    Ok(())
}
fn receipt_domain(company: i64, key: &str) -> Result<Domain> {
    Ok(eq("company_id", company)?
        & Domain::condition("receipt_key", Operator::Eq, engine::bounded(key, 160)?)?)
}
/// An unlimited offline offer may have changed since the catalogue was issued. The receipt
/// always records the definition it priced against, shared with receipts using the same version.
/// The caller holds the rule's balance lock before checking/inserting its version.
async fn freeze_definition(
    env: &Env,
    tx: &mut Transaction,
    application: &engine::Application,
) -> Result<i64> {
    let version = engine::text(&application.detail, "version")?;
    let definitions = env.records("promotion.definition")?;
    let existing = definitions
        .search(
            tx,
            &(eq("rule_id", application.rule_id)?
                & Domain::condition("version", Operator::Eq, version)?),
        )
        .await?;
    if !existing.is_empty() {
        return existing.int();
    }
    definitions
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("rule_id", Cell::Id(application.rule_id))
                    .set_cell("version", Cell::Str(version.into()))
                    .set_cell(
                        "document",
                        Cell::Str(application.definition.to_string().into()),
                    ),
            ],
        )
        .await?
        .int()
}
async fn consume(
    env: &Env,
    tx: &mut Transaction,
    key: &str,
    request: &str,
    snapshot: Option<&str>,
) -> Result<String> {
    let cart = Cart::parse(request)?;
    authorize(env, tx, cart.company_id, cart.currency_id).await?;
    let trusted = privileged(env);
    let receipts = trusted.records("promotion.receipt")?;
    let prior = receipts
        .search(tx, &receipt_domain(cart.company_id, key)?)
        .await?;
    if !prior.is_empty() {
        if string(&prior, tx, "request").await? != request
            || prior.cell(tx, "reversed").await? == Cell::Bool(true)
        {
            return Err(Error::validation(
                "The promotion receipt reference was already used or reversed.",
            ));
        }
        return string(&prior, tx, "result").await;
    }
    let mut quote = quote(env, tx, &cart, snapshot).await?;
    let result = quote.json().to_string();
    let receipt = receipts
        .create(
            tx,
            vec![
                RawVals::new()
                    .set_cell("receipt_key", Cell::Str(key.into()))
                    .set_cell("company_id", Cell::Id(cart.company_id))
                    .set_cell("request", Cell::Str(request.into()))
                    .set_cell("result", Cell::Str(result.as_str().into())),
            ],
        )
        .await?
        .int()?;
    // Stable lock order for simultaneous receipts with overlapping campaigns.
    quote.applications.sort_by_key(|a| a.rule_id);
    for a in quote.applications {
        adjust(&trusted, tx, a.rule_id, 1, a.qty).await?;
        let definition = freeze_definition(&trusted, tx, &a).await?;
        trusted
            .records("promotion.usage")?
            .create(
                tx,
                vec![
                    RawVals::new()
                        .set_cell("receipt_id", Cell::Id(receipt))
                        .set_cell("rule_id", Cell::Id(a.rule_id))
                        .set_cell("definition_id", Cell::Id(definition))
                        .set_cell(
                            "allocations",
                            Cell::Str(a.detail["allocations"].to_string().into()),
                        )
                        .set_cell("qty", Cell::Decimal(a.qty))
                        .set_cell("discount", Cell::Decimal(a.discount))
                        .set_cell("date", Cell::Date(cart.date))
                        .set_cell("store_code", Cell::Str(cart.store_code.as_str().into())),
                ],
            )
            .await?;
    }
    Ok(result)
}
#[methods(Campaign, addon = "promotion")]
impl Campaign {
    #[method(override)]
    async fn write(
        this: &RecordSet<Campaign>,
        tx: &mut Transaction,
        values: RawVals,
        sup: Super,
    ) -> Result<()> {
        if let Some(company) = values.get("company_id") {
            for campaign in this.as_records().iter() {
                if campaign.cell(tx, "company_id").await? != *company {
                    return Err(Error::validation(
                        "Create a new campaign to use another company.",
                    ));
                }
            }
        }
        sup.call(tx, this.as_records(), (values,)).await
    }
    #[constrains("store_codes")]
    async fn _check_codes(this: &RecordSet<Campaign>, tx: &mut Transaction) -> Result<()> {
        for c in this.as_records().iter() {
            codes(&string(&c, tx, "store_codes").await?)?;
        }
        Ok(())
    }
    #[method]
    async fn _quote_v1(
        this: &RecordSet<Campaign>,
        tx: &mut Transaction,
        cart: String,
    ) -> Result<String> {
        Ok(quote(this.env(), tx, &Cart::parse(&cart)?, None)
            .await?
            .json()
            .to_string())
    }
    #[method]
    async fn _consume_v1(
        this: &RecordSet<Campaign>,
        tx: &mut Transaction,
        receipt_key: String,
        cart: String,
    ) -> Result<String> {
        consume(this.env(), tx, &receipt_key, &cart, None).await
    }
    #[method]
    async fn _snapshot_v1(
        this: &RecordSet<Campaign>,
        tx: &mut Transaction,
        company_id: i64,
        store_code: String,
        currency_id: i64,
        date: String,
    ) -> Result<String> {
        Ok(offers(
            this.env(),
            tx,
            company_id,
            &store_code,
            currency_id,
            engine::date(&date)?,
            true,
        )
        .await?
        .to_string())
    }
    #[method]
    async fn _quote_snapshot_v1(
        this: &RecordSet<Campaign>,
        tx: &mut Transaction,
        snapshot: String,
        cart: String,
    ) -> Result<String> {
        Ok(quote(this.env(), tx, &Cart::parse(&cart)?, Some(&snapshot))
            .await?
            .json()
            .to_string())
    }
    #[method]
    async fn _consume_snapshot_v1(
        this: &RecordSet<Campaign>,
        tx: &mut Transaction,
        receipt_key: String,
        snapshot: String,
        cart: String,
    ) -> Result<String> {
        consume(this.env(), tx, &receipt_key, &cart, Some(&snapshot)).await
    }
    #[method]
    async fn _reverse_v1(
        this: &RecordSet<Campaign>,
        tx: &mut Transaction,
        receipt_key: String,
        company_id: i64,
    ) -> Result<()> {
        if this.env().company_id()? != Some(company_id) {
            return Err(Error::access("Select the receipt's company."));
        }
        if !this.env().su()
            && !tx
                .has_group(this.env(), "promotion.group_promotion_user")
                .await?
        {
            return Err(Error::access("Promotion pricing access is required."));
        }
        let env = privileged(this.env());
        let r = env
            .records("promotion.receipt")?
            .search(tx, &receipt_domain(company_id, &receipt_key)?)
            .await?;
        r.ensure_one()?;
        r.lock_for_update(tx, true).await?;
        if r.cell(tx, "reversed").await? == Cell::Bool(true) {
            return Ok(());
        }
        let usage = env
            .records("promotion.usage")?
            .search_with(
                tx,
                &eq("receipt_id", r.int()?)?,
                &SearchOptions::new().order("rule_id, id"),
            )
            .await?;
        for u in usage.iter() {
            let rule = real(u.cell(tx, "rule_id").await?)?;
            let units = decimal(&u, tx, "qty").await?;
            adjust(&env, tx, rule, -1, -units).await?;
        }
        r.write(tx, RawVals::new().set_cell("reversed", Cell::Bool(true)))
            .await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test assertions")]
    use super::*;

    #[test]
    fn campaign_and_offer_store_restrictions_intersect() {
        let campaign = codes("JKT, BDG").unwrap();
        let offer = codes("BDG, SBY").unwrap();
        for (store, eligible) in [("BDG", true), ("JKT", false), ("SBY", false)] {
            assert_eq!(
                covers_store(&campaign, store) && covers_store(&offer, store),
                eligible
            );
        }
        assert!(covers_store(&[], "JKT"));
    }

    #[test]
    fn a_terminal_catalogue_cannot_be_replayed_in_another_scope() {
        let cart = Cart::parse(&json!({"company_id":1,"store_code":"MAIN","currency_id":1,"date":"2026-11-29","rounding":"1","member":false,"offline":true,"lines":[{"key":"item","product_id":1,"qty":"1","unit_price":"10"}],"payments":[]}).to_string()).unwrap();
        let catalogue = json!({"schema":1,"company_id":1,"store_code":"MAIN","currency_id":1,"date":"2026-11-29","rounding":"1","offline":true,"rules":[]});
        assert_eq!(
            evaluate_snapshot(&catalogue, &cart).unwrap().total,
            10.into()
        );
        for (field, value) in [
            ("company_id", json!(2)),
            ("store_code", json!("OTHER")),
            ("date", json!("2026-11-30")),
            ("currency_id", json!(2)),
            ("rounding", json!("0.01")),
            ("offline", json!(false)),
        ] {
            let mut other = catalogue.clone();
            other[field] = value;
            assert!(
                evaluate_snapshot(&other, &cart).is_err(),
                "wrong scope for {field}"
            );
        }
    }
}
