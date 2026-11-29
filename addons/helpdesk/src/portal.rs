// SPDX-License-Identifier: MIT OR Apache-2.0
//! Public ticket projection. A portal account gets no general ticket, update, or file CRUD.
//! Every portal read, write and download resolves the current contact, mandate and company.
mod models;

use crate::{Ticket, workflow};
use erp_sdk::prelude::*;
use erp_sdk::serde_json::{Value as Json, json};
use erp_sdk::{Context, Operation, PrincipalKind, ValueMap, client_actions::ClientActionDecl};

const AGENT: &str = "helpdesk.group_helpdesk_agent";
const MAX_BODY: usize = 64 * 1024;
const MAX_FILE: usize = 512 * 1024;
const PAGE: usize = 50;

fn output(value: Json) -> Value {
    Value::Json(Arc::new(value))
}

fn invalid_row() -> Error {
    Error::invariant("Invalid helpdesk portal data.")
}

fn denied() -> Error {
    Error::access("This ticket is unavailable.")
}

fn bounded(value: &str, maximum: usize, label: &str) -> Result<()> {
    if value.trim().is_empty() || value.len() > maximum || value.contains('\0') {
        return Err(Error::validation(format!(
            "Enter {label} of 1 to {maximum} bytes."
        )));
    }
    Ok(())
}

fn public_env(env: &Env, company: i64) -> Result<Env> {
    // Caller-provided defaults, mail settings and archived-record flags must never
    // influence a privileged write. Preserve only the company verified by the caller.
    env.with_context_replaced(Context::new())
        .sudo(true)
        .with_company(company)
}

pub(crate) async fn append_public(
    tx: &mut Transaction,
    ticket: &Records,
    kind: &str,
    body: &str,
    reference: Option<&str>,
) -> Result<i64> {
    bounded(body, MAX_BODY, "a public message")?;
    let id = ticket.ensure_one()?.int()?;
    let Cell::Id(company) = ticket.cell(tx, "company_id").await? else {
        return Err(invalid_row());
    };
    let mut values = RawVals::new()
        .set_cell("ticket_id", Cell::Id(id))
        .set_cell(
            "occurred_at",
            Cell::DateTime(tx.now().unwrap_or_else(DateTime::now)),
        )
        .set_cell("kind", Cell::Str(kind.into()))
        .set_cell("body", Cell::Str(body.trim().into()));
    if let Some(reference) = reference {
        values = values.set_cell("reference", Cell::Str(reference.into()));
    }
    public_env(ticket.env(), company)?
        .records("helpdesk.update")?
        .create(tx, vec![values])
        .await?
        .int()
}

pub(crate) async fn record_status(
    tx: &mut Transaction,
    ticket: &Records,
    status: &str,
) -> Result<()> {
    let text = match status {
        "new" => "Ticket received.",
        "open" => "Support is working on your ticket.",
        "waiting" => "Support is waiting for your reply.",
        "resolved" => "Ticket resolved.",
        _ => return Err(Error::validation("Unknown public ticket status.")),
    };
    append_public(tx, ticket, "status", text, None).await?;
    Ok(())
}

struct Customer {
    company: i64,
    partner: i64,
    env: Env,
}

impl Customer {
    async fn identify(tx: &mut Transaction, env: &Env) -> Result<Self> {
        let principal = env.principal();
        if principal.kind() != PrincipalKind::User
            || principal.actor().is_some()
            || principal.scope().is_some()
            || !tx.has_group(env, "base.group_portal").await?
        {
            return Err(Error::access("Sign in with a customer portal account."));
        }
        let company = tx.companies(env).await?.first().ok_or_else(denied)?.get();
        let uid = env.uid();
        let rows = tx
            .query(
                "SELECT u.partner_id::bigint FROM res_users u JOIN res_company_users_rel r
                 ON r.user_id=u.id AND r.cid=$2 WHERE u.id=$1 AND u.active",
                &[&uid, &company],
            )
            .await?;
        let partner = rows
            .first()
            .ok_or_else(denied)?
            .try_get(0)
            .map_err(|_| invalid_row())?;
        Ok(Self {
            company,
            partner,
            env: public_env(env, company)?,
        })
    }

    async fn visible(&self, tx: &mut Transaction, before: i64, id: i64) -> Result<Vec<Json>> {
        let rows = tx
            .query(
                include_str!("portal/visible.sql"),
                &[&self.company, &self.partner, &before, &id],
            )
            .await?;
        rows.into_iter()
            .map(|r| r.try_get(0).map_err(|_| invalid_row()))
            .collect()
    }

    async fn ticket(&self, tx: &mut Transaction, id: i64, write: bool) -> Result<(Records, bool)> {
        if id <= 0 {
            return Err(denied());
        }
        let rows = self.visible(tx, 0, id).await?;
        let row = rows.first().ok_or_else(denied)?;
        let owns = row["can_reply"].as_bool().ok_or_else(invalid_row)?;
        if write && !owns {
            return Err(denied());
        }
        Ok((self.env.records("helpdesk.ticket")?.browse([id])?, owns))
    }
}

async fn agent_ticket(tx: &mut Transaction, env: &Env, id: i64, op: Operation) -> Result<Records> {
    if id <= 0 || !tx.has_group(env, AGENT).await? {
        return Err(denied());
    }
    let ticket = env.records("helpdesk.ticket")?.browse([id])?;
    ticket.check_access(tx, op).await?;
    Ok(ticket)
}

fn actions() -> Result<Vec<ClientActionDecl>> {
    Ok(vec![
        ClientActionDecl::new(
            "helpdesk.my_tickets",
            "My Support Tickets",
            |env, tx, params| {
                Box::pin(async move {
                    if !params.is_empty() {
                        return Err(Error::validation("My Support Tickets takes no parameters."));
                    }
                    Customer::identify(tx, env).await?;
                    Ok(Default::default())
                })
            },
        )?
        .portal(),
        ClientActionDecl::new(
            "helpdesk.public_conversation",
            "Reply to Customer",
            |env, tx, params| {
                Box::pin(async move {
                    let id = params
                        .get("ticket_id")
                        .and_then(Json::as_i64)
                        .filter(|_| params.len() == 1)
                        .ok_or_else(denied)?;
                    agent_ticket(tx, env, id, Operation::Read).await?;
                    Ok(params.clone())
                })
            },
        )?,
    ])
}
erp_sdk::client_action_declarations!(actions);

async fn events(tx: &mut Transaction, id: i64, before: i64) -> Result<(Vec<Json>, i64)> {
    let rows = tx.query("SELECT jsonb_build_object('id',u.id,'kind',u.kind,'body',u.body,'reference',u.reference,
        'at',to_char(u.occurred_at,'YYYY-MM-DD HH24:MI:SS'), 'files',
        (SELECT COALESCE(jsonb_agg(jsonb_build_object('id',f.id,'name',f.filename) ORDER BY f.id),'[]'::jsonb) FROM helpdesk_public_file f WHERE f.update_id=u.id))
        FROM helpdesk_update u
        WHERE u.ticket_id=$1 AND ($2::bigint=0 OR u.id<$2) ORDER BY u.id DESC LIMIT 51",&[&id,&before]).await?;
    let mut items = rows
        .into_iter()
        .map(|r| r.try_get(0).map_err(|_| invalid_row()))
        .collect::<Result<Vec<Json>>>()?;
    let cursor = page_cursor(&mut items)?;
    Ok((items, cursor))
}

fn page_cursor(items: &mut Vec<Json>) -> Result<i64> {
    if items.len() <= PAGE {
        return Ok(0);
    }
    items.truncate(PAGE);
    items
        .last()
        .and_then(|r| r["id"].as_i64())
        .ok_or_else(invalid_row)
}

async fn detail(
    tx: &mut Transaction,
    ticket: &Records,
    can_reply: bool,
    agent: bool,
) -> Result<Value> {
    let id = ticket.int()?;
    // The reply, commitment and rating methods return their new values in this transaction.
    tx.flush_model(ticket.model_id()).await?;
    let rows = tx.query("SELECT jsonb_build_object('id',t.id,'reference',t.reference,'name',t.name,
        'state',t.state,'description',t.description,'rating',COALESCE(t.rating,0),'next_action',t.next_action,
        'reporter_linked',t.partner_id IS NOT NULL,
        'owner',COALESCE(p.name,team.name),'next_update_at',to_char(t.next_update_at,'YYYY-MM-DD HH24:MI:SS'),
        'actor',CASE t.state WHEN 'waiting' THEN 'customer' WHEN 'resolved' THEN 'done' ELSE 'support' END)
        FROM helpdesk_ticket t JOIN helpdesk_team team ON team.id=t.team_id LEFT JOIN res_users u ON u.id=t.user_id
        LEFT JOIN res_partner p ON p.id=u.partner_id WHERE t.id=$1",&[&id]).await?;
    let mut record: Json = rows
        .first()
        .ok_or_else(denied)?
        .try_get(0)
        .map_err(|_| invalid_row())?;
    let (items, before) = events(tx, id, 0).await?;
    record["events"] = Json::Array(items);
    record["before_event"] = json!(before);
    record["can_reply"] = json!(can_reply && record["reporter_linked"] == true);
    record["agent"] = json!(agent);
    let Value::Json(milestones) = ticket.call(tx, "_helpdesk_public_milestones", ()).await? else {
        return Err(invalid_row());
    };
    if !milestones.is_array() {
        return Err(invalid_row());
    }
    record["milestones"] = (*milestones).clone();
    Ok(output(record))
}

pub(crate) async fn attach_public(
    tx: &mut Transaction,
    ticket: &Records,
    id: i64,
    filename: &str,
    content: String,
) -> Result<()> {
    if filename.is_empty() && content.is_empty() {
        return Ok(());
    }
    bounded(filename, 255, "an attachment filename")?;
    if filename.contains(['/', '\\'])
        || filename.chars().any(char::is_control)
        || content.is_empty()
        || content.len() > MAX_FILE.div_ceil(3) * 4
    {
        return Err(Error::validation(
            "Choose a file of up to 512 KiB with a plain filename.",
        ));
    }
    let Cell::Id(company) = ticket.cell(tx, "company_id").await? else {
        return Err(invalid_row());
    };
    let env = public_env(ticket.env(), company)?;
    let update = env.records("helpdesk.update")?.browse([id])?;
    if update.cell(tx, "ticket_id").await? != Cell::Id(ticket.int()?) {
        return Err(denied());
    }
    let files = env.records("helpdesk.public.file")?;
    let fields = ValueMap::from([("content".into(), Value::Str(content.into()))]);
    let values = files.vals_from_values(&fields)?;
    if !matches!(values.get("content"),Some(Cell::Bytes(b)) if !b.is_empty() && b.len() <= MAX_FILE)
    {
        return Err(Error::validation("Choose a file of 1 byte to 512 KiB."));
    }
    files
        .create(
            tx,
            vec![
                values
                    .set_cell("update_id", Cell::Id(id))
                    .set_cell("filename", Cell::Str(filename.into())),
            ],
        )
        .await?;
    Ok(())
}

async fn reply(
    tx: &mut Transaction,
    ticket: &Records,
    agent: bool,
    body: &str,
    filename: &str,
    content: String,
) -> Result<Value> {
    tx.savepoint(async |tx| {
        bounded(body, MAX_BODY, "a reply")?;
        ticket.lock_for_update(tx, true).await?;
        if ticket.cell(tx, "state").await? == Cell::Str("resolved".into()) {
            return Err(Error::validation("Reopen the ticket before replying."));
        }
        workflow::public_reply(tx, ticket, agent).await?;
        let id = append_public(
            tx,
            ticket,
            if agent { "agent" } else { "customer" },
            body,
            None,
        )
        .await?;
        attach_public(tx, ticket, id, filename, content).await?;
        if agent {
            let upload = (!filename.is_empty()).then_some(id);
            crate::inbound::notify_customer(tx, ticket, body, upload).await?;
        }
        detail(tx, ticket, true, agent).await
    })
    .await
}

#[methods(Ticket, addon = "helpdesk")]
impl Ticket {
    #[method]
    #[rpc(effect=read, model)]
    async fn portal_index(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        before_id: i64,
    ) -> Result<Value> {
        let customer = Customer::identify(tx, this.env()).await?;
        if before_id < 0 {
            return Err(Error::validation("Invalid ticket cursor."));
        }
        let mut items = customer.visible(tx, before_id, 0).await?;
        let next = page_cursor(&mut items)?;
        let rows=tx.query("SELECT jsonb_build_object('id',id,'name',name) FROM helpdesk_team WHERE company_id=$1 AND active AND portal_enabled ORDER BY name,id",
            &[&customer.company]).await?;
        let teams: Vec<Json> = rows
            .into_iter()
            .map(|r| r.try_get(0).map_err(|_| invalid_row()))
            .collect::<Result<_>>()?;
        Ok(output(
            json!({"tickets":items,"teams":teams,"before_id":next}),
        ))
    }

    #[method]
    #[rpc(effect=read, model)]
    async fn portal_detail(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
    ) -> Result<Value> {
        let customer = Customer::identify(tx, this.env()).await?;
        let (ticket, owns) = customer.ticket(tx, ticket_id, false).await?;
        detail(tx, &ticket, owns, false).await
    }

    #[method]
    #[rpc(effect=read, model)]
    async fn agent_detail(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
    ) -> Result<Value> {
        let ticket = agent_ticket(tx, this.env(), ticket_id, Operation::Read).await?;
        detail(tx, &ticket, true, true).await
    }

    #[method]
    #[rpc(effect=read, model)]
    async fn public_history(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
        before_id: i64,
    ) -> Result<Value> {
        let _ticket = readable_ticket(tx, this.env(), ticket_id).await?;
        if before_id <= 0 {
            return Err(Error::validation("Invalid update cursor."));
        }
        let (items, next) = events(tx, ticket_id, before_id).await?;
        Ok(output(json!({"events":items,"before_event":next})))
    }

    #[method]
    #[rpc(effect=write, model)]
    async fn portal_create(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        team_id: i64,
        subject: String,
        body: String,
    ) -> Result<Value> {
        let customer = Customer::identify(tx, this.env()).await?;
        bounded(&subject, 255, "a subject")?;
        bounded(&body, MAX_BODY, "a description")?;
        let rows=tx.query("SELECT id FROM helpdesk_team WHERE id=$1 AND company_id=$2 AND active AND portal_enabled FOR SHARE",&[&team_id,&customer.company]).await?;
        if rows.is_empty() {
            return Err(Error::validation("Choose an available support team."));
        }
        let values = RawVals::new()
            .set_cell("team_id", Cell::Id(team_id))
            .set_cell("partner_id", Cell::Id(customer.partner))
            .set_cell("company_id", Cell::Id(customer.company))
            .set_cell("name", Cell::Str(subject.trim().into()))
            .set_cell("description", Cell::Str(body.trim().into()));
        let ticket = customer
            .env
            .records("helpdesk.ticket")?
            .create(tx, vec![values])
            .await?;
        detail(tx, &ticket, true, false).await
    }

    #[method]
    #[rpc(effect=write, model)]
    async fn portal_reply(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
        body: String,
        filename: String,
        content: String,
    ) -> Result<Value> {
        let customer = Customer::identify(tx, this.env()).await?;
        let (ticket, _) = customer.ticket(tx, ticket_id, true).await?;
        reply(tx, &ticket, false, &body, &filename, content).await
    }

    #[method]
    #[rpc(effect=write, model)]
    async fn agent_reply(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
        body: String,
        filename: String,
        content: String,
    ) -> Result<Value> {
        let ticket = agent_ticket(tx, this.env(), ticket_id, Operation::Write).await?;
        reply(tx, &ticket, true, &body, &filename, content).await
    }

    #[method]
    #[rpc(effect=write, model)]
    async fn agent_promise(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
        at: String,
        next_action: String,
        reason: String,
    ) -> Result<Value> {
        let ticket = agent_ticket(tx, this.env(), ticket_id, Operation::Write).await?;
        bounded(&next_action, 512, "the next action")?;
        bounded(&reason, 2048, "a reason for the new commitment")?;
        let at = DateTime::parse_odoo(&at)
            .ok_or_else(|| Error::validation("Enter a valid update time."))?;
        if at <= tx.now().unwrap_or_else(DateTime::now) {
            return Err(Error::validation("Choose a future update time."));
        }
        if ticket.cell(tx, "partner_id").await? == Cell::Null {
            return Err(Error::validation(
                "Verify and link the customer before publishing a commitment.",
            ));
        }
        workflow::promise(tx, &ticket, at, &next_action).await?;
        let body = format!("Next update {at} UTC. {next_action}\n{reason}");
        append_public(tx, &ticket, "promise", &body, None).await?;
        crate::inbound::notify_customer(tx, &ticket, &body, None).await?;
        detail(tx, &ticket, true, true).await
    }

    #[method]
    #[rpc(effect=write, model)]
    async fn portal_reopen(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
    ) -> Result<Value> {
        let customer = Customer::identify(tx, this.env()).await?;
        let (ticket, _) = customer.ticket(tx, ticket_id, true).await?;
        ticket.lock_for_update(tx, true).await?;
        if ticket.cell(tx, "state").await? != Cell::Str("resolved".into()) {
            return Err(Error::validation("Only a resolved ticket can be reopened."));
        }
        ticket.call::<(), ()>(tx, "action_reopen", ()).await?;
        detail(tx, &ticket, true, false).await
    }

    #[method]
    #[rpc(effect=write, model)]
    async fn portal_rate(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
        stars: i64,
    ) -> Result<Value> {
        let customer = Customer::identify(tx, this.env()).await?;
        let (ticket, _) = customer.ticket(tx, ticket_id, true).await?;
        workflow::rate(
            tx,
            &ticket,
            i32::try_from(stars).map_err(|_| Error::validation("Choose a rating from 1 to 5."))?,
        )
        .await?;
        detail(tx, &ticket, true, false).await
    }

    #[method]
    #[rpc(effect=read, model)]
    async fn portal_file(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
        ticket_id: i64,
        file_id: i64,
    ) -> Result<Value> {
        let _ticket = readable_ticket(tx, this.env(), ticket_id).await?;
        let rows=tx.query("SELECT f.content FROM helpdesk_public_file f JOIN helpdesk_update u ON f.update_id=u.id
            WHERE u.ticket_id=$1 AND f.id=$2",&[&ticket_id,&file_id]).await?;
        let bytes: Vec<u8> = rows
            .first()
            .ok_or_else(denied)?
            .try_get(0)
            .map_err(|_| invalid_row())?;
        Ok(Value::Bytes(bytes.into()))
    }

    #[method]
    #[rpc(effect=read)]
    async fn action_public_conversation(
        this: &RecordSet<Ticket>,
        tx: &mut Transaction,
    ) -> Result<Value> {
        let ticket = agent_ticket(
            tx,
            this.env(),
            this.as_records().ensure_one()?.int()?,
            Operation::Read,
        )
        .await?;
        Ok(output(
            json!({"type":"ir.actions.client","tag":"helpdesk.public_conversation","name":"Reply to Customer","params":{"ticket_id":ticket.int()?}}),
        ))
    }
}

async fn readable_ticket(tx: &mut Transaction, env: &Env, id: i64) -> Result<Records> {
    if tx.has_group(env, AGENT).await? {
        agent_ticket(tx, env, id, Operation::Read).await
    } else {
        let customer = Customer::identify(tx, env).await?;
        customer
            .ticket(tx, id, false)
            .await
            .map(|(ticket, _)| ticket)
    }
}
