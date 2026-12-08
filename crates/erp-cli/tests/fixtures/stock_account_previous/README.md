<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
# Stock Account 1.10.0, the last version with the valuation engine

`stock_account` 1.11.0 removed the valuation engine that no addon wrote to: eleven models, their
guards and the admission function of `valuation` 1.6.2. The upgrade test in
`stock_account_install/engine_upgrade.rs` installs this predecessor, upgrades it with the current
module system and compares the result with a fresh install.

`1.10.0/` holds, from the revision in `provenance.json`:

- `stock_account/`: the manifest and data files of 1.10.0, unchanged.
- `valuation/manifest.toml`: the manifest of 1.6.2, unchanged. The test puts it over the current
  `valuation` files; 1.7.0 changed no data file of that addon.
- `sql_objects.tsv`: addon, key, kind and physical identity of every SQL object a database installed
  by that release records, read from one.
- `models.tsv`: model and table of the eleven models the engine had.

The native side of 1.10.0 is not kept. The test declares a stand-in under every recorded key and
name (a table with one column, a function or trigger that does nothing) and first checks that the
database then records exactly `sql_objects.tsv`. So the test shows that an upgrade finds and drops
everything by name, with the current binary; it does not run the 1.10.0 binary. That rehearsal was
done by hand when 1.11.0 was written.
