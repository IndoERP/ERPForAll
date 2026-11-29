# Documents and Sign browser benchmark

Run the comparison against two disposable databases. Place 10,000 active,
uniquely named files in a folder called `Benchmark Files`. Use
`Benchmark document 00001.pdf` through `Benchmark document 10000.pdf` and the
same one-page PDF for every file on both applications. Create a Sign template
or draft called `Benchmark signature` containing that PDF and one required
signature field on page 1.

For Odoo 20, clone a database with Documents and Sign installed, together with
its attachment filestore, into a database whose name starts with
`odoo_docsign_bench_`. Run the clone on a separate local port with cron
disabled and a database filter restricted to the clone. Set
`ERP_ODOO_BENCH_DATABASE` to its exact database name and `ERP_ODOO_BENCH_PDF` to
the fixture PDF path available to the Odoo process. Execute
`web/scripts/seed-odoo-document-performance.py` through `odoo-bin shell`. The
script verifies the target database and prints the resulting IDs, count and
PDF checksum. The account used by the benchmark must see the folder and Sign
template.

Create a local JSON manifest with paths to the isolated environments and
password files. Put only the password file paths in the manifest.

```json
{
  "repeats": 20,
  "warmups": 3,
  "output": "/tmp/document-performance.json",
  "erp": {
    "origin": "http://127.0.0.1:18079",
    "login": "admin",
    "passwordFile": "/absolute/path/to/erp-admin-password",
    "documentsPath": "/erp/action-123",
    "signTemplatePath": "/erp/action-456?id=1&view_type=form",
    "documentCount": 10000,
    "version": "ERPForAll worktree",
    "pdfBytes": 3316,
    "pdfSha256": "aa4b7f1c6f7261ab33056f34a9289b5825d003dd6ea2d571ed41fb2cd40be82f"
  },
  "odoo": {
    "origin": "http://127.0.0.1:18089",
    "database": "odoo_docsign_bench_example",
    "login": "admin",
    "passwordFile": "/absolute/path/to/odoo-admin-password",
    "documentsPath": "/odoo/documents",
    "signTemplatePath": "/odoo/sign",
    "documentCount": 10000,
    "version": "20.0",
    "pdfBytes": 3316,
    "pdfSha256": "aa4b7f1c6f7261ab33056f34a9289b5825d003dd6ea2d571ed41fb2cd40be82f"
  }
}
```

The example checksum refers to the repository's
`crates/erp-pdf/tests/fixtures/xmp/pdfbox-generated/qualified-and-nested.pdf`.
Use the actual paths and checksum for your fixtures.

```sh
node web/scripts/benchmark-document-portals.mjs /absolute/path/to/fixture.json
```

The harness times the real browser interaction through the first visible
result. Login, initial navigation and preparation of each starting screen
are outside the measurement. It records individual durations, median and
nearest-rank p95. It samples a single client at a time, alternating which
application goes first. The results describe the configured processes and
their browser workloads on that host. Differences in deployment topology,
initial screen, search semantics and renderer can affect the measurements.

Set `operations` in the manifest to select any of `open_folder`, `name_search`,
`preview` and `sign_editor`. Completed workflows are saved to an adjacent
`.partial` file if a later workflow fails.
