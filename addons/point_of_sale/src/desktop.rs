// SPDX-License-Identifier: MIT OR Apache-2.0
//! Cashier-scoped reads and benefit operations for an online register.
use crate::{
    models::PosSession,
    operations::{response, session_env, state},
    wire::{amount, invalid, relation, text},
};
use erp_sdk::{Operation, prelude::*, serde_json::json};

fn identifier(code: &str) -> Result<()> {
    if code.is_empty()
        || code.len() > 96
        || code.trim() != code
        || code.chars().any(char::is_control)
    {
        Err(invalid("Enter the exact scanned code or reference."))
    } else {
        Ok(())
    }
}

fn check_receipt_scope(original: (i64, i64), current: (i64, i64)) -> Result<()> {
    if original != current || current.0 <= 0 || current.1 <= 0 {
        return Err(invalid(
            "Receipt unavailable in this register and currency.",
        ));
    }
    Ok(())
}

async fn active(this: &RecordSet<PosSession>, tx: &mut Transaction) -> Result<Records> {
    let session = this.ensure_one()?.as_records();
    let env = session_env(session, tx, false).await?;
    if session.cell(tx, "cashier_id").await? != Cell::Id(env.uid())
        || state(session, tx).await? != "open"
    {
        return Err(invalid("Use the assigned cashier's open shift."));
    }
    Ok(session.with_env(env))
}

async fn membership_program(session: &Records, tx: &mut Transaction) -> Result<i64> {
    let cfg = session.related(tx, "config_id").await?;
    relation(cfg.cell(tx, "membership_program_id").await?)
        .map_err(|_| invalid("This register has no membership program."))
}

async fn valid_card(session: &Records, tx: &mut Transaction, card: &Records) -> Result<i64> {
    card.check_access(tx, Operation::Read).await?;
    if relation(card.cell(tx, "program_id").await?)? != membership_program(session, tx).await? {
        return Err(invalid(
            "Card unavailable in this register's membership program.",
        ));
    }
    let currency = relation(session.cell(tx, "currency_id").await?)?;
    card.call(tx, "_pos_validate_v1", (currency,)).await
}

#[methods(PosSession, addon = "point_of_sale")]
impl PosSession {
    #[method]
    #[rpc(effect=read)]
    async fn desktop_member_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        code: String,
    ) -> Result<Value> {
        identifier(&code)?;
        let session = active(this, tx).await?;
        let program = membership_program(&session, tx).await?;
        let cards = session
            .env()
            .records("membership.card")?
            .search_with(
                tx,
                &(Domain::condition("program_id", Operator::Eq, program)?
                    & Domain::condition("name", Operator::Eq, code.as_str())?
                    & Domain::condition("active", Operator::Eq, true)?),
                &SearchOptions::new().limit(2),
            )
            .await?;
        if cards.len() != 1 {
            return Err(invalid(
                "No unique active card with this code in the register's program.",
            ));
        }
        let partner = valid_card(&session, tx, &cards).await?;
        let owner = session.env().records("res.partner")?.browse([partner])?;
        Ok(response(json!({
            "id": cards.int()?,
            "code": code,
            "partner_id": partner,
            "partner_name": text(owner.cell(tx, "name").await?)?,
            "balance": amount(cards.cell(tx, "balance").await?)?.to_string(),
        })))
    }

    #[method]
    #[rpc(effect=write)]
    async fn desktop_reserve_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        code: String,
        reference: String,
        amount: String,
    ) -> Result<Value> {
        identifier(&reference)?;
        tx.savepoint(async |tx| {
            let session = active(this, tx).await?;
            let program = membership_program(&session, tx).await?;
            let model = session.env().records("membership.voucher")?;
            let id: i64 = model
                .call(tx, "reserve_v1", (code, reference.clone(), amount.clone()))
                .await?;
            let voucher = model.browse([id])?;
            if voucher.cell(tx, "program_id").await? != Cell::Id(program) {
                return Err(invalid("Voucher is outside this register's program."));
            }
            Ok(response(
                json!({"voucher_id":id,"reference":reference,"amount":amount}),
            ))
        })
        .await
    }

    #[method]
    #[rpc(effect=write)]
    async fn desktop_release_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        voucher_id: i64,
        reference: String,
    ) -> Result<Value> {
        identifier(&reference)?;
        let session = active(this, tx).await?;
        let voucher = session
            .env()
            .records("membership.voucher")?
            .browse([voucher_id])?;
        if voucher.cell(tx, "program_id").await?
            != Cell::Id(membership_program(&session, tx).await?)
        {
            return Err(invalid("Voucher is outside this register's program."));
        }
        let _: () = voucher.call(tx, "release_v1", (reference,)).await?;
        Ok(response(json!({"released":true})))
    }

    #[method]
    #[rpc(effect=write)]
    async fn desktop_redeem_points_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        member_id: i64,
        points: i64,
        reference: String,
    ) -> Result<Value> {
        identifier(&reference)?;
        tx.savepoint(async |tx| {
            let session = active(this, tx).await?;
            let card = session
                .env()
                .records("membership.card")?
                .browse([member_id])?;
            valid_card(&session, tx, &card).await?;
            let entry_id: i64 = card
                .call(tx, "redeem_voucher_v1", (reference.clone(), points))
                .await?;
            let entry = session
                .env()
                .records("membership.entry")?
                .browse([entry_id])?;
            let voucher = entry.related(tx, "voucher_id").await?;
            let code: String = voucher
                .call(tx, "_pos_issued_code_v1", (reference,))
                .await?;
            Ok(response(json!({
                "entry_id": entry_id,
                "voucher_id": voucher.int()?,
                "code": code,
                "amount": amount(voucher.cell(tx, "issued").await?)?.to_string()
            })))
        })
        .await
    }

    /// Recover the bearer code for a previously acked redemption without storing it in the branch journal.
    #[method]
    #[rpc(effect=read)]
    async fn desktop_issued_voucher_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        entry_id: i64,
        voucher_id: i64,
        reference: String,
    ) -> Result<Value> {
        identifier(&reference)?;
        let session = this.ensure_one()?.as_records();
        let env = session_env(session, tx, false).await?;
        if session.cell(tx, "cashier_id").await? != Cell::Id(env.uid()) {
            return Err(Error::access("Use the issuing cashier's shift."));
        }
        let voucher = env.records("membership.voucher")?.browse([voucher_id])?;
        let entry = env.records("membership.entry")?.browse([entry_id])?;
        if entry.cell(tx, "voucher_id").await? != Cell::Id(voucher_id)
            || entry.cell(tx, "create_uid").await? != Cell::Id(env.uid())
            || entry.cell(tx, "name").await? != Cell::Str(reference.clone().into())
            || voucher.cell(tx, "program_id").await?
                != Cell::Id(membership_program(session, tx).await?)
        {
            return Err(invalid("Voucher does not belong to this redemption."));
        }
        let code: String = voucher
            .call(tx, "_pos_issued_code_v1", (reference,))
            .await?;
        Ok(response(
            json!({"entry_id":entry_id,"voucher_id":voucher_id,"code":code,"amount":amount(voucher.cell(tx,"issued").await?)?.to_string()}),
        ))
    }

    #[method]
    #[rpc(effect=read)]
    async fn desktop_receipt_v1(
        this: &RecordSet<PosSession>,
        tx: &mut Transaction,
        order_id: i64,
    ) -> Result<Value> {
        let session = active(this, tx).await?;
        let order = session.env().records("pos.order")?.browse([order_id])?;
        order.check_access(tx, Operation::Read).await?;
        let original = order.related(tx, "session_id").await?;
        check_receipt_scope(
            (
                relation(original.cell(tx, "config_id").await?)?,
                relation(order.cell(tx, "currency_id").await?)?,
            ),
            (
                relation(session.cell(tx, "config_id").await?)?,
                relation(session.cell(tx, "currency_id").await?)?,
            ),
        )?;
        let mut lines = Vec::new();
        for line in order.related(tx, "line_ids").await?.iter() {
            lines.push(json!({
                "line_id": line.int()?,
                "product_id": relation(line.cell(tx, "product_id").await?)?,
                "name": text(line.cell(tx, "name").await?)?,
                "qty": amount(line.cell(tx, "qty").await?)?.to_string(),
                "returned_qty": amount(line.cell(tx, "returned_qty").await?)?.to_string(),
                "unit_price": amount(line.cell(tx, "unit_price").await?)?.to_string(),
                "total": amount(line.cell(tx, "total").await?)?.to_string(),
            }));
        }
        Ok(response(json!({
            "order_id": order_id,
            "receipt": text(order.cell(tx, "name").await?)?,
            "state": state(&order, tx).await?,
            "total": amount(order.cell(tx,"total").await?)?.to_string(),
            "change": amount(order.cell(tx,"change").await?)?.to_string(),
            "lines": lines,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_receipt_is_bound_to_both_register_and_currency() {
        assert!(check_receipt_scope((4, 2), (4, 2)).is_ok());
        assert!(check_receipt_scope((5, 2), (4, 2)).is_err());
        assert!(check_receipt_scope((4, 1), (4, 2)).is_err());
        assert!(check_receipt_scope((0, 0), (0, 0)).is_err());
    }
    #[test]
    fn scan_identifiers_are_exact_and_bounded() {
        assert!(identifier("000123").is_ok());
        for code in ["", " 000123", "token\nnext"] {
            assert!(identifier(code).is_err());
        }
        assert!(identifier(&"x".repeat(97)).is_err());
    }
}
