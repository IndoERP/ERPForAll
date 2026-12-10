CREATE TABLE IF NOT EXISTS ir_vault (
  name text PRIMARY KEY, epoch bigint NOT NULL CHECK(epoch>0),
  active boolean NOT NULL, recovery bytea NOT NULL
);
CREATE TABLE IF NOT EXISTS erp_vault_member (
  vault text NOT NULL REFERENCES ir_vault(name) ON DELETE CASCADE,
  uid bigint NOT NULL REFERENCES res_users(id) ON DELETE CASCADE,
  salt bytea NOT NULL CHECK(octet_length(salt)=16), wrapped bytea NOT NULL,
  PRIMARY KEY(vault,uid)
);
CREATE INDEX IF NOT EXISTS erp_vault_member_user ON erp_vault_member(uid);
CREATE TABLE IF NOT EXISTS erp_vault_invite (
  vault text NOT NULL REFERENCES ir_vault(name) ON DELETE CASCADE,
  uid bigint NOT NULL REFERENCES res_users(id) ON DELETE CASCADE,
  expires_at timestamptz NOT NULL, wrapped bytea NOT NULL, PRIMARY KEY(vault,uid)
);
CREATE TABLE IF NOT EXISTS erp_vault_session (
  vault text NOT NULL, uid bigint NOT NULL, epoch bigint NOT NULL CHECK(epoch>0),
  session_id uuid NOT NULL REFERENCES erp_session(id) ON DELETE CASCADE,
  expires_at timestamptz NOT NULL, wrapped bytea NOT NULL,
  PRIMARY KEY(session_id,vault),
  FOREIGN KEY(vault,uid) REFERENCES erp_vault_member(vault,uid) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS erp_vault_attempt (
  vault text NOT NULL REFERENCES ir_vault(name) ON DELETE CASCADE,
  uid bigint NOT NULL REFERENCES res_users(id) ON DELETE CASCADE,
  since timestamptz NOT NULL, attempts integer NOT NULL CHECK(attempts>0), PRIMARY KEY(vault,uid)
);
REVOKE ALL ON ir_vault, erp_vault_member, erp_vault_invite, erp_vault_session, erp_vault_attempt FROM PUBLIC;
-- Unlike an MVCC row, this watermark is readable in a read-only repeatable-read request
-- even when a credential mutation committed after its snapshot was taken.
CREATE SEQUENCE IF NOT EXISTS erp_vault_change AS bigint;
REVOKE ALL ON SEQUENCE erp_vault_change FROM PUBLIC;

CREATE TABLE IF NOT EXISTS erp_vault_rotation (
  vault text PRIMARY KEY, uid bigint NOT NULL, epoch bigint NOT NULL CHECK(epoch>0),
  job_uuid uuid UNIQUE NOT NULL REFERENCES erp_job(job_uuid) ON DELETE CASCADE,
  session_id uuid NOT NULL REFERENCES erp_session(id) ON DELETE CASCADE,
  expires_at timestamptz NOT NULL,
  ticket bytea NOT NULL, member_salt bytea NOT NULL CHECK(octet_length(member_salt)=16),
  member_copy bytea NOT NULL, recovery bytea NOT NULL,
  FOREIGN KEY(vault,uid) REFERENCES erp_vault_member(vault,uid) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS erp_vault_rotation_invite (
  vault text NOT NULL REFERENCES erp_vault_rotation(vault) ON DELETE CASCADE,
  uid bigint NOT NULL REFERENCES res_users(id) ON DELETE CASCADE,
  wrapped bytea NOT NULL, PRIMARY KEY(vault,uid)
);
REVOKE ALL ON erp_vault_rotation, erp_vault_rotation_invite FROM PUBLIC;
CREATE OR REPLACE FUNCTION erp_drop_dead_vault_rotation() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog AS $$
BEGIN
  EXECUTE pg_catalog.format('DELETE FROM %I.erp_vault_rotation WHERE job_uuid=$1',TG_TABLE_SCHEMA)
    USING NEW.job_uuid;
  RETURN NEW;
END;
$$;
CREATE OR REPLACE TRIGGER erp_drop_dead_vault_rotation AFTER UPDATE OF state ON erp_job
FOR EACH ROW WHEN (NEW.state='dead' AND OLD.state<>'dead' AND NEW.kind='base.vault_rotate')
EXECUTE FUNCTION erp_drop_dead_vault_rotation();
