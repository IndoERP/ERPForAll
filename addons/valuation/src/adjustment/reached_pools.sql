-- The cost pools that a correction of this receipt can reach: its own, and through transfers and
-- production those of the goods that came out of it. An average pool passes it to every later issue.
WITH RECURSIVE reached(id) AS (
    SELECT $1::bigint
  UNION
    SELECT n.id FROM reached r JOIN stock_cost_distribution s ON s.id = r.id CROSS JOIN LATERAL (
        SELECT a.distribution_id FROM stock_cost_allocation a WHERE a.source_id = s.id
      UNION ALL
        SELECT d.id FROM stock_cost_distribution d
        WHERE s.quantity > 0 AND s.method IN ('average', 'periodic_average')
          AND d.company_id = s.company_id AND d.book_id = s.book_id AND d.product_id = s.product_id
          AND d.cost_site_id IS NOT DISTINCT FROM s.cost_site_id
          AND d.id > s.id AND d.event IN ('transfer_out', 'production_issue')
      UNION ALL
        SELECT o.id FROM stock_move i JOIN stock_move m ON m.picking_id = i.picking_id
        JOIN stock_cost_distribution o ON o.move_id = m.id
        WHERE s.event = 'production_issue' AND i.id = s.move_id
          AND o.book_id = s.book_id AND o.event = 'production_receipt'
    ) n(id)
)
SELECT DISTINCT p.book_id, p.product_id, p.cost_site_id, p.last_date
FROM reached r JOIN stock_cost_distribution d ON d.id = r.id AND d.company_id = $2
JOIN stock_cost_pool p ON p.company_id = d.company_id AND p.book_id = d.book_id
  AND p.product_id = d.product_id AND p.cost_site_id IS NOT DISTINCT FROM d.cost_site_id
