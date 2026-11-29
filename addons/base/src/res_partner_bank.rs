// SPDX-License-Identifier: MIT OR Apache-2.0
//! `res.partner.bank`: the bank accounts of a contact. A contact holds several accounts; the
//! account number is unique per contact once spaces and separators are removed
//! (`sanitized_account_number`). The bank is described on the account itself (`bank_name`,
//! `bank_bic`); there is no separate bank model.

use erp_sdk::prelude::*;

use crate::ResPartner;

/// The account number without spaces, dashes or other separators, in capitals: the form two
/// writings of one number share (`"be68 5390-0754"` and `"BE68 5390 0754"`).
pub fn sanitize_account_number(number: &str) -> String {
    number
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_uppercase)
        .collect()
}

/// `res.partner.bank`: a bank account of a contact.
#[model(
    name = "res.partner.bank",
    description = "Bank Account",
    order = "sequence, id",
    rec_name = "account_number",
    rec_names_search = ["account_number", "bank_name", "holder_name"],
    company_access = direct(field = "company_id", branch = "ancestor", empty = "allow"),
    company_match = "parent_of",
    keys = [key(
        name = "_unique_number",
        fields = ["partner_id", "sanitized_account_number"],
        message = "This partner already has a bank account with this number."
    )],
)]
pub struct ResPartnerBank {
    /// The account number as the bank writes it.
    #[field(char, required = true, string = "Account Number")]
    pub account_number: Option<Arc<str>>,
    /// The account number without separators, in capitals; the uniqueness key compares it.
    #[field(
        char,
        compute = "_compute_sanitized_account_number",
        store = true,
        readonly = true,
        string = "Sanitized Account Number"
    )]
    pub sanitized_account_number: Option<Arc<str>>,
    /// The number followed by the bank's name, when it has one.
    #[field(char, compute = "_compute_display_name")]
    pub display_name: Option<Arc<str>>,
    /// The name of the account holder, when it is not the contact's name.
    #[field(char, string = "Holder Name")]
    pub holder_name: Option<Arc<str>>,
    /// The contact that owns the account; its accounts go with it. The `_unique_number` key's
    /// index leads with this column, so it needs no index of its own.
    #[field(
        many2one,
        comodel = "res.partner",
        required = true,
        ondelete = "cascade",
        string = "Partner"
    )]
    pub partner_id: Option<RecId>,
    /// The bank's name.
    #[field(char, string = "Bank")]
    pub bank_name: Option<Arc<str>>,
    /// The bank's BIC (SWIFT code), stored in capitals.
    #[field(char, index = true, string = "BIC/SWIFT")]
    pub bank_bic: Option<Arc<str>>,
    /// The company the account is for, usable by its branches too; empty when every company may
    /// use it.
    #[field(
        many2one,
        comodel = "res.company",
        ondelete = "restrict",
        index = true,
        string = "Company"
    )]
    pub company_id: Option<RecId>,
    /// Order among the contact's accounts; the first one is proposed by default.
    #[field(integer, default = 10)]
    pub sequence: i32,
    /// Archived accounts are hidden without being removed.
    #[field(boolean, default = true)]
    pub active: bool,
}

/// The bank accounts of a contact.
#[extend(ResPartner)]
pub struct PartnerBankAccounts {
    /// The contact's bank accounts (archived ones are hidden unless `active_test` is off).
    #[field(
        one2many,
        comodel = "res.partner.bank",
        inverse_name = "partner_id",
        string = "Bank Accounts"
    )]
    pub bank_ids: Vec<RecId>,
}

/// A BIC is stored trimmed and in capitals; an empty one is no BIC.
fn normalise_bic(cell: &Cell) -> Result<Cell> {
    match cell {
        Cell::Str(text) => {
            let trimmed = text.trim();
            Ok(if trimmed.is_empty() {
                Cell::Null
            } else {
                Cell::Str(trimmed.to_uppercase().into())
            })
        }
        Cell::Null | Cell::Bool(false) => Ok(Cell::Null),
        other => Err(
            Error::validation(format!("The BIC/SWIFT code takes a text, not {other:?}."))
                .with_fields(["bank_bic"]),
        ),
    }
}

fn normalise_vals(vals: &mut RawVals) -> Result<()> {
    if let Some(cell) = vals.get("bank_bic") {
        let normalised = normalise_bic(cell)?;
        vals.insert("bank_bic".into(), normalised);
    }
    Ok(())
}

#[methods(ResPartnerBank, addon = "base")]
impl ResPartnerBank {
    /// Stores the BIC in capitals.
    #[method(override)]
    async fn create(
        this: &RecordSet<ResPartnerBank>,
        tx: &mut Transaction,
        mut vals_list: Vec<RawVals>,
        sup: Super,
    ) -> Result<Records> {
        for vals in &mut vals_list {
            normalise_vals(vals)?;
        }
        sup.call(tx, this.as_records(), (vals_list,)).await
    }

    /// Stores the BIC in capitals.
    #[method(override)]
    async fn write(
        this: &RecordSet<ResPartnerBank>,
        tx: &mut Transaction,
        mut vals: RawVals,
        sup: Super,
    ) -> Result<()> {
        normalise_vals(&mut vals)?;
        sup.call(tx, this.as_records(), (vals,)).await
    }

    #[compute(depends = ["account_number"])]
    fn _compute_sanitized_account_number(batch: &mut Batch<'_, ResPartnerBank>) -> Result<()> {
        for i in batch.indices() {
            let number = batch.get(i, ResPartnerBank::ACCOUNT_NUMBER)?;
            let sanitized = number
                .as_deref()
                .map(|n| Arc::<str>::from(sanitize_account_number(n)));
            batch.set(i, ResPartnerBank::SANITIZED_ACCOUNT_NUMBER, sanitized)?;
        }
        Ok(())
    }

    #[compute(depends = ["account_number", "bank_name"])]
    fn _compute_display_name(batch: &mut Batch<'_, ResPartnerBank>) -> Result<()> {
        for i in batch.indices() {
            let number = batch.get(i, ResPartnerBank::ACCOUNT_NUMBER)?;
            let bank = batch.get(i, ResPartnerBank::BANK_NAME)?;
            let label = match (number.as_deref(), bank.as_deref()) {
                (Some(number), Some(bank)) if !bank.trim().is_empty() => {
                    Some(Arc::<str>::from(format!("{number} - {bank}")))
                }
                (number, _) => number.map(Arc::<str>::from),
            };
            batch.set(i, ResPartnerBank::DISPLAY_NAME, label)?;
        }
        Ok(())
    }

    /// An account number needs at least one letter or digit: separators alone identify nothing.
    #[constrains("account_number")]
    async fn _check_account_number(
        this: &RecordSet<ResPartnerBank>,
        tx: &mut Transaction,
    ) -> Result<()> {
        let numbers = this.mapped(tx, ResPartnerBank::ACCOUNT_NUMBER).await?;
        if numbers
            .iter()
            .any(|n| sanitize_account_number(n.as_deref().unwrap_or_default()).is_empty())
        {
            return Err(Error::validation(
                "Enter an account number with at least one letter or digit.",
            )
            .with_fields(["account_number"]));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::sanitize_account_number;

    #[test]
    fn sanitizing_keeps_letters_and_digits_in_capitals() {
        assert_eq!(
            sanitize_account_number("BE68 5390 0754 7034"),
            "BE68539007547034"
        );
        assert_eq!(
            sanitize_account_number("be68-5390-0754-7034"),
            "BE68539007547034"
        );
        assert_eq!(sanitize_account_number(" 0987.6543/21 "), "0987654321");
        assert_eq!(sanitize_account_number("---"), "");
    }
}
