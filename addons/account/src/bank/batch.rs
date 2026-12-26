// SPDX-License-Identifier: MIT OR Apache-2.0
//! Match each original payment clearing item against its own item on one bank deposit.
use super::{db, reconcile_lines, refresh_statement_totals};
use crate::reconcile::plan::share;
use erp_addon_base::money::RoundingTable;
use erp_sdk::{Operation, prelude::*};
use std::collections::BTreeSet;

/// Posting owns these links. They survive unmatching so a retry can use exactly the same journal items.
#[model(name="account.bank.batch.item",description="Bank Deposit Payment Match",rec_name="payment_id",log_access=false,
    company_access=parent(edge="statement_line_id"),
    constraints=[
        ("_payment","UNIQUE(payment_id)","A payment already belongs to a posted batch deposit."),
        ("_debit","UNIQUE(payment_item_id)","A payment clearing item already has a deposit."),
        ("_credit","UNIQUE(deposit_item_id)","A deposit item already has a payment.")
    ])]
struct DepositItem {
    #[field(
        many2one,
        comodel = "account.bank.statement.line",
        required = true,
        ondelete = "restrict",
        index = true
    )]
    statement_line_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "account.payment",
        required = true,
        ondelete = "restrict"
    )]
    payment_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "account.move.line",
        required = true,
        ondelete = "restrict"
    )]
    payment_item_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "account.move.line",
        required = true,
        ondelete = "restrict"
    )]
    deposit_item_id: Option<RecId>,
}

struct ClearingItem {
    payment: i64,
    journal_item: i64,
    account: i64,
    partner: Option<i64>,
    balance: Decimal,
    amount: Decimal,
}

pub(super) struct Deposit {
    batch: Records,
    items: Vec<ClearingItem>,
}

async fn sent(tx: &mut Transaction, line: &Records, id: i64) -> Result<Records> {
    let env = line.env();
    if !env.su()
        && !tx
            .has_group(env, crate::reconcile::RECONCILER_GROUP)
            .await?
    {
        return Err(Error::access(
            "Only accounting users can match a batch deposit.",
        ));
    }
    let batch = env.records("account.batch.payment")?.browse([id])?;
    batch.check_access(tx, Operation::Write).await?;
    batch.lock_for_update(tx, false).await?;
    if batch.cell(tx, "batch_type").await? != Cell::Str("inbound".into())
        || batch.cell(tx, "state").await? != Cell::Str("sent".into())
        || batch.cell(tx, "company_id").await? != line.cell(tx, "company_id").await?
        || batch.cell(tx, "journal_id").await? != line.cell(tx, "journal_id").await?
    {
        return Err(Error::user(
            "Choose a sent inbound batch from this bank journal and company.",
        ));
    }
    Ok(batch)
}

/// Check every actual member, including any that record rules exclude from relation pickers.
async fn members(tx: &mut Transaction, batch: &Records) -> Result<Records> {
    let rows = tx
        .query(
            "SELECT id FROM account_payment WHERE batch_payment_id=$1 ORDER BY id FOR UPDATE",
            &[&batch.int()?],
        )
        .await?;
    let ids = rows
        .iter()
        .map(|r| r.try_get::<_, i64>(0).map_err(db))
        .collect::<Result<Vec<_>>>()?;
    let payments = batch.env().records("account.payment")?.browse(ids)?;
    payments.check_access(tx, Operation::Write).await?;
    Ok(payments)
}

pub(super) async fn prepare(
    tx: &mut Transaction,
    line: &Records,
    id: i64,
    amount: Decimal,
    company_amount: Decimal,
    company_currency: i64,
    bank_account: i64,
) -> Result<Deposit> {
    let batch = sent(tx, line, id).await?;
    let payments = members(tx, &batch).await?;
    let rows = tx
        .query(
            include_str!("batch_clearing.sql"),
            &[&id, &line.int()?, &bank_account],
        )
        .await?;
    let mut items = Vec::with_capacity(rows.len());
    let mut payment_ids = BTreeSet::new();
    let mut total = Decimal::ZERO;
    let mut foreign = Decimal::ZERO;
    for row in rows {
        let item = ClearingItem {
            payment: row.try_get(0).map_err(db)?,
            journal_item: row.try_get(1).map_err(db)?,
            account: row.try_get(2).map_err(db)?,
            partner: row.try_get(3).map_err(db)?,
            balance: row.try_get(4).map_err(db)?,
            amount: row.try_get(5).map_err(db)?,
        };
        if !payment_ids.insert(item.payment) {
            return Err(Error::user(
                "Each batch payment must have one original outstanding item.",
            ));
        }
        total = total
            .checked_add(item.balance)
            .ok_or_else(|| Error::validation("Deposit amount exceeds supported precision."))?;
        foreign = foreign
            .checked_add(item.amount)
            .ok_or_else(|| Error::validation("Deposit amount exceeds supported precision."))?;
        items.push(item);
    }
    if items.is_empty()
        || payments.ids().into_iter().collect::<BTreeSet<_>>() != payment_ids
        || amount != foreign
    {
        return Err(Error::user(
            "The deposit must exactly cover every original open payment of the batch.",
        ));
    }
    // The bank booked at another rate than the payments: each payment gets its share of the deposit,
    // and its match posts the exchange difference.
    if company_amount != total {
        let currency = RecId::from_real(company_currency)
            .ok_or_else(|| Error::invariant("Invalid company currency id."))?;
        let rounding = RoundingTable::load(line.env(), tx, &[currency]).await?;
        let unit = rounding.get(currency)?.increment();
        let (mut covered, mut booked) = (Decimal::ZERO, Decimal::ZERO);
        for item in &mut items {
            covered += item.amount;
            let value = share(covered, amount, company_amount, unit)?;
            item.balance = value - booked;
            booked = value;
        }
    }
    line.env()
        .records("account.move.line")?
        .browse(items.iter().map(|i| i.journal_item))?
        .check_access(tx, Operation::Write)
        .await?;
    Ok(Deposit { batch, items })
}

impl Deposit {
    pub(super) fn common_account(&self) -> Option<i64> {
        let first = self.items.first()?.account;
        self.items
            .iter()
            .all(|i| i.account == first)
            .then_some(first)
    }
    pub(super) fn offsets(&self) -> Vec<(i64, Option<i64>, Decimal, Decimal)> {
        self.items
            .iter()
            .map(|i| (i.account, i.partner, -i.balance, -i.amount))
            .collect()
    }
    pub(super) async fn settle(
        self,
        tx: &mut Transaction,
        line: &Records,
        credits: &[i64],
    ) -> Result<()> {
        if self.items.len() != credits.len() {
            return Err(Error::invariant("The posted batch deposit lost an item."));
        }
        let env = line.env();
        let ledger = env.records("account.move.line")?;
        let mut values = Vec::with_capacity(credits.len());
        for (item, &credit) in self.items.iter().zip(credits) {
            reconcile_lines(tx, &ledger.browse([item.journal_item, credit])?).await?;
            values.push(
                RawVals::new()
                    .set_cell("statement_line_id", Cell::Id(line.int()?))
                    .set_cell("payment_id", Cell::Id(item.payment))
                    .set_cell("payment_item_id", Cell::Id(item.journal_item))
                    .set_cell("deposit_item_id", Cell::Id(credit)),
            );
        }
        env.sudo(true)
            .records("account.bank.batch.item")?
            .create(tx, values)
            .await?;
        self.batch
            .write_base(
                tx,
                RawVals::new().set_cell("state", Cell::Str("reconciled".into())),
            )
            .await
    }
}

pub(super) async fn rematch(
    tx: &mut Transaction,
    line: &Records,
    id: i64,
    move_id: i64,
) -> Result<()> {
    let batch = sent(tx, line, id).await?;
    let payments = members(tx, &batch).await?;
    let rows = tx
        .query(
            include_str!("batch_rematch.sql"),
            &[&line.int()?, &id, &move_id],
        )
        .await?;
    let mut found = BTreeSet::new();
    let ledger = line.env().records("account.move.line")?;
    for r in rows {
        let payment: i64 = r.try_get(0).map_err(db)?;
        let debit: i64 = r.try_get(1).map_err(db)?;
        let credit: i64 = r.try_get(2).map_err(db)?;
        found.insert(payment);
        let pair = ledger.browse([debit, credit])?;
        pair.check_access(tx, Operation::Write).await?;
        if !r.try_get::<_, bool>(3).map_err(db)? {
            if !r.try_get::<_, bool>(4).map_err(db)? {
                return Err(Error::user(
                    "An original deposit or payment item has another settlement.",
                ));
            }
            reconcile_lines(tx, &pair).await?;
        }
    }
    if found.is_empty() || found != payments.ids().into_iter().collect() {
        return Err(Error::validation(
            "The original posted deposit no longer covers exactly this batch.",
        ));
    }
    batch
        .write_base(
            tx,
            RawVals::new().set_cell("state", Cell::Str("reconciled".into())),
        )
        .await?;
    line.write_base(
        tx,
        RawVals::new().set_cell("is_reconciled", Cell::Bool(true)),
    )
    .await
}

pub(super) async fn reopen(tx: &mut Transaction, items: &[i64]) -> Result<()> {
    let rows = tx.query(
        "SELECT l.id,l.matched_batch_id,l.statement_id,coalesce(s.state,'open')='posted'
        FROM account_bank_statement_line l LEFT JOIN account_bank_statement s ON s.id=l.statement_id
        WHERE l.is_reconciled AND EXISTS (
            SELECT FROM account_bank_batch_item b WHERE b.statement_line_id=l.id AND (b.payment_item_id=ANY($1) OR b.deposit_item_id=ANY($1))
            AND NOT EXISTS (SELECT FROM account_partial_reconcile r WHERE r.debit_move_id=b.payment_item_id AND r.credit_move_id=b.deposit_item_id))
        ORDER BY l.id FOR UPDATE OF l",
        &[&items],
    ).await?;
    if rows.is_empty() {
        return Ok(());
    }
    let mut lines = Vec::new();
    let mut batches = Vec::new();
    let mut statements = BTreeSet::new();
    for r in rows {
        if r.try_get::<_, bool>(3).map_err(db)? {
            return Err(Error::user(
                "Reopen the bank statement before removing a batch deposit match.",
            ));
        }
        lines.push(r.try_get::<_, i64>(0).map_err(db)?);
        batches.push(r.try_get::<_, i64>(1).map_err(db)?);
        if let Some(id) = r.try_get::<_, Option<i64>>(2).map_err(db)? {
            statements.insert(id);
        }
    }
    let env = tx.env().clone();
    let bank = env.records("account.bank.statement.line")?.browse(lines)?;
    let groups = env.records("account.batch.payment")?.browse(batches)?;
    bank.write_base(
        tx,
        RawVals::new().set_cell("is_reconciled", Cell::Bool(false)),
    )
    .await?;
    groups
        .write_base(
            tx,
            RawVals::new().set_cell("state", Cell::Str("sent".into())),
        )
        .await?;
    for &id in &statements {
        refresh_statement_totals(tx, id).await?;
    }
    tx.invalidate_records(
        &env.records("account.bank.statement")?.browse(statements)?,
        Some(&["is_complete", "unreconciled_count", "balance_end"]),
    )
    .await
}
