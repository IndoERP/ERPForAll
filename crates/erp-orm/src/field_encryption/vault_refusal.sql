-- SPDX-License-Identifier: MIT OR Apache-2.0
CREATE OR REPLACE FUNCTION public.erp_refuse_vault_envelope()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER SET search_path = pg_catalog AS $$
BEGIN
    RAISE EXCEPTION 'Invalid envelope or stale writer for vault %', TG_ARGV[0]
        USING ERRCODE = '23514';
END
$$
