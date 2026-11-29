-- SPDX-License-Identifier: MIT OR Apache-2.0
WITH counts AS (
    SELECT t.partner_id, m.company_id::text AS company,
           count(*) FILTER (WHERE m.move_type IN ('out_invoice','out_refund'))::int4 AS customers,
           count(*) FILTER (WHERE m.move_type IN ('in_invoice','in_refund'))::int4 AS vendors
    FROM account_move m
    JOIN res_partner p ON p.id = m.partner_id
    CROSS JOIN LATERAL (VALUES (p.id), (NULLIF(p.commercial_partner_id, p.id))) t(partner_id)
    WHERE m.id = ANY($1::int8[])
      AND t.partner_id IS NOT NULL
      AND m.move_type IN ('out_invoice','out_refund','in_invoice','in_refund')
    GROUP BY t.partner_id, m.company_id
), deltas AS (
    SELECT c.partner_id,
           jsonb_object_agg(c.company, COALESCE((p.customer_rank ->> c.company)::int4, 0) + c.customers)
               FILTER (WHERE c.customers > 0) AS customers,
           jsonb_object_agg(c.company, COALESCE((p.supplier_rank ->> c.company)::int4, 0) + c.vendors)
               FILTER (WHERE c.vendors > 0) AS vendors
    FROM counts c JOIN res_partner p ON p.id = c.partner_id
    GROUP BY c.partner_id
)
UPDATE res_partner p
SET customer_rank = COALESCE(p.customer_rank, '{}'::jsonb) || COALESCE(d.customers, '{}'::jsonb),
    supplier_rank = COALESCE(p.supplier_rank, '{}'::jsonb) || COALESCE(d.vendors, '{}'::jsonb)
FROM deltas d
WHERE p.id = d.partner_id
RETURNING p.id::int8
