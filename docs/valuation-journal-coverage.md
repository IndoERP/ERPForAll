# Valuation journal projection: withdrawn

The cost distribution ledger is the financial source of truth. PR #251 also copied each primary-book posting into
the valuation journal of `stock_account` (`stk_value_source`, `stk_value_journal`). That projection is no longer
written.

Why: `stock_account` reads any row in `stk_value_source` as a published valuation history of the product. With the
projection on, a product that had one valued movement could no longer be assembled or disassembled as a bundle
(`_check_bundle_value`), and the same rows are what the costing-method triggers and the issue preview look at.
The projection was partial as well: it skipped revaluation, period close and reopen, NRV, downstream and conversion
costs, opening imports, specific-identification and periodic-average books, and products without a category.
Nothing read the journal it wrote.

Before a projection comes back:

- Give it storage of its own, or agree with `stock_account` what a projected row means to its guards.
- Map every costing event and method, or refuse the ones it cannot hold instead of skipping them.
- Do not let a failed projection fail the financial posting.
- Design the backfill from frozen historical evidence (category, currency increment), make it repeatable, and
  reconcile quantity and value against the cost distribution and the general ledger.
- A report that shows money from it must check coverage first and refuse a partial journal.

Rows the projection wrote while it was on are not removed by this change: they are append-only history, and the
guards above keep reading them. See the note in the commit that withdrew the projection.
