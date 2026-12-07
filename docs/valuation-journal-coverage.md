# Valuation journal projection: integration review gate

The cost distribution ledger remains the financial source of truth. The journal
in PR #251 is a partial projection. The quantity-only stock card must not use it
for official monetary totals. A future valuation report must explicitly authorize
the company/product scope and run `require_projected_distributions` in its own
transaction before using the journal. It must also validate effective-date,
category, currency/rounding, allocation, and correction provenance. The guard
conservatively refuses unmatched distributions and nonzero landed adjustments
because the current journal records those adjustments on their receipt source.

No automatic historical backfill is included: a historic category and currency
increment cannot safely be inferred from current master data. Before enabling
monetary reporting, design an idempotent source-to-journal migration using frozen
historical evidence, map every supported costing event (including revaluation,
NRV, period close/reopen, downstream/conversion costs), and reconcile quantity
and value against the cost distribution and GL. Missing evidence must refuse
certification, not use present-day defaults. Test upgrade from a populated
predecessor database, repeat the migration, and reconcile again. Do not block
existing accounting transactions merely because a secondary projection is partial.

This guard is a containment measure, not a complete backfill or certification.
