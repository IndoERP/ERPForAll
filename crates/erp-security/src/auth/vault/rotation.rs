// SPDX-License-Identifier: MIT OR Apache-2.0
//! The operator receives new recovery and admission codes once, when enqueue commits. The
//! worker publishes their wrapped copies and the new epoch in the same transaction as resealing.
use super::*;
use erp_orm::{
    BoxFuture,
    jobs::{
        ChunkResult, EnqueueRequest, HandlerRef, JobContext, JobError, JobHandler, JobKindDecl,
        RunOutcome, TimeoutClass,
    },
};

const KIND: &str = "base.vault_rotate";
struct Rotation;
pub(crate) const fn rotation_kind() -> JobKindDecl {
    JobKindDecl::new("base", KIND, HandlerRef::Native(&Rotation))
        .timeouts(TimeoutClass::Maintenance)
        .max_attempts(3)
}

fn identity(
    db: &str,
    name: &str,
    uid: i64,
    sid: &str,
    job: &str,
    epoch: i64,
    expiry: i64,
) -> String {
    format!("v1/{db}/{name}/{epoch}/{uid}/{sid}/{job}/{expiry}")
}

impl Ceremony<'_> {
    pub(super) async fn queue_rotation(
        &self,
        tx: &mut Transaction,
        phrase: &str,
    ) -> Result<VaultReply> {
        let old = self.opened(tx).await?;
        let name = self.vault;
        let uid = self.uid.get();
        let epoch = self
            .epoch
            .checked_add(1)
            .ok_or_else(|| Error::validation("Vault epoch exhausted."))?;
        let mut result = VaultReply::success();
        result.epoch = Some(epoch);
        tx.execute(
            "DELETE FROM erp_vault_rotation WHERE vault=$1 AND expires_at<=clock_timestamp()",
            &[&name],
        )
        .await?;
        let existing = tx
            .query(
                "SELECT job_uuid::text,uid FROM erp_vault_rotation WHERE vault=$1",
                &[&name],
            )
            .await?;
        if let Some(row) = existing.first() {
            if column::<i64>(row, 1)? != uid {
                return Err(Error::validation(
                    "Another steward already queued this rotation.",
                ));
            }
            result.job_id = Some(column(row, 0)?);
            return Ok(result);
        }
        let next = wrap::random::<32>()?;
        let (salt, member) = self.member_copy(tx, epoch, &next, phrase).await?;
        let (code, recovery) = self.recovery(epoch, &next)?;
        let job = tx
            .enqueue(&tx.env(), EnqueueRequest::new(KIND))
            .await?
            .job()
            .uuid()
            .to_string();
        let time = tx
            .query(
                "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint+900",
                &[],
            )
            .await?;
        let expiry: i64 = column(first(&time)?, 0)?;
        let sid = self.sid.to_text();
        let binding = identity(&self.db, name, uid, &sid, &job, self.epoch, expiry);
        let mut keys = Zeroizing::new(Vec::with_capacity(64));
        keys.extend_from_slice(old.as_slice());
        keys.extend_from_slice(next.as_slice());
        let ticket = wrap::node_keys()?.seal("ir.vault.rotation", &binding, &keys)?;
        tx.execute("INSERT INTO erp_vault_rotation(vault,uid,epoch,job_uuid,session_id,expires_at,ticket,member_salt,member_copy,recovery)
            VALUES($1,$2,$3,$4::text::uuid,$5::text::uuid,to_timestamp($6::bigint),$7,$8,$9,$10)",&[&name,&uid,&self.epoch,&job,&sid,&expiry,&ticket,&salt.as_slice(),&member,&recovery]).await?;
        let others = tx
            .query(
                "SELECT uid FROM erp_vault_member WHERE vault=$1 AND uid<>$2 ORDER BY uid",
                &[&name, &uid],
            )
            .await?;
        for row in &others {
            let other = column(row, 0)?;
            if let Err(error) = self.eligible(tx, other).await {
                if error.kind() == erp_fields::ErrorKind::Access {
                    continue;
                }
                return Err(error);
            }
            let (code, wrapped) = self.invitation(epoch, &next, other)?;
            tx.execute(
                "INSERT INTO erp_vault_rotation_invite(vault,uid,wrapped) VALUES($1,$2,$3)",
                &[&name, &other, &wrapped],
            )
            .await?;
            result.invitations.push(Invitation {
                user: other,
                code: code.to_string(),
            });
        }
        result.job_id = Some(job);
        result.recovery_code = Some(code.to_string());
        Ok(result)
    }
}

impl JobHandler for Rotation {
    fn run<'a>(
        &'a self,
        ctx: &'a mut JobContext<'_>,
    ) -> BoxFuture<'a, std::result::Result<RunOutcome, JobError>> {
        Box::pin(async move {
            let job = ctx.job().uuid();
            ctx.chunk(move |tx| {
                Box::pin(async move {
                    rotate(tx, &job.to_string()).await?;
                    Ok(ChunkResult::done((), 1))
                })
            })
            .await?;
            Ok(RunOutcome::Done)
        })
    }
}

async fn rotate(tx: &mut Transaction, job: &str) -> Result<()> {
    erp_orm::lock_access_protection(tx).await?;
    tx.query(
        "SELECT pg_advisory_xact_lock(hashtextextended('erpforall.vault.lifecycle',0))",
        &[],
    )
    .await?;
    let names = tx
        .query(
            "SELECT vault FROM erp_vault_rotation WHERE job_uuid=$1::text::uuid",
            &[&job],
        )
        .await?;
    let name: &str = column(first(&names)?, 0)?;
    tx.query(
        "SELECT pg_advisory_xact_lock(hashtextextended('erpforall.vault:'||$1::text,0))",
        &[&name],
    )
    .await?;
    let decl = tx.registry().vault(name).ok_or_else(denied)?;
    let (steward, member_group) = (decl.steward_group, decl.member_group);
    let env = tx.env();
    if env.principal().kind() != erp_orm::PrincipalKind::User || env.principal().actor().is_some() {
        return Err(denied());
    }
    tx.audit_origin(AuditOrigin::Job)?;
    let uid = env.principal().subject().get();
    if !tx.has_group(&env, steward).await? || !tx.has_group(&env, member_group).await? {
        return Err(denied());
    }
    let rows=tx.query("SELECT r.epoch,r.session_id::text,extract(epoch FROM r.expires_at)::bigint,r.ticket,r.member_salt,r.member_copy,r.recovery,
            (SELECT value FROM ir_config_parameter WHERE key='database.uuid')
         FROM erp_vault_rotation r JOIN ir_vault v ON v.name=r.vault AND v.active AND v.epoch=r.epoch
         JOIN erp_session s ON s.id=r.session_id AND s.user_id=r.uid AND s.state='active' AND s.expires_at>clock_timestamp()
         JOIN erp_vault_session w ON w.session_id=s.id AND w.uid=r.uid AND w.vault=r.vault AND w.epoch=r.epoch AND w.expires_at>clock_timestamp()
         WHERE r.job_uuid=$1::text::uuid AND r.uid=$2 AND r.expires_at>clock_timestamp() FOR UPDATE OF v,s",&[&job,&uid]).await?;
    let row = first(&rows)?;
    let prior: i64 = column(row, 0)?;
    let epoch = prior.checked_add(1).ok_or_else(denied)?;
    let sid: &str = column(row, 1)?;
    let expiry: i64 = column(row, 2)?;
    let ticket: &[u8] = column(row, 3)?;
    let salt: &[u8] = column(row, 4)?;
    let member: &[u8] = column(row, 5)?;
    let recovery: &[u8] = column(row, 6)?;
    let db: &str = column(row, 7)?;
    let clear = wrap::node_keys()?.open(
        "ir.vault.rotation",
        &identity(db, name, uid, sid, job, prior, expiry),
        ticket,
    )?;
    if clear.len() != 64 {
        return Err(denied());
    }
    let (old, new) = clear.split_at(32);
    let old = VaultKey::new(name, prior, old.try_into().map_err(|_| denied())?)?;
    let new = VaultKey::new(name, epoch, new.try_into().map_err(|_| denied())?)?;
    tx.execute(
        "UPDATE ir_vault SET epoch=$2,recovery=$3 WHERE name=$1",
        &[&name, &epoch, &recovery],
    )
    .await?;
    tx.reseal_vault(Some(&old), &new).await?;
    first(&tx.query("SELECT 1 FROM erp_vault_rotation r JOIN erp_session s ON s.id=r.session_id
        JOIN erp_vault_session w ON w.session_id=s.id AND w.uid=r.uid AND w.vault=r.vault
        WHERE r.job_uuid=$1::text::uuid AND r.expires_at>clock_timestamp() AND s.expires_at>clock_timestamp()
        AND w.expires_at>clock_timestamp()", &[&job]).await?)?;
    tx.execute("DELETE FROM erp_vault_invite WHERE vault=$1", &[&name])
        .await?;
    tx.execute("INSERT INTO erp_vault_invite(vault,uid,expires_at,wrapped)
        SELECT vault,uid,clock_timestamp()+interval '15 minutes',wrapped FROM erp_vault_rotation_invite WHERE vault=$1",&[&name]).await?;
    // Removing the approval member also erases this job ticket and its pending invitations.
    tx.execute("DELETE FROM erp_vault_member WHERE vault=$1", &[&name])
        .await?;
    tx.execute(
        "INSERT INTO erp_vault_member(vault,uid,salt,wrapped) VALUES($1,$2,$3,$4)",
        &[&name, &uid, &salt, &member],
    )
    .await?;
    tx.query(
        "SELECT setval('erp_vault_change',pg_current_xact_id()::text::bigint,true)",
        &[],
    )
    .await?;
    tx.signal_bump(&SignalKey::Policy, SelfApplied::No).await?;
    tx.audit_auth(AuthEvent::VaultChanged {
        vault: name.to_owned(),
        operation: VaultOperation::Rotated,
        target: None,
    })?;
    Ok(())
}
