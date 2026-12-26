//! The contact of a user: who the user is wherever a record names a person, such as the author of a
//! message.

use erp_sdk::prelude::*;

/// The contact backing a user identity.
#[extend(ResUsers)]
pub struct ResUsersPartner {
    /// Every active user has one (`give_contacts`); an archived user from before may have none, and
    /// neither has the superuser. Deleting a linked contact is restricted. This is not
    /// self-writable, and later changes of the user's name or email address do not reach the contact.
    #[field(
        many2one,
        comodel = "res.partner",
        ondelete = "restrict",
        index = true,
        copy = false
    )]
    pub partner_id: Option<RecId>,
}

/// Give each active user of `users` without a contact one of their own, with the user's name and
/// email address. It belongs to no company, since a user can work in several.
pub(crate) async fn give_contacts(users: &Records, tx: &mut Transaction) -> Result<()> {
    tx.flush_model(users.model_id()).await?;
    let rows = tx
        .query(
            // a contact refuses a blank name
            "SELECT id, COALESCE(NULLIF(btrim(name), ''), login), email FROM res_users \
             WHERE id = ANY($1) AND active AND partner_id IS NULL ORDER BY id",
            &[&users.ids()],
        )
        .await?;
    // whoever may make the user may make the contact; the defaults for contacts made by hand stay out
    let env = users.env().sudo(true).without_default_overrides();
    for rows in rows.chunks(1000) {
        let mut ids: Vec<i64> = Vec::with_capacity(rows.len());
        let mut vals = Vec::with_capacity(rows.len());
        for row in rows {
            let decode = |error| Error::db(format!("user without a contact: {error}"));
            let name: String = row.try_get(1).map_err(decode)?;
            let email: Option<String> = row.try_get(2).map_err(decode)?;
            ids.push(row.try_get(0).map_err(decode)?);
            vals.push(
                RawVals::new()
                    .set_cell("name", Cell::Str(name.into()))
                    .set_cell("email", email.map_or(Cell::Null, |e| Cell::Str(e.into()))),
            );
        }
        let contacts = env.records("res.partner")?.create(tx, vals).await?;
        // works the language out now; later that would need the caller's right to read languages
        contacts.cells(tx, "lang").await?;
        let contacts = contacts.ids();
        if contacts.len() != ids.len() {
            return Err(Error::programming(format!(
                "{} contacts created for {} users",
                contacts.len(),
                ids.len()
            )));
        }
        for (user, contact) in ids.into_iter().zip(contacts) {
            // `write` asks for authority over the account, as for a change of who the user is
            env.records("res.users")?
                .browse([user])?
                .write_base(tx, RawVals::new().set_cell("partner_id", Cell::Id(contact)))
                .await?;
        }
    }
    Ok(())
}
