// SPDX-License-Identifier: MIT OR Apache-2.0
//! Editable definitions and immutable use records have separate permissions.
use erp_sdk::prelude::*;

#[model(name="promotion.campaign",description="Promotion Campaign",company_access=direct(field="company_id",branch="exact",empty="deny"),
constraints=[("_valid_dates","CHECK (date_from IS NULL OR date_to IS NULL OR date_from <= date_to)","The campaign end must follow its start.")])]
pub struct Campaign {
    #[field(char, required = true, size = 160)]
    pub name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "res.company",
        required = true,
        ondelete = "restrict",
        index = true
    )]
    pub company_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "res.currency",
        related = "company_id.currency_id",
        store = true
    )]
    pub currency_id: Option<RecId>,
    #[field(text, string = "Description")]
    pub description: Option<Arc<str>>,
    #[field(
        char,
        size = 1024,
        string = "Store codes",
        help = "Separate store codes with commas. Leave empty for all company stores."
    )]
    pub store_codes: Option<Arc<str>>,
    #[field(date, string = "Starts on")]
    pub date_from: Option<Date>,
    #[field(date, string = "Ends on")]
    pub date_to: Option<Date>,
    #[field(boolean, default = true, string = "Enabled")]
    pub active: bool,
    #[field(
        one2many,
        comodel = "promotion.rule",
        inverse_name = "campaign_id",
        string = "Offers"
    )]
    pub rule_ids: Vec<RecId>,
}

#[model(name="promotion.product.tag",description="Promotion Product Tag",
company_access=direct(field="company_id",branch="exact",empty="deny"))]
pub struct Tag {
    #[field(char, required = true, size = 128)]
    pub name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "res.company",
        required = true,
        ondelete = "restrict",
        index = true
    )]
    pub company_id: Option<RecId>,
    #[field(
        many2many,
        comodel = "product.product",
        relation = "promotion_tag_product_rel",
        column1 = "tag_id",
        column2 = "product_id",
        check_company = true
    )]
    pub product_ids: Vec<RecId>,
}

#[model(name="promotion.rule",description="Promotion Offer",order="sequence, id",
company_access=direct(field="company_id",branch="exact",empty="deny",parent="campaign_id"),constraints=[
("_date_range","CHECK (date_from IS NULL OR date_to IS NULL OR date_from <= date_to)","The offer end must follow its start."),
("_positive","CHECK (min_qty>=0 AND minimum>=0 AND fixed>=0 AND percent BETWEEN 0 AND 100 AND max_discount>=0 AND uses_limit>=0 AND quantity_limit>=0 AND gift_qty>=0)","Promotion thresholds and limits must be nonnegative and the percentage must be at most 100."),
("_configured","CHECK ((kind='percent' AND percent>0 AND fixed=0) OR (kind='fixed' AND fixed>0 AND percent=0) OR (kind IN ('member','payment') AND ((percent>0 AND fixed=0) OR (fixed>0 AND percent=0))) OR (kind='buy' AND min_qty>0 AND gift_product_id IS NOT NULL AND gift_qty>0) OR (kind='spend' AND minimum>0 AND gift_product_id IS NOT NULL AND gift_qty>0))","Configure a discount or a gift and its qualifying threshold."),
("_payment_method","CHECK (kind!='payment' OR length(trim(payment_codes))>0 AND payment_codes IS NOT NULL)","A payment promotion needs an eligible method.")
])]
pub struct Offer {
    #[field(char, required = true, size = 160)]
    pub name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "promotion.campaign",
        index = true,
        required = true,
        ondelete = "restrict"
    )]
    pub campaign_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "res.company",
        related = "campaign_id.company_id",
        store = true
    )]
    pub company_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "res.currency",
        related = "campaign_id.currency_id",
        store = true
    )]
    pub currency_id: Option<RecId>,
    #[field(boolean, default = true)]
    pub active: bool,
    #[field(selection,selection=[("percent","Percentage discount"),("fixed","Fixed discount per unit"),("buy","Buy X, get Y"),("spend","Spend X, get Y"),("member","Member discount"),("payment","Payment method discount")],default="percent",required=true,string="Offer type")]
    pub kind: Option<Arc<str>>,
    #[field(selection,selection=[("products","Selected products"),("category","Product category"),("tag","Product tag"),("all","All products")],default="products",required=true,string="Qualifying products")]
    pub scope: Option<Arc<str>>,
    #[field(
        many2many,
        comodel = "product.product",
        relation = "promotion_rule_product_rel",
        column1 = "rule_id",
        column2 = "product_id",
        check_company = true
    )]
    pub product_ids: Vec<RecId>,
    #[field(many2one, comodel = "product.category", ondelete = "restrict")]
    pub category_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "promotion.product.tag",
        ondelete = "restrict",
        check_company = true
    )]
    pub tag_id: Option<RecId>,
    #[field(
        char,
        size = 1024,
        string = "Offer store codes",
        help = "Separate store codes with commas. Leave empty for all stores covered by the campaign."
    )]
    pub store_codes: Option<Arc<str>>,
    #[field(integer, default = 10, required = true)]
    pub sequence: i32,
    #[field(boolean, string = "Stack with other offers")]
    pub stackable: bool,
    #[field(boolean, string = "Member required")]
    pub member_only: bool,
    #[field(char, size = 128, string = "Promotion code")]
    pub code: Option<Arc<str>>,
    #[field(
        char,
        size = 1024,
        string = "Eligible payment method codes",
        help = "Separate codes with commas."
    )]
    pub payment_codes: Option<Arc<str>>,
    #[field(date, string = "Starts on")]
    pub date_from: Option<Date>,
    #[field(date, string = "Ends on")]
    pub date_to: Option<Date>,
    #[field(float,digits=(24,6),default=0.0,required=true,string="Minimum units")]
    pub min_qty: Decimal,
    #[field(float,digits=(24,6),default=0.0,required=true,string="Minimum spend")]
    pub minimum: Decimal,
    #[field(float,digits=(8,4),default=0.0,required=true,string="Discount %")]
    pub percent: Decimal,
    #[field(float,digits=(24,6),default=0.0,required=true,string="Fixed amount")]
    pub fixed: Decimal,
    #[field(float,digits=(24,6),default=0.0,required=true,string="Maximum discount")]
    pub max_discount: Decimal,
    #[field(
        many2one,
        comodel = "product.product",
        ondelete = "restrict",
        check_company = true,
        string = "Gift product"
    )]
    pub gift_product_id: Option<RecId>,
    #[field(float,digits=(24,6),default=1.0,required=true,string="Gift units")]
    pub gift_qty: Decimal,
    #[field(integer, default = 0, required = true, string = "Maximum redemptions")]
    pub uses_limit: i32,
    #[field(float,digits=(24,6),default=0.0,required=true,string="Maximum discounted or gift units")]
    pub quantity_limit: Decimal,
}
#[model(name="promotion.balance",description="Promotion Quota Usage",company_access=parent(edge="rule_id"),
constraints=[("_one","UNIQUE(rule_id)","An offer has one live quota balance."),("_nonnegative","CHECK (uses>=0 AND used_qty>=0)","Promotion usage cannot be negative.")])]
pub struct Balance {
    #[field(
        many2one,
        comodel = "promotion.rule",
        required = true,
        index = true,
        ondelete = "restrict"
    )]
    pub rule_id: Option<RecId>,
    #[field(integer, default = 0, required = true)]
    pub uses: i32,
    #[field(float,digits=(24,6),default=0.0,required=true)]
    pub used_qty: Decimal,
}
#[model(name="promotion.receipt",description="Priced Promotion Receipt",rec_name="receipt_key",company_access=direct(field="company_id",branch="exact",empty="deny"),
constraints=[("_key","UNIQUE(company_id,receipt_key)","A receipt can consume promotions only once.")])]
pub struct Receipt {
    #[field(char, size = 160, required = true, index = true)]
    pub receipt_key: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "res.company",
        required = true,
        ondelete = "restrict"
    )]
    pub company_id: Option<RecId>,
    #[field(text, required = true)]
    pub request: Option<Arc<str>>,
    #[field(text, required = true)]
    pub result: Option<Arc<str>>,
    #[field(boolean)]
    pub reversed: bool,
}
#[model(name="promotion.definition",description="Applied Promotion Definition",rec_name="version",
company_access=parent(edge="rule_id"),constraints=[("_identity","UNIQUE(rule_id,version)","This version already exists for the offer.")])]
pub struct Definition {
    #[field(
        many2one,
        comodel = "promotion.rule",
        required = true,
        ondelete = "restrict",
        index = true
    )]
    pub rule_id: Option<RecId>,
    #[field(char, required = true, size = 64, string = "Definition SHA-256")]
    pub version: Option<Arc<str>>,
    #[field(text, required = true, string = "Frozen definition")]
    pub document: Option<Arc<str>>,
}

#[model(name="promotion.usage",description="Promotion Redemption",rec_name="receipt_key",order="id desc",company_access=direct(field="company_id",branch="exact",empty="deny",parent="receipt_id"),
constraints=[("_one_rule","UNIQUE(receipt_id,rule_id)","Each offer has one allocation per receipt.")])]
pub struct Usage {
    #[field(
        many2one,
        comodel = "promotion.receipt",
        required = true,
        index = true,
        ondelete = "restrict"
    )]
    pub receipt_id: Option<RecId>,
    #[field(char, related = "receipt_id.receipt_key", store = true)]
    pub receipt_key: Option<Arc<str>>,
    #[field(boolean, related = "receipt_id.reversed", store = true)]
    pub reversed: bool,
    #[field(
        many2one,
        comodel = "promotion.rule",
        required = true,
        index = true,
        ondelete = "restrict"
    )]
    pub rule_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "res.company",
        related = "receipt_id.company_id",
        store = true
    )]
    pub company_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "res.currency",
        related = "company_id.currency_id",
        store = true
    )]
    pub currency_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "promotion.definition",
        required = true,
        ondelete = "restrict",
        index = true,
        string = "Applied definition"
    )]
    pub definition_id: Option<RecId>,
    #[field(
        char,
        related = "definition_id.version",
        store = true,
        string = "Definition SHA-256"
    )]
    pub version: Option<Arc<str>>,
    #[field(text, required = true, string = "Frozen line allocations")]
    pub allocations: Option<Arc<str>>,
    #[field(date, required = true)]
    pub date: Option<Date>,
    #[field(char, size = 96, required = true)]
    pub store_code: Option<Arc<str>>,
    #[field(float,digits=(24,6),required=true)]
    pub qty: Decimal,
    #[field(monetary, currency_field = "currency_id", required = true)]
    pub discount: Decimal,
}
