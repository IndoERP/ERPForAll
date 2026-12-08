# Valuation journal projection: withdrawn

The cost distribution ledger is the financial source of truth. PR #251 also copied each primary-book posting into
the valuation journal of `stock_account` (`stk_value_source`, `stk_value_journal`). That projection is no longer
written.

Why: `stock_account` read any row in `stk_value_source` as a published valuation history of the product. With the
projection on, a product that had one valued movement could no longer be assembled or disassembled as a bundle
(`_check_bundle_value`), and the same rows were what the costing-method triggers and the issue preview looked at.
The projection was partial as well: it skipped revaluation, period close and reopen, NRV, downstream and conversion
costs, opening imports, specific-identification and periodic-average books, and products without a category.
Nothing read the journal it wrote.

Before a projection comes back:

- Give it storage of its own.
- Map every costing event and method, or refuse the ones it cannot hold instead of skipping them.
- Do not let a failed projection fail the financial posting.
- Design the backfill from frozen historical evidence (category, currency increment), make it repeatable, and
  reconcile quantity and value against the cost distribution and the general ledger.
- A report that shows money from it must check coverage first and refuse a partial journal.

`stock_account` 1.11.0 removed that journal altogether: the valuation models, their guards, the issue preview and
the bundle refusal that read them. Upgrading drops the tables with the rows the projection wrote while it was on
(`erp module upgrade` prints each table and its row count), so the first point above now means storage of its own.
