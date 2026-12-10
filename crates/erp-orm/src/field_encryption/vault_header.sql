-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Installed by the schema owner. The runtime calls this as its regular database role.
CREATE OR REPLACE FUNCTION public.erp_vault_accepts_envelope(vault text, envelope bytea)
RETURNS boolean LANGUAGE plpgsql VOLATILE SECURITY INVOKER SET search_path = pg_catalog AS $$
DECLARE
    epoch_now bigint;
    changed xid8;
    key_id bytea;
    prefix bytea;
BEGIN
    IF NOT pg_try_advisory_xact_lock_shared(hashtextextended('erpforall.vault:' || vault, 0)) THEN
        RETURN false;
    END IF;
    changed := pg_sequence_last_value(to_regclass('public.erp_vault_change'))::text::xid8;
    IF changed IS NOT NULL AND changed IS DISTINCT FROM pg_current_xact_id_if_assigned()
       AND NOT pg_visible_in_snapshot(changed, pg_current_snapshot()) THEN
        RETURN false;
    END IF;
    IF envelope IS NULL THEN RETURN true; END IF;
    IF to_regclass('public.ir_vault') IS NOT NULL THEN
        SELECT v.epoch INTO epoch_now FROM public.ir_vault AS v WHERE v.name = vault AND v.active;
    END IF;
    IF octet_length(envelope) < 45 OR substring(envelope FROM 1 FOR 3) <> decode('454601','hex') THEN
        RETURN false;
    END IF;
    IF epoch_now IS NULL THEN
        RETURN get_byte(envelope,3) BETWEEN 1 AND 32 AND get_byte(envelope,4) <> 33
               AND octet_length(envelope) >= 44 + get_byte(envelope,3);
    END IF;
    key_id := convert_to('!' || left(encode(sha256(convert_to(vault,'UTF8')),'hex'),6)
                       || '.' || to_hex(epoch_now), 'UTF8');
    prefix := decode('454601','hex') || set_byte(decode('00','hex'),0,octet_length(key_id)) || key_id;
    RETURN substring(envelope FROM 1 FOR octet_length(prefix)) = prefix
           AND octet_length(envelope) >= octet_length(prefix) + 40;
END
$$
