// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::wire::*;
use erp_sdk::prelude::*;
use erp_sdk::{
    Operation,
    serde_json::{Value as J, json},
};
use std::collections::{BTreeMap, BTreeSet};

fn ids(c: Cell) -> Result<Vec<i64>> {
    match c {
        Cell::Ids(v) => Ok(v.iter().map(|id| id.get()).collect()),
        _ => Err(invalid("Invalid register catalog membership.")),
    }
}
pub(crate) async fn method(env: &Env, tx: &mut Transaction, cfg: i64, id: i64) -> Result<Records> {
    let m = env.records("pos.payment.method")?.browse([id])?;
    m.check_access(tx, Operation::Read).await?;
    if m.cell(tx, "config_id").await? != Cell::Id(cfg)
        || m.cell(tx, "active").await? != Cell::Bool(true)
    {
        return Err(invalid("Payment method unavailable on this register."));
    }
    Ok(m)
}
async fn store_code(cfg: &Records, tx: &mut Transaction) -> Result<String> {
    match cfg.cell(tx, "store_code").await? {
        Cell::Str(code) if !code.is_empty() => Ok(code.to_string()),
        Cell::Null | Cell::Str(_) => text(cfg.cell(tx, "code").await?),
        _ => Err(invalid("Invalid register store code.")),
    }
}
async fn item(config: &Records, tx: &mut Transaction, pid: i64) -> Result<J> {
    let env = config.env();
    let p = env.records("product.product")?.browse([pid])?;
    p.check_access(tx, Operation::Read).await?;
    if p.cell(tx, "active").await? != Cell::Bool(true) {
        return Err(invalid("This product is unavailable for sale."));
    }
    let taxes = ids(p.sudo(true).cell(tx, "taxes_id").await?)?;
    let company = relation(config.cell(tx, "company_id").await?)?;
    let tax_records = env.sudo(true).records("account.tax")?.browse(taxes)?;
    let mut admitted = Vec::new();
    for t in tax_records.iter() {
        if t.cell(tx, "company_id").await? == Cell::Id(company) {
            admitted.push(t.int()?)
        }
    }
    let snap: String = env
        .sudo(true)
        .records("account.tax")?
        .browse(admitted.clone())?
        .call(tx, "_snapshot_sale_taxes_v1", ())
        .await?;
    let template = relation(p.cell(tx, "product_tmpl_id").await?)?;
    let sup = env
        .sudo(true)
        .records("product.supplierinfo")?
        .search_with(
            tx,
            &(Domain::condition("product_tmpl_id", Operator::Eq, template)?
                & (Domain::condition("company_id", Operator::Eq, company)?
                    | Domain::condition("company_id", Operator::Eq, false)?)
                & (Domain::condition("product_id", Operator::Eq, pid)?
                    | Domain::condition("product_id", Operator::Eq, false)?)),
            &erp_sdk::SearchOptions::new().limit(1),
        )
        .await?;
    let supplier = if sup.is_empty() {
        None
    } else {
        Some(relation(sup.cell(tx, "partner_id").await?)?)
    };
    Ok(
        json!({"income_account_id":relation(config.cell(tx,"income_account_id").await?)?,"product_id":pid,"name":text(p.cell(tx,"display_name").await?)?,"uom_id":relation(p.cell(tx,"uom_id").await?)?,"storable":p.cell(tx,"is_storable").await?==Cell::Bool(true),"supplier_id":supplier,"tax_ids":admitted,"taxes":snap,"barcode":match p.cell(tx,"barcode").await?{Cell::Str(v)=>Some(v.to_string()),_=>None}}),
    )
}
async fn price(
    list: &Records,
    tx: &mut Transaction,
    pid: i64,
    qty: Decimal,
    at: DateTime,
) -> Result<Decimal> {
    let n: Decimal = list
        .sudo(true)
        .call(tx, "_unit_price_at", (pid, qty, at))
        .await?;
    if n < Decimal::ZERO || n > Decimal::from(1_000_000_000_000i64) {
        return Err(invalid("The retail price is out of range."));
    }
    Ok(n)
}
fn optional_min_quantity(cell: Cell) -> Result<Decimal> {
    match cell {
        Cell::Null => Ok(Decimal::ZERO),
        other => amount(other),
    }
}

async fn tiers(list: &Records, tx: &mut Transaction) -> Result<BTreeSet<Decimal>> {
    let mut breaks = BTreeSet::from([Decimal::ZERO]);
    let mut visited = BTreeSet::new();
    let mut next = vec![list.int()?];
    while let Some(id) = next.pop() {
        if !visited.insert(id) {
            continue;
        }
        if visited.len() > 64 {
            return Err(invalid("The offline pricelist chain exceeds 64 lists."));
        }
        let rules = list
            .env()
            .sudo(true)
            .records("product.pricelist.item")?
            .search(tx, &Domain::condition("pricelist_id", Operator::Eq, id)?)
            .await?;
        for r in rules.iter() {
            let q = optional_min_quantity(r.cell(tx, "min_quantity").await?)?;
            if q > Decimal::ZERO {
                breaks.insert(q);
            }
            if let Cell::Id(n) = r.cell(tx, "base_pricelist_id").await? {
                next.push(n)
            }
        }
    }
    if breaks.len() > 128 {
        return Err(invalid(
            "Reduce the number of quantity tiers to issue an offline register catalog.",
        ));
    }
    Ok(breaks)
}
pub(crate) async fn catalog(s: &Records, tx: &mut Transaction, previous: Option<i64>) -> Result<J> {
    let cfg = s.related(tx, "config_id").await?;
    let env = s.env();
    let company = relation(s.cell(tx, "company_id").await?)?;
    let currency = relation(s.cell(tx, "currency_id").await?)?;
    let date = crate::operations::business_date(s, tx).await?;
    let list = cfg.related(tx, "pricelist_id").await?;
    let at = tx.now().unwrap_or_else(DateTime::now);
    let breaks = tiers(&list, tx).await?;
    let mut items = serde_map();
    let prior = match previous {
        Some(id) => Some(stored_catalog(s, tx, id).await?),
        None => None,
    };
    let mut visible = Vec::new();
    let pids = ids(cfg.cell(tx, "product_ids").await?)?;
    if pids.is_empty() || pids.len().saturating_mul(breaks.len()) > 20000 {
        return Err(invalid(
            "Configure a nonempty register assortment of at most 20,000 product/price tiers per catalog.",
        ));
    }
    for pid in pids {
        let mut i = item(&cfg, tx, pid).await?;
        let mut prices = Vec::new();
        for &min in &breaks {
            let n = price(&list, tx, pid, min.max(Decimal::new(1, 12)), at).await?;
            prices.push(json!({"min":min.to_string(),"unit":n.to_string()}));
        }
        i["prices"] = J::Array(prices);
        if prior
            .as_ref()
            .is_none_or(|old| old["items"][pid.to_string()] != i)
        {
            visible.push(public_catalog_item(&i)?);
        }
        items.insert(pid.to_string(), i);
    }
    let store = store_code(&cfg, tx).await?;
    let promo: String = env
        .records("promotion.campaign")?
        .call(
            tx,
            "_snapshot_v1",
            (company, store.clone(), currency, date.to_string()),
        )
        .await?;
    let promotion: J =
        erp_sdk::serde_json::from_str(&promo).map_err(|_| invalid("Invalid promotion catalog."))?;
    // Freeze gifts independently of the merchandise assortment. They may be kitchen or
    // stock items with no selling price; a cashier cannot add one as a purchased item.
    let mut gift_items = serde_map();
    let mut gift_products = Vec::new();
    for gift_id in reward_products(&promotion)? {
        if items.contains_key(&gift_id.to_string()) {
            continue;
        }
        let gift = item(&cfg, tx, gift_id).await?;
        gift_products.push(public_catalog_item(&gift)?);
        gift_items.insert(gift_id.to_string(), gift);
    }
    let rounding = amount(
        s.related(tx, "currency_id")
            .await?
            .cell(tx, "rounding")
            .await?,
    )?;
    let mut methods = Vec::new();
    for m in cfg.related(tx, "payment_method_ids").await?.iter() {
        if m.cell(tx, "active").await? == Cell::Bool(true) {
            methods.push(json!({"id":m.int()?,"code":text(m.cell(tx,"code").await?)?,"name":text(m.cell(tx,"name").await?)?,"kind":text(m.cell(tx,"kind").await?)?}));
        }
    }
    let doc = json!({"items":items,"gift_items":gift_items,"payment_methods":methods,"promotion":promo,"date":date.to_string(),"store":store,"rounding":rounding.to_string()});
    let version = if let (Some(id), Some(old)) = (previous, prior.as_ref())
        && old == &doc
    {
        id
    } else {
        env.sudo(true)
            .records("pos.catalog")?
            .create(
                tx,
                vec![
                    RawVals::new()
                        .set_cell("name", Cell::Str(format!("{store} {at}").into()))
                        .set_cell("session_id", Cell::Id(s.int()?))
                        .set_cell("business_date", Cell::Date(date))
                        .set_cell("document", Cell::Str(doc.to_string().into())),
                ],
            )
            .await?
            .int()?
    };
    let removed = match &prior {
        Some(old) => old["items"]
            .as_object()
            .ok_or_else(|| invalid("Invalid previous catalog."))?
            .iter()
            .filter(|(k, _)| !items.contains_key(*k))
            .map(|(_, i)| id(&i["product_id"]))
            .collect::<Result<Vec<_>>>()?,
        None => Vec::new(),
    };
    Ok(
        json!({"version":1,"catalog_id":version,"previous_id":previous,"business_date":date.to_string(),"currency_id":currency,"rounding":rounding.to_string(),"products":visible,"gift_products":gift_products,"removed_product_ids":removed,"payment_methods":methods,"promotion":promotion}),
    )
}
async fn stored_catalog(s: &Records, tx: &mut Transaction, id: i64) -> Result<J> {
    let ver = s.env().records("pos.catalog")?.browse([id])?;
    ver.check_access(tx, Operation::Read).await?;
    if ver.cell(tx, "session_id").await? != Cell::Id(s.int()?) {
        return Err(invalid("The catalog belongs to another shift."));
    }
    let raw = text(ver.sudo(true).cell(tx, "document").await?)?;
    erp_sdk::serde_json::from_str(&raw).map_err(|_| invalid("Invalid stored catalog."))
}

/// Unrestricted pricing rules may reference the same gift across several campaigns.
fn reward_products(promotion: &J) -> Result<BTreeSet<i64>> {
    let mut gifts = BTreeSet::new();
    let rules = promotion["rules"]
        .as_array()
        .ok_or_else(|| invalid("Missing promotion rules."))?;
    for rule in rules {
        let definition = &rule["definition"];
        match definition["kind"].as_str() {
            Some("buy" | "spend") => {
                gifts.insert(id(&definition["gift_id"])?);
            }
            Some("fixed" | "percent" | "payment" | "member") => {}
            _ => return Err(invalid("Invalid catalog promotion type.")),
        }
    }
    if gifts.len() > 20_000 {
        return Err(invalid(
            "A register catalog supports at most 20,000 distinct gift products.",
        ));
    }
    Ok(gifts)
}

fn public_catalog_item(item: &J) -> Result<J> {
    let mut visible = public_line(item)?;
    let taxes: J = erp_sdk::serde_json::from_str(
        item["taxes"]
            .as_str()
            .ok_or_else(|| invalid("Missing catalog taxes."))?,
    )
    .map_err(|_| invalid("Invalid catalog taxes."))?;
    let mut public = Vec::new();
    for tax in taxes
        .as_array()
        .ok_or_else(|| invalid("Invalid catalog tax definitions."))?
    {
        let mut data = serde_map();
        for field in [
            "id", "seq", "kind", "rate", "included", "affects", "affected",
        ] {
            let value = tax
                .get(field)
                .ok_or_else(|| invalid("Missing tax calculation field."))?;
            data.insert(field.to_owned(), value.clone());
        }
        let parts = tax["parts"]
            .as_array()
            .filter(|rows| !rows.is_empty())
            .ok_or_else(|| invalid("Missing catalog tax distribution."))?;
        let mut factors = Vec::with_capacity(parts.len());
        for part in parts {
            let factor = part
                .get(1)
                .ok_or_else(|| invalid("Missing catalog tax factor."))?;
            decimal(factor)?;
            factors.push(factor.clone());
        }
        data.insert("factors".to_owned(), J::Array(factors));
        public.push(J::Object(data));
    }
    visible["taxes"] = J::Array(public);
    Ok(visible)
}

enum CatalogLine {
    Purchased,
    Awarded,
}

fn frozen_item(catalog: &J, pid: i64, purpose: CatalogLine) -> Result<&J> {
    let key = pid.to_string();
    if let Some(item) = catalog["items"].get(&key) {
        return Ok(item);
    }
    match purpose {
        CatalogLine::Purchased => Err(invalid("Product missing from the issued catalog.")),
        CatalogLine::Awarded => catalog["gift_items"]
            .get(&key)
            .ok_or_else(|| invalid("Gift is missing from the issued catalog.")),
    }
}

fn public_line(line: &J) -> Result<J> {
    let mut visible = line
        .as_object()
        .ok_or_else(|| invalid("Invalid priced receipt line."))?
        .clone();
    for key in [
        "entries",
        "taxes",
        "income_account_id",
        "supplier_id",
        "taxable_unit",
    ] {
        visible.remove(key);
    }
    Ok(J::Object(visible))
}
pub(crate) fn public_quote(mut quote: J) -> Result<J> {
    let rows = array(&quote["lines"], 512)?
        .iter()
        .map(public_line)
        .collect::<Result<Vec<_>>>()?;
    quote["lines"] = J::Array(rows);
    Ok(quote)
}
fn serde_map() -> erp_sdk::serde_json::Map<String, J> {
    erp_sdk::serde_json::Map::new()
}
fn frozen_unit(i: &J, q: Decimal) -> Result<Decimal> {
    for tier in i["prices"]
        .as_array()
        .ok_or_else(|| invalid("Missing frozen prices."))?
        .iter()
        .rev()
    {
        if decimal(&tier["min"])? <= q {
            return decimal(&tier["unit"]);
        }
    }
    Err(invalid(
        "There is no catalog price for this product and quantity.",
    ))
}
// Offline and delayed receipts retain the business day recorded when their catalog was issued.
fn catalog_business_date(snapshot: Option<&J>) -> Result<Option<Date>> {
    snapshot
        .map(|catalog| {
            catalog["date"]
                .as_str()
                .and_then(Date::parse_odoo)
                .ok_or_else(|| invalid("Missing or invalid catalog date."))
        })
        .transpose()
}

pub(crate) async fn quote(
    s: &Records,
    tx: &mut Transaction,
    j: &J,
    receipt: Option<&str>,
) -> Result<J> {
    let cfg = s.related(tx, "config_id").await?;
    let env = s.env();
    let company = relation(s.cell(tx, "company_id").await?)?;
    let currency = relation(s.cell(tx, "currency_id").await?)?;
    let mut partner = optional_id(&j["partner_id"])?;
    if let Some(id) = partner {
        env.records("res.partner")?
            .browse([id])?
            .check_access(tx, Operation::Read)
            .await?;
    }
    let member = optional_id(&j["member_id"])?;
    if let Some(id) = member {
        let card = env.records("membership.card")?.browse([id])?;
        if card.cell(tx, "program_id").await? != cfg.cell(tx, "membership_program_id").await? {
            return Err(invalid("Use a member card from this register’s program."));
        }
        let owner: i64 = card.call(tx, "_pos_validate_v1", (currency,)).await?;
        if partner.is_some_and(|p| p != owner) {
            return Err(invalid("The member card belongs to another customer."));
        }
        partner = Some(owner);
    }
    if j["invoice"] == true && partner.is_none() {
        return Err(invalid("Choose a customer to request an invoice."));
    }
    let mut pays = Vec::new();
    for p in array(&j["payments"], 16)? {
        let m = method(env, tx, cfg.int()?, id(&p["method_id"])?).await?;
        let voucher = m.cell(tx, "kind").await? == Cell::Str("voucher".into());
        if let Some(vid) = optional_id(&p["voucher_id"])? {
            let v = env.records("membership.voucher")?.browse([vid])?;
            if v.cell(tx, "program_id").await? != cfg.cell(tx, "membership_program_id").await? {
                return Err(invalid("Use a voucher from this register’s program."));
            }
        }
        if voucher != p["voucher_id"].is_i64() || voucher && !p["reservation"].is_string() {
            return Err(invalid(
                "Voucher payments require a voucher and an online reservation.",
            ));
        }
        if voucher && !j["catalog_id"].is_null() {
            return Err(invalid("Redeem vouchers online."));
        }
        pays.push(json!({"method":text(m.cell(tx,"code").await?)?,"amount":p["amount"]}));
    }
    let offline = optional_id(&j["catalog_id"])?;
    let snapshot = if let Some(id) = offline {
        let frozen = stored_catalog(s, tx, id).await?;
        for p in array(&j["payments"], 16)? {
            if !frozen["payment_methods"]
                .as_array()
                .ok_or_else(|| invalid("Invalid frozen tender list."))?
                .iter()
                .any(|m| m["id"] == p["method_id"])
            {
                return Err(invalid("Tender missing from the issued catalog."));
            }
        }
        Some(frozen)
    } else {
        None
    };
    let date = match catalog_business_date(snapshot.as_ref())? {
        Some(issued) => issued,
        None => crate::operations::business_date(s, tx).await?,
    }
    .to_string();
    let rounding = if let Some(v) = &snapshot {
        decimal(&v["rounding"])?
    } else {
        amount(
            s.related(tx, "currency_id")
                .await?
                .cell(tx, "rounding")
                .await?,
        )?
    };
    let assortment: BTreeSet<_> = ids(cfg.cell(tx, "product_ids").await?)?
        .into_iter()
        .collect();
    let list = cfg.related(tx, "pricelist_id").await?;
    let mut info = BTreeMap::new();
    let mut inputs = Vec::new();
    let at = tx.now().unwrap_or_else(DateTime::now);
    for l in array(&j["lines"], 256)? {
        let pid = id(&l["product_id"])?;
        let q = positive(&l["qty"])?;
        let (i, unit) = if let Some(v) = &snapshot {
            let i = frozen_item(v, pid, CatalogLine::Purchased)?;
            (i.clone(), frozen_unit(i, q)?)
        } else {
            if !assortment.contains(&pid) {
                return Err(invalid("Product not included in the register assortment."));
            }
            (
                item(&cfg, tx, pid).await?,
                price(&list, tx, pid, q, at).await?,
            )
        };
        info.insert(pid, i);
        inputs.push(json!({"key":l["key"],"product_id":pid,"qty":q.to_string(),"unit_price":unit.to_string()}));
    }
    let store = match &snapshot {
        Some(v) => v["store"]
            .as_str()
            .ok_or_else(|| invalid("Missing frozen store."))?
            .to_owned(),
        None => store_code(&cfg, tx).await?,
    };
    let cart = json!({"company_id":company,"store_code":store,"date":date,"currency_id":currency,"rounding":rounding.to_string(),"member":member.is_some(),"offline":offline.is_some(),"code":j["code"],"lines":inputs,"payments":pays});
    let promos = env.records("promotion.campaign")?;
    let raw: String = match (receipt, snapshot.as_ref()) {
        (None, None) => promos.call(tx, "_quote_v1", (cart.to_string(),)).await?,
        (Some(key), None) => {
            promos
                .call(tx, "_consume_v1", (key.to_owned(), cart.to_string()))
                .await?
        }
        (key, Some(v)) => {
            let p = v["promotion"]
                .as_str()
                .ok_or_else(|| invalid("No frozen promotions."))?
                .to_owned();
            match key {
                None => {
                    promos
                        .call(tx, "_quote_snapshot_v1", (p, cart.to_string()))
                        .await?
                }
                Some(k) => {
                    promos
                        .call(
                            tx,
                            "_consume_snapshot_v1",
                            (k.to_owned(), p, cart.to_string()),
                        )
                        .await?
                }
            }
        }
    };
    let promo: J =
        erp_sdk::serde_json::from_str(&raw).map_err(|_| invalid("Invalid promotion quote."))?;
    let mut lines = Vec::new();
    let mut total = Decimal::ZERO;
    let mut tax = Decimal::ZERO;
    let mut discount = Decimal::ZERO;
    let quoted = array(&promo["lines"], 256)?;
    if quoted.len() != inputs.len() {
        return Err(invalid(
            "The promotion quote must cover every cart line exactly once.",
        ));
    }
    for (l, src) in quoted.iter().zip(&inputs) {
        if l["key"] != src["key"] || l["product_id"] != src["product_id"] {
            return Err(invalid("The quoted line does not match the cart."));
        }
        let pid = id(&l["product_id"])?;
        let q = positive(&src["qty"])?;
        let unit = decimal(&src["unit_price"])?;
        let disc = decimal(&l["discount"])?;
        let i = info
            .get(&pid)
            .ok_or_else(|| invalid("Missing priced product."))?;
        let eff = decimal(&l["net"])?
            .checked_div(q)
            .ok_or_else(|| invalid("Invalid line quantity."))?;
        let amounts: String = env
            .records("account.tax")?
            .call(
                tx,
                "_amount_from_sale_snapshot_v1",
                (
                    i["taxes"]
                        .as_str()
                        .ok_or_else(|| invalid("Missing tax snapshot."))?
                        .to_owned(),
                    eff,
                    q,
                    rounding,
                ),
            )
            .await?;
        let a = json(&amounts)?;
        let mut row = i.clone();
        row["key"] = l["key"].clone();
        row["qty"] = src["qty"].clone();
        row["unit_price"] = json!(unit.to_string());
        row["taxable_unit"] = json!(eff.to_string());
        row["discount"] = json!(disc.to_string());
        row["is_gift"] = json!(false);
        for f in ["net", "tax", "total", "entries"] {
            row[f] = a[f].clone();
        }
        total = add(total, decimal(&row["total"])?)?;
        tax = add(tax, decimal(&row["tax"])?)?;
        discount = add(discount, disc)?;
        lines.push(row);
    }
    for (n, g) in array(&promo["gifts"], 256)?.iter().enumerate() {
        let pid = id(&g["product_id"])?;
        let mut i = if let Some(v) = &snapshot {
            frozen_item(v, pid, CatalogLine::Awarded)?.clone()
        } else {
            item(&cfg, tx, pid).await?
        };
        i["key"] = json!(format!("gift:{n}"));
        i["qty"] = g["qty"].clone();
        i["is_gift"] = json!(true);
        for f in [
            "unit_price",
            "taxable_unit",
            "net",
            "tax",
            "total",
            "discount",
        ] {
            i[f] = json!("0")
        }
        i["entries"] = json!([]);
        lines.push(i);
    }
    if let Some(expected) = j["expected_total"].as_str() {
        if expected.parse::<Decimal>().ok() != Some(total) {
            return Err(invalid("The receipt total differs from the quoted total."));
        }
    } else if offline.is_some() {
        return Err(invalid("Offline replay requires the original total."));
    }
    Ok(
        json!({"version":1,"business_date":date,"rounding":rounding.to_string(),"partner_id":partner,"lines":lines,"total":total.to_string(),"tax":tax.to_string(),"discount":discount.to_string(),"promotion":promo}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_sales_keep_the_issued_catalog_date_and_reject_a_missing_snapshot_date() -> Result<()> {
        assert_eq!(catalog_business_date(None)?, None);
        assert_eq!(
            catalog_business_date(Some(&json!({"date":"2026-11-28"})))?,
            Date::from_ymd(2026, 11, 28)
        );
        for invalid in [json!({}), json!({"date":"2026-02-30"})] {
            assert!(catalog_business_date(Some(&invalid)).is_err());
        }
        Ok(())
    }

    #[test]
    fn only_the_promotion_may_select_a_gift_outside_the_assortment() -> Result<()> {
        let catalog = json!({"items":{"1":{"product_id":1,"name":"Coffee"}},
            "gift_items":{"2":{"product_id":2,"name":"Original mug"}}});
        assert_eq!(
            frozen_item(&catalog, 2, CatalogLine::Awarded)?["name"],
            "Original mug"
        );
        assert!(frozen_item(&catalog, 2, CatalogLine::Purchased).is_err());
        assert!(frozen_item(&catalog, 9, CatalogLine::Awarded).is_err());
        assert_eq!(
            frozen_item(&catalog, 1, CatalogLine::Awarded)?["product_id"],
            1
        );
        let promos = json!({"rules":[{"definition":{"kind":"buy","gift_id":2}},{"definition":{"kind":"spend","gift_id":2}},{"definition":{"kind":"percent","gift_id":3}}]});
        assert_eq!(reward_products(&promos)?, BTreeSet::from([2]));
        assert!(reward_products(&json!({"rules":[{"definition":{"kind":"buy"}}]})).is_err());
        Ok(())
    }

    #[test]
    fn offline_tax_factors_keep_their_order_and_omit_ledger_identifiers() -> Result<()> {
        let taxes = json!([{"id":4,"seq":2,"kind":"percent","rate":"10","included":false,
            "affects":false,"affected":true,"parts":[[7,"66.67",23],[8,"33.33",24]],"private":"hidden"}]);
        let row = json!({"product_id":1,"supplier_id":42,"income_account_id":56,"taxes":taxes.to_string()});
        let public = public_catalog_item(&row)?;
        assert_eq!(
            public["taxes"][0],
            json!({"id":4,"seq":2,"kind":"percent","rate":"10","included":false,
            "affects":false,"affected":true,"factors":["66.67","33.33"]})
        );
        assert!(public.get("supplier_id").is_none() && public.get("income_account_id").is_none());
        let mut malformed = taxes;
        malformed[0]["parts"][0] = json!([7]);
        assert!(public_catalog_item(&json!({"taxes":malformed.to_string()})).is_err());
        Ok(())
    }

    #[test]
    fn unset_pricelist_min_quantity_defaults_to_zero() -> Result<()> {
        assert_eq!(optional_min_quantity(Cell::Null)?, Decimal::ZERO);
        assert_eq!(
            optional_min_quantity(Cell::Decimal(Decimal::from(3)))?,
            Decimal::from(3)
        );
        assert!(optional_min_quantity(Cell::Str("3".into())).is_err());
        Ok(())
    }
}
