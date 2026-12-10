// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
#[path = "rotation.rs"]
mod rotation;
use crate::auth::{Auth, CredentialOptions, SessionId, pool, session};
use erp_orm::{
    OperationIdentity,
    audit::{AuditOrigin, AuthEvent, VaultOperation},
    signal::{SelfApplied, SignalKey},
};
pub(crate) use rotation::rotation_kind;

struct Ceremony<'a> {
    vault: &'a str,
    db: String,
    epoch: i64,
    uid: UserId,
    sid: SessionId,
    session_key: wrap::Key,
    member: &'static str,
    pool: pool::PoolBinding,
}
fn column<'r, T: tokio_postgres::types::FromSql<'r>>(row: &'r Row, i: usize) -> Result<T> {
    row.try_get(i)
        .map_err(|_| Error::db("Invalid vault custody record."))
}
fn first(rows: &[Row]) -> Result<&Row> {
    rows.first().ok_or_else(denied)
}

impl Auth {
    /// Perform a custody operation in a newly verified current browser session. Codes leave only after commit.
    /// # Errors
    /// Refused credentials or authority, changed session or epoch, or a storage/cryptographic failure.
    pub async fn vault(&self, secret: &SessionSecret, request: VaultRequest) -> Result<VaultReply> {
        if !self.vault_schema {
            return Err(Error::validation(
                "Install the vault addon and synchronize its database schema first.",
            ));
        }
        let options = CredentialOptions::new().operation_identity(OperationIdentity::generate()?);
        let mut begun = self.begin_browser(secret, options, false).await?;
        let session = &begun.session;
        let tx = &mut begun.tx;
        tx.audit_origin(AuditOrigin::Auth)?;
        if session.via_previous() {
            return Err(denied());
        }
        let name = request.name();
        let declared = tx.registry().vault(name).ok_or_else(denied)?;
        let (member, steward) = (declared.member_group, declared.steward_group);
        // Serialize credentials with group membership changes. A repeatable-read transaction
        // whose snapshot predates a committed change to the fence must retry.
        let protected = erp_orm::lock_access_protection(tx).await?;
        if matches!(request, VaultRequest::Found { .. }) && !protected {
            return Err(Error::validation(
                "Founding a vault requires enabled access protection.",
            ));
        }
        let env = tx.env();
        if !matches!(request, VaultRequest::Lock { .. }) && !tx.has_group(&env, member).await? {
            return Err(denied());
        }
        if matches!(
            request,
            VaultRequest::Found { .. }
                | VaultRequest::Invite { .. }
                | VaultRequest::Revoke { .. }
                | VaultRequest::Recover { .. }
                | VaultRequest::Rotate { .. }
        ) && !tx.has_group(&env, steward).await?
        {
            return Err(denied());
        }
        let rows = tx
            .query(
                "SELECT value FROM ir_config_parameter WHERE key='database.uuid'",
                &[],
            )
            .await?;
        let db: String = column(first(&rows)?, 0)?;
        let uid = session.user();
        let id = session.id().to_text();
        let digest = session::hex(&secret.digest());
        tx.query(
            "SELECT pg_advisory_xact_lock(hashtextextended('erpforall.vault.lifecycle',0))",
            &[],
        )
        .await?;
        tx.query(
            "SELECT pg_advisory_xact_lock(hashtextextended('erpforall.vault:'||$1::text,0))",
            &[&name],
        )
        .await?;
        first(&tx.query("SELECT id FROM erp_session WHERE id=$1::text::uuid AND user_id=$2 AND sid_digest=decode($3,'hex') AND state='active' AND expires_at>clock_timestamp() FOR UPDATE",&[&id,&uid.get(),&digest]).await?)?;
        let rows = tx
            .query(
                "SELECT epoch FROM ir_vault WHERE name=$1 AND active FOR UPDATE",
                &[&name],
            )
            .await?;
        let epoch = match (rows.first(), &request) {
            (None, VaultRequest::Found { .. }) => 1,
            (Some(_), VaultRequest::Found { .. }) | (None, _) => return Err(denied()),
            (Some(row), _) => column(row, 0)?,
        };
        let protected_attempt = matches!(
            request,
            VaultRequest::Open { .. } | VaultRequest::Recover { .. } | VaultRequest::Redeem { .. }
        );
        if protected_attempt {
            let row=tx.query("INSERT INTO erp_vault_attempt(vault,uid,since,attempts) VALUES($1,$2,clock_timestamp(),1)
              ON CONFLICT(vault,uid) DO UPDATE SET attempts=CASE WHEN erp_vault_attempt.since<=clock_timestamp()-interval '15 minutes' THEN 1 ELSE erp_vault_attempt.attempts+1 END,
              since=CASE WHEN erp_vault_attempt.since<=clock_timestamp()-interval '15 minutes' THEN excluded.since ELSE erp_vault_attempt.since END
              WHERE erp_vault_attempt.attempts<5 OR erp_vault_attempt.since<=clock_timestamp()-interval '15 minutes' RETURNING 1",&[&name,&uid.get()]).await?;
            first(&row)?;
        }
        let ceremony = Ceremony {
            vault: name,
            db,
            epoch,
            uid,
            sid: session.id(),
            member,
            session_key: session_key(secret),
            pool: pool::for_env(&env),
        };
        let idle_limit = self
            .settings()
            .await?
            .settings()
            .max_inactivity()
            .as_secs_f64();
        let result = tx
            .savepoint(async |tx| {
                let result = ceremony.apply(tx, &request).await?;
                // Founding may reseal a large database. Do not deliver one-time codes to a
                // session that expired while the transaction held the custody fences.
                first(&tx.query("SELECT 1 FROM erp_session WHERE id=$1::text::uuid AND state='active'
                    AND expires_at>clock_timestamp() AND last_seen_at>clock_timestamp()-make_interval(secs=>$2::float8)",&[&id,&idle_limit]).await?)?;
                // All mutations use one writer lock. This nontransactional watermark may survive a
                // rollback: it can only refuse an older snapshot, never resurrect a grant.
                tx.query(
                    "SELECT setval('erp_vault_change', pg_current_xact_id()::text::bigint,true)",
                    &[],
                )
                .await?;
                Ok(result)
            })
            .await;
        match result {
            Ok(reply) => {
                if protected_attempt {
                    tx.execute(
                        "DELETE FROM erp_vault_attempt WHERE vault=$1 AND uid=$2",
                        &[&name, &uid.get()],
                    )
                    .await?;
                }
                tx.commit().await?;
                Ok(reply)
            }
            Err(e) if protected_attempt && e.kind() == erp_fields::ErrorKind::Access => {
                tx.audit_auth(AuthEvent::VaultChanged {
                    vault: name.to_owned(),
                    operation: VaultOperation::Refused,
                    target: None,
                })?;
                tx.commit().await?;
                Err(denied())
            }
            Err(e) => {
                tx.rollback().await?;
                Err(e)
            }
        }
    }
}

impl Ceremony<'_> {
    fn aad(&self, epoch: i64, purpose: &str, uid: i64, sid: &str) -> String {
        aad(&self.db, self.vault, epoch, purpose, uid, sid)
    }

    async fn member_copy(
        &self,
        tx: &mut Transaction,
        epoch: i64,
        key: &wrap::Key,
        phrase: &str,
    ) -> Result<([u8; 16], Vec<u8>)> {
        if !(12..=1024).contains(&phrase.len()) {
            return Err(Error::validation(
                "Choose a separate vault passphrase of 12 to 1024 bytes.",
            ));
        }
        let rows = tx
            .query(
                "SELECT password FROM res_users WHERE id=$1",
                &[&self.uid.get()],
            )
            .await?;
        if let Some(stored) =
            column::<Option<String>>(first(&rows)?, 0)?.filter(|stored| !stored.is_empty())
        {
            let hash = crate::auth::StoredHash::parse(&stored)
                .map_err(|_| Error::internal("Invalid login password hash."))?;
            let phrase = Zeroizing::new(phrase.to_owned());
            if self
                .pool
                .run(hash.memory_kib(), move || hash.verify(phrase.as_bytes()))
                .await
                .map_err(Error::from)?
                .map_err(|_| Error::internal("Failed to compare vault and login credentials."))?
            {
                return Err(Error::validation(
                    "Choose a vault passphrase different from the login password.",
                ));
            }
        }
        let salt = wrap::random::<16>()?;
        let kek = wrap::passphrase(&self.pool, phrase, *salt).await?;
        let wrapped = wrap::seal(
            &kek,
            &self.aad(epoch, "member", self.uid.get(), ""),
            key,
            true,
        )?;
        Ok((*salt, wrapped))
    }

    async fn save_member(
        &self,
        tx: &mut Transaction,
        epoch: i64,
        key: &wrap::Key,
        phrase: &str,
    ) -> Result<()> {
        let (salt, wrapped) = self.member_copy(tx, epoch, key, phrase).await?;
        tx.execute(
            "INSERT INTO erp_vault_member(vault,uid,salt,wrapped) VALUES($1,$2,$3,$4)
            ON CONFLICT(vault,uid) DO UPDATE SET salt=excluded.salt,wrapped=excluded.wrapped",
            &[&self.vault, &self.uid.get(), &salt.as_slice(), &wrapped],
        )
        .await?;
        Ok(())
    }
    async fn save_session(&self, tx: &mut Transaction, epoch: i64, key: &wrap::Key) -> Result<()> {
        let sid = self.sid.to_text();
        let wrapped = wrap::seal(
            &self.session_key,
            &self.aad(epoch, "session", self.uid.get(), &sid),
            key,
            false,
        )?;
        tx.execute("INSERT INTO erp_vault_session(vault,uid,epoch,session_id,expires_at,wrapped)
           VALUES($1,$2,$3,$4::text::uuid,clock_timestamp()+interval '15 minutes',$5)
           ON CONFLICT(session_id,vault) DO UPDATE SET epoch=excluded.epoch,wrapped=excluded.wrapped,expires_at=excluded.expires_at",
           &[&self.vault,&self.uid.get(),&epoch,&sid,&wrapped]).await?;
        Ok(())
    }
    async fn opened(&self, tx: &mut Transaction) -> Result<wrap::Key> {
        let id = self.sid.to_text();
        let rows=tx.query("SELECT wrapped FROM erp_vault_session WHERE vault=$1 AND epoch=$2 AND uid=$3 AND session_id=$4::text::uuid AND expires_at>clock_timestamp()",
            &[&self.vault,&self.epoch,&self.uid.get(),&id]).await?;
        wrap::open(
            &self.session_key,
            &self.aad(self.epoch, "session", self.uid.get(), &id),
            column(first(&rows)?, 0)?,
            false,
        )
    }
    async fn eligible(&self, tx: &mut Transaction, target: i64) -> Result<()> {
        let user = UserId::new(target).map_err(|_| denied())?;
        // Read effective membership directly: granting a vault invitation does not impersonate the user.
        let (module, name) = self.member.split_once('.').ok_or_else(denied)?;
        let rows=tx.query("WITH RECURSIVE groups(id) AS (
           SELECT gid FROM res_groups_users_rel WHERE uid=$1 UNION SELECT r.hid FROM res_groups_implied_rel r JOIN groups g ON r.gid=g.id)
           SELECT 1 FROM res_users u WHERE u.id=$1 AND u.active AND EXISTS(SELECT 1 FROM groups g JOIN ir_model_data x ON x.res_id=g.id WHERE x.model='res.groups' AND x.module=$2 AND x.name=$3)",
           &[&user.get(),&module,&name]).await?;
        first(&rows)?;
        Ok(())
    }
    fn invitation(
        &self,
        epoch: i64,
        key: &wrap::Key,
        target: i64,
    ) -> Result<(Zeroizing<String>, Vec<u8>)> {
        let code = wrap::new_code::<16>()?;
        let wrapped = wrap::seal(
            &wrap::derived("invite", code.as_bytes()),
            &self.aad(epoch, "invite", target, ""),
            key,
            true,
        )?;
        Ok((code, wrapped))
    }
    async fn invite(
        &self,
        tx: &mut Transaction,
        epoch: i64,
        key: &wrap::Key,
        target: i64,
    ) -> Result<String> {
        self.eligible(tx, target).await?;
        let (code, wrapped) = self.invitation(epoch, key, target)?;
        tx.execute("INSERT INTO erp_vault_invite(vault,uid,expires_at,wrapped)
         VALUES($1,$2,clock_timestamp()+interval '15 minutes',$3) ON CONFLICT(vault,uid) DO UPDATE SET expires_at=excluded.expires_at,wrapped=excluded.wrapped",
         &[&self.vault,&target,&wrapped]).await?;
        Ok(code.to_string())
    }
    fn recovery(&self, epoch: i64, key: &wrap::Key) -> Result<(Zeroizing<String>, Vec<u8>)> {
        let code = wrap::new_code::<32>()?;
        let wrapped = wrap::seal(
            &wrap::derived("recovery", code.as_bytes()),
            &self.aad(epoch, "recovery", 0, ""),
            key,
            true,
        )?;
        Ok((code, wrapped))
    }

    async fn apply(&self, tx: &mut Transaction, request: &VaultRequest) -> Result<VaultReply> {
        use VaultOperation as Event;
        use VaultRequest::*;
        let name = self.vault;
        let uid = self.uid.get();
        let mut reply = VaultReply::success();
        if matches!(
            request,
            Invite { .. } | Redeem { .. } | Revoke { .. } | Recover { .. }
        ) {
            tx.execute("DELETE FROM erp_vault_rotation WHERE vault=$1", &[&name])
                .await?;
        }
        let (event, target) = match request {
            Found { passphrase, .. } => {
                wrap::node_keys()?;
                let key = wrap::random::<32>()?;
                let (code, recovery) = self.recovery(1, &key)?;
                tx.execute(
                    "INSERT INTO ir_vault(name,epoch,active,recovery) VALUES($1,1,true,$2)",
                    &[&name, &recovery],
                )
                .await?;
                self.save_member(tx, 1, &key, passphrase).await?;
                tx.reseal_vault(None, &VaultKey::new(name, 1, *key)?)
                    .await?;
                self.save_session(tx, 1, &key).await?;
                tx.signal_bump(&SignalKey::Policy, SelfApplied::No).await?;
                reply.recovery_code = Some(code.to_string());
                (Event::Founded, None)
            }
            Open { passphrase, .. } => {
                if !(12..=1024).contains(&passphrase.len()) {
                    return Err(denied());
                }
                let rows = tx
                    .query(
                        "SELECT salt,wrapped FROM erp_vault_member WHERE vault=$1 AND uid=$2",
                        &[&name, &uid],
                    )
                    .await?;
                let row = first(&rows)?;
                let salt = column::<&[u8]>(row, 0)?.try_into().map_err(|_| denied())?;
                let kek = wrap::passphrase(&self.pool, passphrase, salt).await?;
                let key = wrap::open(
                    &kek,
                    &self.aad(self.epoch, "member", uid, ""),
                    column(row, 1)?,
                    true,
                )?;
                self.save_session(tx, self.epoch, &key).await?;
                (Event::Opened, None)
            }
            Lock { .. } => {
                tx.execute(
                    "DELETE FROM erp_vault_session WHERE vault=$1 AND session_id=$2::text::uuid",
                    &[&name, &self.sid.to_text()],
                )
                .await?;
                (Event::Locked, None)
            }
            Invite { target, .. } => {
                let key = self.opened(tx).await?;
                reply.code = Some(self.invite(tx, self.epoch, &key, *target).await?);
                (Event::Invited, Some(*target))
            }
            Revoke { target, .. } => {
                self.opened(tx).await?;
                let invites = tx
                    .execute(
                        "DELETE FROM erp_vault_invite WHERE vault=$1 AND uid=$2",
                        &[&name, target],
                    )
                    .await?;
                let members = tx
                    .execute(
                        "DELETE FROM erp_vault_member WHERE vault=$1 AND uid=$2",
                        &[&name, target],
                    )
                    .await?;
                if invites + members == 0 {
                    return Err(denied());
                }
                (Event::Revoked, Some(*target))
            }
            Redeem {
                code, passphrase, ..
            } => {
                let rows=tx.query("DELETE FROM erp_vault_invite WHERE vault=$1 AND uid=$2 AND expires_at>clock_timestamp() RETURNING wrapped",&[&name,&uid]).await?;
                let key = wrap::open(
                    &wrap::derived("invite", code.as_bytes()),
                    &self.aad(self.epoch, "invite", uid, ""),
                    column(first(&rows)?, 0)?,
                    true,
                )?;
                tx.execute(
                    "DELETE FROM erp_vault_member WHERE vault=$1 AND uid=$2",
                    &[&name, &uid],
                )
                .await?;
                self.save_member(tx, self.epoch, &key, passphrase).await?;
                self.save_session(tx, self.epoch, &key).await?;
                (Event::Redeemed, Some(uid))
            }
            Recover {
                code, passphrase, ..
            } => {
                let rows = tx
                    .query("SELECT recovery FROM ir_vault WHERE name=$1", &[&name])
                    .await?;
                let key = wrap::open(
                    &wrap::derived("recovery", code.as_bytes()),
                    &self.aad(self.epoch, "recovery", 0, ""),
                    column(first(&rows)?, 0)?,
                    true,
                )?;
                let (next, recovery) = self.recovery(self.epoch, &key)?;
                tx.execute(
                    "UPDATE ir_vault SET recovery=$2 WHERE name=$1",
                    &[&name, &recovery],
                )
                .await?;
                tx.execute(
                    "DELETE FROM erp_vault_invite WHERE vault=$1 AND uid=$2",
                    &[&name, &uid],
                )
                .await?;
                tx.execute(
                    "DELETE FROM erp_vault_member WHERE vault=$1 AND uid=$2",
                    &[&name, &uid],
                )
                .await?;
                self.save_member(tx, self.epoch, &key, passphrase).await?;
                self.save_session(tx, self.epoch, &key).await?;
                reply.recovery_code = Some(next.to_string());
                (Event::Recovered, Some(uid))
            }
            Rotate { passphrase, .. } => {
                reply = self.queue_rotation(tx, passphrase).await?;
                (Event::RotationQueued, None)
            }
        };
        tx.audit_auth(AuthEvent::VaultChanged {
            vault: name.to_owned(),
            operation: event,
            target,
        })?;
        Ok(reply)
    }
}
