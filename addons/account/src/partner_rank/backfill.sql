-- SPDX-License-Identifier: MIT OR Apache-2.0
WITH counts AS (
    SELECT t.partner_id, m.company_id::text AS company,
           count(*) FILTER (WHERE m.move_type IN ('out_invoice','out_refund'))::int4 AS customers,
           count(*) FILTER (WHERE m.move_type IN ('in_invoice','in_refund'))::int4 AS vendors
    FROM account_move m
    JOIN res_partner p ON p.id = m.partner_id
    CROSS JOIN LATERAL (VALUES (p.id), (NULLIF(p.commercial_partner_id, p.id))) t(partner_id)
    WHERE m.state = 'posted'
      AND t.partner_id IS NOT NULL
      AND m.move_type IN ('out_invoice','out_refund','in_invoice','in_refund')
    GROUP BY t.partner_id, m.company_id
), company_maps AS (
    SELECT partner_id,
           jsonb_object_agg(company, customers) FILTER (WHERE customers > 0) AS customers,
           jsonb_object_agg(company, vendors) FILTER (WHERE vendors > 0) AS vendors
    FROM counts GROUP BY partner_id
), desired AS (
    SELECT p.id, COALESCE(m.customers, '{}'::jsonb) AS customers,
           COALESCE(m.vendors, '{}'::jsonb) AS vendors
    FROM res_partner p LEFT JOIN company_maps m ON m.partner_id = p.id
)
UPDATE res_partner p
SET customer_rank = d.customers, supplier_rank = d.vendors
FROM desired d
WHERE p.id = d.id AND (COALESCE(p.customer_rank, '{}'::jsonb) <> d.customers
                    OR COALESCE(p.supplier_rank, '{}'::jsonb) <> d.vendors)
RETURNING p.id::int8
