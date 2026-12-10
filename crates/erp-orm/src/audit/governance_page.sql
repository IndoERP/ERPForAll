-- A page never returns the stored event document. Each admitted kind has its own fixed numeric
-- or enumerated projection; other authentication events are never exposed by this interface.
SELECT a.id, e.ord, jsonb_build_object(
    'entry', a.id, 'event_index', e.ord,
    'at', to_char(a.create_date AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
    'subject', a.subject_id, 'actor_id', a.actor_id, 'delegating_user', a.delegating_user_id,
    'event', e.v->>'event'
) || CASE e.v->>'event'
    WHEN 'membership.changed' THEN jsonb_build_object(
        'user',(e.v->>'user')::bigint,'group',(e.v->>'group')::bigint,'granted',(e.v->>'granted')::boolean)
    WHEN 'policy.changed' THEN jsonb_build_object(
        'row',(e.v->>'row')::bigint,'field_access',(e.v->>'field_access')::boolean,
        'operation',CASE e.v->>'operation' WHEN 'create' THEN 'create' WHEN 'write' THEN 'write' WHEN 'unlink' THEN 'unlink' END)
    WHEN 'protection.switched' THEN jsonb_build_object('enabled',(e.v->>'enabled')::boolean)
END
FROM erp_event.ir_audit_entry a CROSS JOIN LATERAL jsonb_array_elements(a.events) WITH ORDINALITY e(v,ord)
WHERE a.create_date >= ($1::text::date::timestamp AT TIME ZONE 'UTC')
  AND a.create_date < (($1::text::date + 1)::timestamp AT TIME ZONE 'UTC')
  AND (a.id,e.ord) < ($2::bigint,$3::bigint)
  AND a.outcome = 'committed' AND e.v->>'type' = 'access'
  AND e.v->>'event' IN ('membership.changed','policy.changed','protection.switched')
ORDER BY a.id DESC,e.ord DESC LIMIT 51
