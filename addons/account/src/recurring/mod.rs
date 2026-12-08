// SPDX-License-Identifier: MIT OR Apache-2.0
//! Recurring & Deferred Entries (`account.recurring.entry`) for automated periodic postings,
//! deferred revenue recognition, and prepaid expense amortization.

pub(crate) mod history;
pub(crate) mod plan;
pub(crate) mod settings;
pub mod upgrade;

use erp_addon_base::money::{CURRENCY_ROUNDING_MODE, RoundingTable};
use erp_sdk::Operation;
use erp_sdk::money::Increment;
use erp_sdk::prelude::*;

use crate::fiscal::settings::FiscalCalendar;
use crate::moves::post::strip_default_context;
use crate::moves::post_moves;

/// Pure exact-decimal period installment allocator conserving `sum == total_amount` across
/// `1..=total_periods` (last period absorbs rounding remainder).
pub fn compute_deferred_period_amount(
    total_amount: Decimal,
    total_periods: i32,
    period_index: i32,
) -> Result<Decimal> {
    let inc = Increment::new(Decimal::new(1, 2))?;
    compute_deferred_period_amount_inc(total_amount, total_periods, period_index, &inc)
}

/// Currency-increment-aware period installment allocator conserving `sum == total_amount`.
pub fn compute_deferred_period_amount_inc(
    total_amount: Decimal,
    total_periods: i32,
    period_index: i32,
    inc: &Increment,
) -> Result<Decimal> {
    if total_amount <= Decimal::ZERO {
        return Err(Error::user("Total amount must be greater than zero."));
    }
    if total_periods <= 0 {
        return Err(Error::user("Total periods must be greater than zero."));
    }
    if period_index < 1 || period_index > total_periods {
        return Err(Error::user("Period index is out of range."));
    }
    let base = inc.quantize(
        total_amount / Decimal::from(total_periods),
        CURRENCY_ROUNDING_MODE,
    )?;
    if period_index == total_periods {
        Ok(total_amount - base * Decimal::from(total_periods - 1))
    } else {
        Ok(base)
    }
}

fn db(err: impl std::fmt::Display) -> Error {
    Error::db(format!("Recurring entry query failed: {err}"))
}

async fn resolve_default_today(tx: &mut Transaction, env: &Env) -> Result<Date> {
    if let Some(cid) = env.company_id()? {
        erp_addon_base::company_calendar::business_date(tx, cid).await
    } else {
        env.context_today()
    }
}

/// `account.recurring.entry`: schedule that posts periodic recurring or deferred journal entries.
#[model(
    name = "account.recurring.entry",
    description = "Recurring / Deferred Entry",
    order = "start_date desc, id desc",
    check_company_auto = true,
    company_access = direct(field = "company_id", branch = "exact", empty = "deny")
)]
pub struct AccountRecurringEntry {
    /// Schedule description (e.g. "Prepaid Office Rent Amortization").
    #[field(char, required = true, string = "Name")]
    pub name: Option<Arc<str>>,
    /// Classification of this periodic schedule.
    #[field(
        selection,
        selection = [
            ("recurring", "Recurring Entry"),
            ("deferred_revenue", "Deferred Revenue"),
            ("deferred_expense", "Deferred Expense"),
        ],
        required = true,
        default = "deferred_expense",
        string = "Schedule Type"
    )]
    pub entry_kind: Option<Arc<str>>,
    /// Owning company.
    #[field(many2one, comodel = "res.company", required = true, string = "Company")]
    pub company_id: Option<RecId>,
    /// Company currency.
    #[field(
        many2one,
        comodel = "res.currency",
        related = "company_id.currency_id",
        store = true,
        string = "Currency"
    )]
    pub currency_id: Option<RecId>,
    /// Miscellaneous journal for generated entries.
    #[field(
        many2one,
        comodel = "account.journal",
        required = true,
        check_company = true,
        ondelete = "restrict",
        string = "Journal"
    )]
    pub journal_id: Option<RecId>,
    /// Account debited in each period entry.
    #[field(
        many2one,
        comodel = "account.account",
        required = true,
        check_company = true,
        ondelete = "restrict",
        string = "Debit Account"
    )]
    pub debit_account_id: Option<RecId>,
    /// Account credited in each period entry.
    #[field(
        many2one,
        comodel = "account.account",
        required = true,
        check_company = true,
        ondelete = "restrict",
        string = "Credit Account"
    )]
    pub credit_account_id: Option<RecId>,
    /// Optional partner copied onto generated entries.
    #[field(
        many2one,
        comodel = "res.partner",
        check_company = true,
        string = "Partner"
    )]
    pub partner_id: Option<RecId>,
    /// First posting date.
    #[field(date, required = true, string = "Start Date")]
    pub start_date: Option<Date>,
    /// Months between postings (1 = monthly, 3 = quarterly).
    #[field(integer, required = true, default = 1, string = "Interval (Months)")]
    pub period_months: i32,
    /// Total number of scheduled postings.
    #[field(integer, required = true, default = 12, string = "Total Periods")]
    pub total_periods: i32,
    /// How the total is spread over the periods. The daily method plans one period for every
    /// fiscal period between the start and end dates and counts `total_periods` itself.
    #[field(
        selection,
        selection = [
            ("equal", "Equal installments"),
            ("daily", "By days in each fiscal period"),
        ],
        required = true,
        default = "equal",
        string = "Allocation"
    )]
    pub allocation_method: Option<Arc<str>>,
    /// Last day of the service period, for the daily method.
    #[field(date, string = "End Date")]
    pub end_date: Option<Date>,
    /// Total amount recognized across all periods.
    #[field(monetary, currency_field = "currency_id", string = "Total Amount")]
    pub total_amount: Decimal,
    /// Number of periods already posted.
    #[field(
        integer,
        readonly = true,
        copy = false,
        default = 0,
        string = "Posted Periods"
    )]
    pub posted_periods: i32,
    /// Next scheduled posting date.
    #[field(date, readonly = true, copy = false, string = "Next Posting Date")]
    pub next_date: Option<Date>,
    /// Most recent generated journal entry.
    #[field(
        many2one,
        comodel = "account.move",
        readonly = true,
        copy = false,
        ondelete = "set null",
        string = "Last Journal Entry"
    )]
    pub last_move_id: Option<RecId>,
    /// Complete original schedule, retained for replay and comparison after later postings.
    #[field(
        json,
        readonly = true,
        copy = false,
        string = "Issued Schedule Evidence"
    )]
    pub issued_schedule: Option<erp_sdk::serde_json::Value>,
    #[field(
        one2many,
        comodel = "account.recurring.period",
        inverse_name = "entry_id",
        readonly = true,
        copy = false,
        string = "Recognition Periods"
    )]
    pub issued_period_ids: Vec<RecId>,
    /// The original nominal plan and signed opening basis are retained on the evidence.
    #[field(
        many2many,
        comodel = "account.move.line",
        relation = "account_recurring_origin_rel",
        column1 = "entry_id",
        column2 = "line_id",
        readonly = true,
        copy = false,
        string = "Original Items"
    )]
    pub issued_origin_ids: Vec<RecId>,
    /// Schedule status.
    #[field(
        selection,
        selection = [
            ("draft", "Draft"),
            ("running", "Running"),
            ("done", "Completed"),
            ("disabled", "Disabled"),
        ],
        required = true,
        readonly = true,
        copy = false,
        default = "draft",
        string = "Status"
    )]
    pub state: Option<Arc<str>>,
}

#[methods(AccountRecurringEntry, addon = "account")]
impl AccountRecurringEntry {
    #[method(override)]
    async fn default_get(
        this: &RecordSet<AccountRecurringEntry>,
        tx: &mut Transaction,
        names: Vec<String>,
        sup: Super,
    ) -> Result<erp_sdk::ValueMap> {
        let mut values: erp_sdk::ValueMap =
            sup.call(tx, this.as_records(), (names.clone(),)).await?;
        if names.iter().any(|n| n == "start_date") && !values.contains_key("start_date") {
            let today = resolve_default_today(tx, this.env()).await?;
            values.insert("start_date".to_owned(), Value::Date(today));
        }
        if let Some(cid) = this.env().company_id()? {
            if names.iter().any(|n| n == "company_id") && !values.contains_key("company_id") {
                values.insert("company_id".to_owned(), Value::Int(cid));
            }
            if names.iter().any(|n| n == "journal_id") && !values.contains_key("journal_id") {
                let rows = tx
                    .query(
                        "SELECT id::int8 FROM account_journal \
                         WHERE company_id = $1 AND type = 'general' AND active = true \
                         ORDER BY sequence, id LIMIT 1",
                        &[&cid],
                    )
                    .await?;
                if let Some(row) = rows.first() {
                    let jid: i64 = row.try_get(0).map_err(db)?;
                    values.insert("journal_id".to_owned(), Value::Int(jid));
                }
            }
        }
        Ok(values)
    }

    #[method(override)]
    async fn create(
        this: &RecordSet<AccountRecurringEntry>,
        tx: &mut Transaction,
        mut vals_list: Vec<RawVals>,
        sup: Super,
    ) -> Result<Records> {
        let mut today_cache: Option<Date> = None;
        for vals in &mut vals_list {
            history::protect_fields(vals)?;
            if !this.env().su()
                && let Some(Cell::Str(st)) = vals.get("state")
                && st.as_ref() != "draft"
            {
                return Err(Error::validation(
                    "Recurring schedules must start in Draft status.",
                ));
            }
            if !vals.contains("start_date") {
                let d = match today_cache {
                    Some(d) => d,
                    None => {
                        let d = resolve_default_today(tx, this.env()).await?;
                        today_cache = Some(d);
                        d
                    }
                };
                vals.insert("start_date".into(), Cell::Date(d));
            }
        }
        sup.call(tx, this.as_records(), (vals_list,)).await
    }

    #[method(override)]
    async fn write(
        this: &RecordSet<AccountRecurringEntry>,
        tx: &mut Transaction,
        vals: RawVals,
        sup: Super,
    ) -> Result<()> {
        history::protect_fields(&vals)?;
        history::protect_schedules(tx, &this.ids()).await?;
        if !this.env().su() {
            if vals.contains("state") || vals.contains("posted_periods") {
                return Err(Error::validation(
                    "Schedule status and posted period counters are managed by schedule actions.",
                ));
            }
            let ids: Vec<i64> = this.as_records().ids().to_vec();
            if !ids.is_empty() {
                tx.flush().await?;
                let locked = tx
                    .query(
                        "SELECT id::int8 FROM account_recurring_entry \
                         WHERE id = ANY($1::int8[]) AND state IN ('running', 'done') LIMIT 1",
                        &[&ids],
                    )
                    .await?;
                if !locked.is_empty() {
                    return Err(Error::user(
                        "A running or completed schedule cannot be edited directly.",
                    ));
                }
            }
        }
        sup.call(tx, this.as_records(), (vals,)).await
    }

    /// Terms a schedule can never run with are refused when it is saved; a positive amount and
    /// the period bound are checked when it starts.
    #[constrains(
        "total_amount",
        "total_periods",
        "period_months",
        "debit_account_id",
        "credit_account_id",
        "allocation_method",
        "start_date",
        "end_date"
    )]
    async fn _check_terms(
        this: &RecordSet<AccountRecurringEntry>,
        tx: &mut Transaction,
    ) -> Result<()> {
        tx.flush().await?;
        let rows = tx
            .query(
                "SELECT COALESCE(name, '')::text, COALESCE(total_amount, 0) < 0, \
                        COALESCE(total_periods, 0) < 1 OR COALESCE(period_months, 0) < 1, \
                        debit_account_id = credit_account_id \
                 FROM account_recurring_entry \
                 WHERE id = ANY($1::int8[]) \
                   AND (COALESCE(total_amount, 0) < 0 OR COALESCE(total_periods, 0) < 1 \
                        OR COALESCE(period_months, 0) < 1 OR debit_account_id = credit_account_id \
                        OR (allocation_method = 'daily' \
                            AND (end_date IS NULL OR end_date < start_date))) \
                 ORDER BY id LIMIT 1",
                &[&this.ids()],
            )
            .await?;
        let Some(row) = rows.first() else {
            return Ok(());
        };
        let name: String = row.try_get(0).map_err(db)?;
        let reason = if row.try_get::<_, bool>(1).map_err(db)? {
            "its total amount cannot be negative"
        } else if row.try_get::<_, bool>(2).map_err(db)? {
            "total periods and interval months must be at least 1"
        } else if row.try_get::<_, Option<bool>>(3).map_err(db)? == Some(true) {
            "its debit and credit accounts must differ"
        } else {
            "the daily method needs an end date on or after the start date"
        };
        Err(Error::validation(format!(
            "Schedule {name:?} cannot be saved: {reason}."
        )))
    }

    #[method(override)]
    async fn unlink(
        this: &RecordSet<AccountRecurringEntry>,
        tx: &mut Transaction,
        sup: Super,
    ) -> Result<()> {
        history::protect_schedules(tx, &this.ids()).await?;
        if !this.env().su() {
            let ids: Vec<i64> = this.as_records().ids().to_vec();
            if !ids.is_empty() {
                tx.flush().await?;
                let blocked = tx
                    .query(
                        "SELECT id::int8 FROM account_recurring_entry \
                         WHERE id = ANY($1::int8[]) \
                           AND (state <> 'draft' OR COALESCE(posted_periods, 0) > 0) \
                         LIMIT 1",
                        &[&ids],
                    )
                    .await?;
                if !blocked.is_empty() {
                    return Err(Error::user(
                        "Only draft schedules with no posted periods can be deleted.",
                    ));
                }
            }
        }
        // A plan that posted nothing goes with its schedule; a posted period keeps it.
        history::drop_plan(tx, &this.ids()).await?;
        sup.call(tx, this.as_records(), ()).await
    }

    /// Activates the schedule: plans every period (date and amount) and sets `next_date` to the
    /// first one.
    #[method]
    #[rpc(effect = write)]
    pub async fn action_start(
        this: &RecordSet<AccountRecurringEntry>,
        tx: &mut Transaction,
    ) -> Result<()> {
        let rec = this.ensure_one()?;
        rec.as_records().check_access(tx, Operation::Write).await?;
        tx.flush().await?;
        let rid = rec.as_records().ids()[0];
        let rows = tx
            .query(
                "SELECT state::text, COALESCE(total_amount, 0), COALESCE(total_periods, 0), \
                        COALESCE(period_months, 0), start_date, currency_id::int8, \
                        entry_kind::text, allocation_method::text, end_date, company_id::int8 \
                 FROM account_recurring_entry WHERE id = $1 FOR UPDATE",
                &[&rid],
            )
            .await?;
        let Some(row) = rows.first() else {
            return Err(Error::missing("Recurring schedule not found."));
        };
        let state: String = row.try_get(0).map_err(db)?;
        if state != "draft" {
            return Err(Error::user("Only draft schedules can be started."));
        }
        let total: Decimal = row.try_get(1).map_err(db)?;
        let periods: i32 = row.try_get(2).map_err(db)?;
        let interval: i32 = row.try_get(3).map_err(db)?;
        let start: Option<Date> = row.try_get(4).map_err(db)?;
        if total <= Decimal::ZERO {
            return Err(Error::user("Total amount must be greater than zero."));
        }
        if periods <= 0 || interval <= 0 {
            return Err(Error::user(
                "Total periods and interval months must be greater than zero.",
            ));
        }
        let start = start.ok_or_else(|| Error::validation("Start Date is required."))?;
        let max = settings::max_periods(tx).await?;
        let over = |periods: i64| {
            Error::user(format!(
                "A schedule is planned for at most {max} periods (system parameter {}), not \
                 {periods}.",
                settings::MAX_PERIODS
            ))
        };
        let currency_id: i64 = row
            .try_get::<_, Option<i64>>(5)
            .map_err(db)?
            .ok_or_else(|| Error::validation("Schedule has no currency."))?;
        let kind: String = row.try_get(6).map_err(db)?;
        let currency = RecId::from_real(currency_id)
            .ok_or_else(|| Error::invariant("Invalid schedule currency id."))?;
        let rounding = RoundingTable::load(rec.env(), tx, &[currency]).await?;
        let increment = rounding.get(currency)?.increment();
        let planned = if row.try_get::<_, String>(7).map_err(db)? == "daily" {
            let end = row
                .try_get::<_, Option<Date>>(8)
                .map_err(db)?
                .ok_or_else(|| Error::validation("End Date is required for the daily method."))?;
            // the fiscal periods are those of the company's root, as everywhere in the ledger
            let (root, _) =
                crate::fiscal::ensure::company_tree(tx, row.try_get(9).map_err(db)?).await?;
            let year_end = FiscalCalendar::read(tx, root).await?.year_end();
            let count = plan::fiscal_periods(start, end, &year_end)?;
            if count > i64::from(max) {
                return Err(over(count));
            }
            plan::daily(total, start, end, &year_end, increment)?
        } else {
            if periods > max {
                return Err(over(i64::from(periods)));
            }
            plan::equal(total, periods, interval, start, increment)?
        };
        let first = planned
            .first()
            .ok_or_else(|| Error::invariant("A started schedule plans at least one period."))?
            .date;
        let count = i32::try_from(planned.len())
            .map_err(|_| Error::invariant("A schedule plans more periods than it can count."))?;
        let uid = rec.env().uid();
        history::plan_periods(tx, rid, 1, currency_id, &kind, uid, &planned).await?;
        tx.execute(
            "UPDATE account_recurring_entry \
             SET state = 'running', next_date = $2, total_periods = $4, \
                 write_uid = $3, write_date = now() AT TIME ZONE 'UTC' \
             WHERE id = $1 AND state = 'draft'",
            &[&rid, &first, &uid, &count],
        )
        .await?;
        tx.invalidate_model("account.recurring.period", None)
            .await?;
        tx.invalidate_records(
            rec.as_records(),
            Some(&["state", "next_date", "total_periods", "issued_period_ids"]),
        )
        .await
    }

    /// Posts the next planned period as a journal entry and advances the schedule.
    #[method]
    #[rpc(effect = write)]
    pub async fn action_post_next_entry(
        this: &RecordSet<AccountRecurringEntry>,
        tx: &mut Transaction,
    ) -> Result<()> {
        let rec = this.ensure_one()?;
        rec.as_records().check_access(tx, Operation::Write).await?;
        tx.flush().await?;
        let rid = rec.as_records().ids()[0];
        let rows = tx
            .query(
                "SELECT state::text, COALESCE(posted_periods, 0), COALESCE(total_periods, 0), \
                        COALESCE(name, 'Recurring Entry')::text, \
                        company_id::int8, currency_id::int8, journal_id::int8, \
                        debit_account_id::int8, credit_account_id::int8, partner_id::int8, \
                        issued_schedule IS NOT NULL \
                 FROM account_recurring_entry WHERE id = $1 FOR UPDATE",
                &[&rid],
            )
            .await?;
        let Some(row) = rows.first() else {
            return Err(Error::missing("Recurring schedule not found."));
        };
        let state: String = row.try_get(0).map_err(db)?;
        if state != "running" {
            return Err(Error::user(
                "Start the schedule before posting periodic entries.",
            ));
        }
        if row.try_get::<_, bool>(10).map_err(db)? {
            return history::post_reserved(tx, rec.as_records(), rid).await;
        }
        let posted: i32 = row.try_get(1).map_err(db)?;
        let total_periods: i32 = row.try_get(2).map_err(db)?;
        if posted >= total_periods {
            return Err(Error::user(
                "All scheduled periods have already been posted.",
            ));
        }
        let next_idx = posted + 1;
        let name: String = row.try_get(3).map_err(db)?;
        let company_id: i64 = row
            .try_get::<_, Option<i64>>(4)
            .map_err(db)?
            .ok_or_else(|| Error::validation("Schedule has no company."))?;
        let currency_id: i64 = row
            .try_get::<_, Option<i64>>(5)
            .map_err(db)?
            .ok_or_else(|| Error::validation("Schedule has no currency."))?;
        let journal_id: i64 = row
            .try_get::<_, Option<i64>>(6)
            .map_err(db)?
            .ok_or_else(|| Error::validation("Schedule has no journal."))?;
        let debit_acc: i64 = row
            .try_get::<_, Option<i64>>(7)
            .map_err(db)?
            .ok_or_else(|| Error::validation("Schedule has no debit account."))?;
        let credit_acc: i64 = row
            .try_get::<_, Option<i64>>(8)
            .map_err(db)?
            .ok_or_else(|| Error::validation("Schedule has no credit account."))?;
        let partner_id: Option<i64> = row.try_get(9).map_err(db)?;
        let planned = tx
            .query(
                "SELECT date, amount FROM account_recurring_period \
                 WHERE entry_id = $1 AND sequence = $2 AND state = 'planned' AND move_id IS NULL",
                &[&rid, &next_idx],
            )
            .await?;
        let Some(period) = planned.first() else {
            return Err(Error::user(format!(
                "Schedule {name:?} has no planned period {next_idx} to post."
            )));
        };
        let post_date: Date = period.try_get(0).map_err(db)?;
        let amount: Decimal = period.try_get(1).map_err(db)?;

        let env = strip_default_context(rec.env()).with_company(company_id)?;
        let label = format!("{name} ({next_idx}/{total_periods})");
        let mut mvals = RawVals::new();
        mvals.insert("move_type".into(), Cell::Str("entry".into()));
        mvals.insert("journal_id".into(), Cell::Id(journal_id));
        mvals.insert("company_id".into(), Cell::Id(company_id));
        mvals.insert("currency_id".into(), Cell::Id(currency_id));
        mvals.insert("date".into(), Cell::Date(post_date));
        mvals.insert("ref".into(), Cell::Str(label.as_str().into()));
        if let Some(pid) = partner_id {
            mvals.insert("partner_id".into(), Cell::Id(pid));
        }

        let unchecked_moves = crate::moves::unchecked(&env.records("account.move")?);
        let created = unchecked_moves.create(tx, vec![mvals]).await?;
        let move_id = created.ids()[0];

        let mut dline = RawVals::new();
        dline.insert("move_id".into(), Cell::Id(move_id));
        dline.insert("account_id".into(), Cell::Id(debit_acc));
        dline.insert("name".into(), Cell::Str(label.as_str().into()));
        dline.insert("currency_id".into(), Cell::Id(currency_id));
        dline.insert("balance".into(), Cell::Decimal(amount));
        dline.insert("amount_currency".into(), Cell::Decimal(amount));
        if let Some(pid) = partner_id {
            dline.insert("partner_id".into(), Cell::Id(pid));
        }

        let mut cline = RawVals::new();
        cline.insert("move_id".into(), Cell::Id(move_id));
        cline.insert("account_id".into(), Cell::Id(credit_acc));
        cline.insert("name".into(), Cell::Str(label.as_str().into()));
        cline.insert("currency_id".into(), Cell::Id(currency_id));
        cline.insert("balance".into(), Cell::Decimal(-amount));
        cline.insert("amount_currency".into(), Cell::Decimal(-amount));
        if let Some(pid) = partner_id {
            cline.insert("partner_id".into(), Cell::Id(pid));
        }

        let unchecked_lines = crate::moves::unchecked(&env.records("account.move.line")?);
        unchecked_lines.create(tx, vec![dline, cline]).await?;
        post_moves(tx, &env.records("account.move")?.browse([move_id])?).await?;

        // Linked only now: a journal that is already a period's when it is posted is checked as
        // an adopted original (`history::record_posted`), which this entry is not.
        let uid = rec.env().uid();
        tx.execute(
            "UPDATE account_recurring_period \
             SET move_id = $3, state = 'posted', \
                 write_uid = $4, write_date = now() AT TIME ZONE 'UTC' \
             WHERE entry_id = $1 AND sequence = $2",
            &[&rid, &next_idx, &move_id, &uid],
        )
        .await?;
        let new_state = if next_idx >= total_periods {
            "done"
        } else {
            "running"
        };
        tx.execute(
            "UPDATE account_recurring_entry \
             SET posted_periods = $2, last_move_id = $3, state = $4, \
                 next_date = (SELECT p.date FROM account_recurring_period p \
                              WHERE p.entry_id = $1 AND p.sequence = $2 + 1), \
                 write_uid = $5, write_date = now() AT TIME ZONE 'UTC' \
             WHERE id = $1 AND state = 'running'",
            &[&rid, &next_idx, &move_id, &new_state, &uid],
        )
        .await?;
        tx.invalidate_model("account.recurring.period", None)
            .await?;
        tx.invalidate_records(
            rec.as_records(),
            Some(&["posted_periods", "next_date", "last_move_id", "state"]),
        )
        .await
    }

    #[method]
    #[rpc(effect = write)]
    pub async fn action_reset_draft(
        this: &RecordSet<AccountRecurringEntry>,
        tx: &mut Transaction,
    ) -> Result<()> {
        let rec = this.ensure_one()?;
        rec.as_records().check_access(tx, Operation::Write).await?;
        tx.flush().await?;
        let rid = rec.as_records().ids()[0];
        history::protect_schedules(tx, &[rid]).await?;
        let rows = tx
            .query(
                "SELECT state::text, COALESCE(posted_periods, 0) \
                 FROM account_recurring_entry WHERE id = $1 FOR UPDATE",
                &[&rid],
            )
            .await?;
        let Some(row) = rows.first() else {
            return Err(Error::missing("Recurring schedule not found."));
        };
        let state: String = row.try_get(0).map_err(db)?;
        let posted: i32 = row.try_get(1).map_err(db)?;
        if state == "done" || posted > 0 {
            return Err(Error::user(
                "A schedule that has already posted journal entries cannot be reset to draft.",
            ));
        }
        if state != "running" {
            return Err(Error::user("Schedule is already in draft status."));
        }
        history::drop_plan(tx, &[rid]).await?;
        let uid = rec.env().uid();
        tx.execute(
            "UPDATE account_recurring_entry SET state = 'draft', next_date = NULL, \
             write_uid = $2, write_date = now() AT TIME ZONE 'UTC' \
             WHERE id = $1 AND state = 'running'",
            &[&rid, &uid],
        )
        .await?;
        tx.invalidate_records(
            rec.as_records(),
            Some(&["state", "next_date", "issued_period_ids"]),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::compute_deferred_period_amount;
    use erp_sdk::Decimal;
    use std::str::FromStr;

    #[test]
    fn deferred_installments_conserve_exact_total_with_remainder() {
        let total = Decimal::from_str("100.00").unwrap();
        let p1 = compute_deferred_period_amount(total, 3, 1).unwrap();
        let p2 = compute_deferred_period_amount(total, 3, 2).unwrap();
        let p3 = compute_deferred_period_amount(total, 3, 3).unwrap();
        assert_eq!(p1, Decimal::from_str("33.33").unwrap());
        assert_eq!(p2, Decimal::from_str("33.33").unwrap());
        assert_eq!(p3, Decimal::from_str("33.34").unwrap());
        assert_eq!(p1 + p2 + p3, total);
    }
}
