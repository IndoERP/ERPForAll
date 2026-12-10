// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use crate::tracking;
use erp_sdk::jobs::{
    EnqueueRequest, HandlerRef, JobKey, JobKindDecl, JobKindRequirement, OnDuplicate, StepArgs,
    StepOutcome, When,
};
use erp_sdk::{SearchOptions, TimestampTz, serde_json::json};

#[model(name="mailing.mailing",description="Email Campaign",inherit=[Attribution],order="id desc",
company_access=direct(field="company_id",branch="exact",empty="deny"),check_company_auto=true)]
pub struct Mailing {
    #[field(char, required)]
    pub name: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "res.company",
        required,
        ondelete = "restrict",
        index
    )]
    pub company_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "mailing.list",
        required,
        check_company,
        ondelete = "restrict"
    )]
    pub list_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "mail.document.template",
        required,
        ondelete = "restrict"
    )]
    pub template_id: Option<RecId>,
    #[field(char, string = "Recipient audience tag")]
    pub audience_tag: Option<Arc<str>>,
    #[field(
        many2one,
        comodel = "link.tracker",
        check_company,
        ondelete = "restrict",
        string = "Tracked link"
    )]
    pub tracked_link_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "crm.team",
        check_company,
        index,
        ondelete = "restrict",
        string = "Sales team"
    )]
    pub team_id: Option<RecId>,
    #[field(datetime)]
    pub scheduled_at: Option<DateTime>,
    #[field(selection,selection=[("draft","Draft"),("scheduled","Scheduled"),("queued","Queued")],required,default="draft",readonly)]
    pub state: Option<Arc<str>>,
    #[field(text, readonly, groups = ".")]
    pub frozen_subject: Option<Arc<str>>,
    #[field(text, readonly, groups = ".")]
    pub frozen_body: Option<Arc<str>>,
    #[field(one2many, comodel = "mailing.trace", inverse_name = "mailing_id")]
    pub trace_ids: Vec<RecId>,
}

const KIND: &str = "mass_mailing.send_campaign";
erp_sdk::jobs::register_job_kind!(
    CAMPAIGN_JOB,
    JobKindDecl::new(
        "mass_mailing",
        KIND,
        HandlerRef::Step {
            model: "mailing.mailing",
            method: "_send_chunk"
        }
    )
    .max_attempts(5)
);
pub fn job_kinds() -> &'static [JobKindRequirement] {
    std::hint::black_box(&CAMPAIGN_JOB);
    const REQUIRED: [JobKindRequirement; 1] =
        [JobKindRequirement::new(KIND, "erp-addon-mass-mailing")];
    &REQUIRED
}

const BATCH: u64 = 40;
const MANAGED: [&str; 4] = ["state", "trace_ids", "frozen_subject", "frozen_body"];
fn managed(vals: &RawVals) -> bool {
    MANAGED.iter().any(|name| vals.contains(name))
}

#[methods(Mailing, addon = "mass_mailing")]
impl Mailing {
    #[method(override)]
    async fn create(
        this: &RecordSet<Mailing>,
        tx: &mut Transaction,
        mut values: Vec<RawVals>,
        sup: Super,
    ) -> Result<Records> {
        for vals in &mut values {
            if managed(vals) {
                return Err(Error::access("New campaigns start in draft."));
            }
            company_default(this.env(), vals)?;
        }
        sup.call(
            tx,
            &this
                .as_records()
                .with_env(this.env().without_default_overrides()),
            (values,),
        )
        .await
    }
    #[method(override)]
    async fn write(
        this: &RecordSet<Mailing>,
        tx: &mut Transaction,
        vals: RawVals,
        sup: Super,
    ) -> Result<()> {
        let rows = this.as_records();
        rows.check_access(tx, Operation::Write).await?;
        rows.lock_for_update(tx, true).await?;
        tx.invalidate_records(rows, Some(&["state"])).await?;
        if managed(&vals)
            || vals.contains("company_id")
            || rows
                .cells(tx, "state")
                .await?
                .iter()
                .any(|state| *state != Cell::Str("draft".into()))
        {
            return Err(Error::validation("Only draft campaigns can be edited."));
        }
        sup.call(tx, rows, (vals,)).await
    }
    #[method(override)]
    async fn upsert(
        _this: &RecordSet<Mailing>,
        _tx: &mut Transaction,
        _call: erp_sdk::UpsertCall,
        _sup: Super,
    ) -> Result<erp_sdk::UpsertResult> {
        Err(Error::validation(
            "Create a draft campaign before scheduling.",
        ))
    }
    #[method]
    #[rpc(effect=write)]
    async fn action_schedule(this: &RecordSet<Mailing>, tx: &mut Transaction) -> Result<()> {
        let campaign = this.as_records().ensure_one()?;
        campaign.check_access(tx, Operation::Write).await?;
        campaign.lock_for_update(tx, true).await?;
        tx.invalidate_records(campaign, None).await?;
        if campaign.cell(tx, "state").await? != Cell::Str("draft".into()) {
            return Ok(());
        }
        if campaign.cell(tx, "company_id").await? != Cell::Id(company(this.env())?) {
            return Err(Error::access("Select the company that owns this campaign."));
        }
        tracking::origin(tx)?;
        let template = campaign.related(tx, "template_id").await?;
        let subject = text(tx, &template, "subject").await?;
        let body = text(tx, &template, "body").await?;
        if subject.trim().is_empty()
            || subject.chars().any(char::is_control)
            || body.trim().is_empty()
        {
            return Err(Error::validation(
                "Enter a subject and body on the email template.",
            ));
        }
        let id = campaign.int()?;
        let when = campaign.cell(tx, "scheduled_at").await?;
        let mut req = EnqueueRequest::new(KIND)
            .payload(&json!({"id":id}))?
            .dedup(JobKey::new(&format!("mailing:{id}"))?, OnDuplicate::Keep);
        if let Cell::DateTime(at) = when {
            req = req.at(When::At(TimestampTz::from_unix_micros(at.micros())?));
        }
        tx.execute("UPDATE mailing_mailing SET state='scheduled',frozen_subject=$2,frozen_body=$3 WHERE id=$1",&[&id,&subject,&body]).await?;
        tx.enqueue(this.env(), req).await?;
        tx.invalidate_records(campaign, None).await
    }
    #[method]
    async fn _send_chunk(
        this: &RecordSet<Mailing>,
        tx: &mut Transaction,
        args: StepArgs,
    ) -> Result<StepOutcome> {
        let id = args.payload["id"].as_i64().ok_or_else(invalid)?;
        let campaign = this.as_records().browse([id])?;
        campaign.check_access(tx, Operation::Write).await?;
        let rows=tx.query("SELECT list_id, audience_tag::text, frozen_subject::text, frozen_body::text,tracked_link_id FROM mailing_mailing WHERE id=$1 AND company_id=$2 AND state='scheduled' FOR UPDATE",&[&id,&company(this.env())?]).await?;
        let Some(config) = rows.first() else {
            return Ok(StepOutcome::done(json!({}), 0));
        };
        let list: i64 = config.try_get(0).map_err(|_| invalid())?;
        let tag: Option<String> = config.try_get(1).map_err(|_| invalid())?;
        let subject: String = config.try_get(2).map_err(|_| invalid())?;
        let body: String = config.try_get(3).map_err(|_| invalid())?;
        let link: Option<i64> = config.try_get(4).map_err(|_| invalid())?;
        let cursor = args
            .progress
            .as_ref()
            .and_then(|p| p["after"].as_i64())
            .unwrap_or(0);
        let mut filters = vec![
            Domain::condition("list_id", Operator::Eq, list)?,
            Domain::condition("consent", Operator::Eq, true)?,
            Domain::condition("id", Operator::Gt, cursor)?,
        ];
        if let Some(tag) = tag.filter(|s| !s.is_empty()) {
            filters.push(Domain::condition("audience_tag", Operator::Eq, tag)?);
        }
        let contacts = this
            .env()
            .records("mailing.contact")?
            .search_with(
                tx,
                &Domain::and(filters),
                &SearchOptions::new().order("id").limit(BATCH),
            )
            .await?;
        let origin = tracking::origin(tx)?;
        let mut after = cursor;
        for contact in contacts.iter() {
            after = contact.int()?;
            let email = text(tx, &contact, "email").await?;
            let name = text(tx, &contact, "name").await?;
            let Some(trace) =
                tracking::issue(tx, id, after, &email, &origin, link.is_some()).await?
            else {
                continue;
            };
            let title = subject.replace("{name}", &name);
            if title.chars().any(char::is_control) {
                return Err(Error::validation(
                    "The rendered email subject contains a control character.",
                ));
            }
            let content = body
                .split("{name}")
                .map(|part| part.replace("{link}", trace.click.as_deref().unwrap_or("")))
                .collect::<Vec<_>>()
                .join(&name);
            let content = format!("{content}\n\nUnsubscribe: {}", trace.unsubscribe);
            let record = this.env().records("mailing.trace")?.browse([trace.id])?;
            erp_addon_mail::external_compose::send(
                tx,
                &record,
                erp_addon_mail::external_compose::Draft {
                    email_to: &email,
                    subject: &title,
                    body: &content,
                    attachment_ids: Vec::new(),
                    document: None,
                },
            )
            .await?;
        }
        let n = contacts.len() as u64;
        if n < BATCH {
            tx.execute(
                "UPDATE mailing_mailing SET state='queued' WHERE id=$1",
                &[&id],
            )
            .await?;
            Ok(StepOutcome::done(json!({"after":after}), n))
        } else {
            Ok(StepOutcome::more(json!({"after":after}), n, None))
        }
    }
}
