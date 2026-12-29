-- A billed return stops taking corrections as soon as it is validated. Reserve
-- pending credits in the same invoice order as Create Credit Note. Keep fully
-- credited lines in the totals so their units are never subtracted twice.
WITH invoices AS (
    SELECT max(invoice_id) FILTER (WHERE original_line_id IS NULL) AS invoice,
           COALESCE(original_line_id,invoice_line_id) AS line,
           sum(quantity) AS outstanding, min(id) AS posted,
           sum(quantity) FILTER (WHERE original_line_id IS NOT NULL) AS credits
    FROM stock_cost_sale_clearing
    WHERE distribution_id=$1 AND NOT retired
    GROUP BY COALESCE(original_line_id,invoice_line_id)
), retained AS (
    SELECT invoice,line,posted,outstanding,
           sum(outstanding) OVER (ORDER BY invoice,line)
             - COALESCE((SELECT sum(billed_quantity) FROM stock_cost_allocation
                         WHERE source_id=$1 AND kind='return'),0)
             - COALESCE(sum(credits) OVER (),0) AS kept
    FROM invoices
)
SELECT invoice,line,least(outstanding,kept)
FROM retained
WHERE outstanding>0 AND kept>0
ORDER BY posted
