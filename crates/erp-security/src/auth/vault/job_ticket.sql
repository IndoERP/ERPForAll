CREATE TABLE IF NOT EXISTS erp_vault_job_ticket (
  job_uuid uuid PRIMARY KEY REFERENCES erp_job(job_uuid) ON DELETE CASCADE,
  vault text NOT NULL,
  uid bigint NOT NULL,
  epoch bigint NOT NULL CHECK(epoch > 0),
  expires_at bigint NOT NULL,
  envelope bytea NOT NULL,
  FOREIGN KEY(vault,uid) REFERENCES erp_vault_member(vault,uid) ON DELETE CASCADE
);
REVOKE ALL ON erp_vault_job_ticket FROM PUBLIC;
-- Reapers and workers both retain terminal dead letters. Discard their tickets immediately.
CREATE OR REPLACE FUNCTION erp_drop_dead_vault_job_ticket() RETURNS trigger
LANGUAGE plpgsql SET search_path TO pg_catalog AS $$
BEGIN
  EXECUTE format('DELETE FROM %I.erp_vault_job_ticket WHERE job_uuid=$1',TG_TABLE_SCHEMA)
    USING NEW.job_uuid;
  RETURN NEW;
END;
$$;
CREATE OR REPLACE TRIGGER erp_drop_dead_vault_job_ticket AFTER UPDATE OF state ON erp_job
FOR EACH ROW WHEN (NEW.state='dead' AND OLD.state <> 'dead')
EXECUTE FUNCTION erp_drop_dead_vault_job_ticket();
