-- Each invoice can reverse only its own remaining, uncredited units. Actual deliveries
-- additionally require an unused return of the same distribution on or before this date.
WITH billed AS (
    SELECT distribution_id,lot_id,interim_id,cogs_id,analytic_account_id,
           sum(quantity) AS qty,sum(value) AS value,max(recognition_date) AS last_cost
    FROM stock_cost_sale_clearing
    WHERE company_id=$1 AND root_move_id=$2 AND NOT retired
      AND COALESCE(original_line_id,invoice_line_id)=$3
    GROUP BY distribution_id,lot_id,interim_id,cogs_id,analytic_account_id
    HAVING sum(quantity)>0
)
-- A physical return freezes a quantity AND a value. Subsequent adjustments
-- affect the units kept. Prior credits against this return have negative signs.
SELECT b.distribution_id,b.lot_id,l.name,b.qty,b.value,b.interim_id,b.cogs_id,b.analytic_account_id,
       COALESCE(r.qty,0)+COALESCE(used.qty,0) AS returned,b.last_cost,
       r.value+COALESCE(used.value,0) AS returned_value
FROM billed b LEFT JOIN stock_lot l ON l.id=b.lot_id
LEFT JOIN LATERAL (
    SELECT sum(a.billed_quantity) qty,sum(a.billed_value) value
    FROM stock_cost_allocation a
    JOIN stock_cost_distribution d ON d.id=a.distribution_id
    JOIN stock_move m ON m.id=d.move_id AND m.picking_id=$5
    WHERE a.source_id=b.distribution_id AND a.kind='return' AND d.recognition_date <= $4
) r ON true
LEFT JOIN LATERAL (
    SELECT sum(c.quantity) qty,sum(c.value) value
    FROM stock_cost_sale_clearing c
    WHERE c.distribution_id=b.distribution_id AND c.return_id=$5
      AND c.original_line_id IS NOT NULL AND NOT c.retired
) used ON true
WHERE (b.distribution_id IS NULL) = ($5::bigint IS NULL)
ORDER BY b.distribution_id NULLS LAST,b.lot_id
