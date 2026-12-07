<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
    <img src=".github/assets/logo.svg" alt="ERPForAll" width="360">
  </picture>
</p>

<h3 align="center">A self-hosted ERP framework built with Rust and PostgreSQL 18</h3>

<p align="center">Follow a sale from the first opportunity to the payment, receive goods against a purchase order, or close a retail shift and trace its journal entry. Teams share the same documents through role- and company-scoped views.</p>

<p align="center"><a href="https://indoerp.github.io/ERPForAll/">Documentation</a> · <a href="#get-started">Install the demo</a> · <a href="docs/showcase/README.md">Screenshot gallery</a> · <a href="CONTRIBUTING.md">Contribute</a></p>

[![ERPForAll app launcher with search and business area filters](docs/showcase/current/launcher.jpg)](docs/showcase/current/launcher.jpg)

ERPForAll is in early development. Use the demo to explore workflows and evaluate addons. The project is available under your choice of the MIT or Apache 2.0 license.

## What works today

| Workflow | What to try |
| --- | --- |
| CRM and Sales | Open a won opportunity, follow its quotation into a sales order, then trace delivery, invoicing and payment. |
| Purchase and Inventory | Compare RFQs, confirm an order and match received quantities with the vendor bill. Use barcode, quality and valuation addons for warehouse workflows. |
| Accounting | Reconcile a bank statement with an invoice, drill into financial reports, track budget availability before confirming a PO, and post a vendor bill across multiple cost centers. |
| Point of Sale | Open a register shift, apply a promotion and membership points, inspect the paid receipt, then compare counted cash with the closing journal. |
| Employees, Leave and Timesheets | Find a colleague through the directory or org chart, plan shifts in calendar and timeline views, and review attendance, leave approvals and project time. |
| Project and Helpdesk | Plan tasks on a Gantt timeline, manage support tickets on a kanban board and follow related project work. |
| AI Assistant | Analyze ERP records with the permissions of the signed-in user. Explore charts and tables in Canvas, save an insight and drill back to its source records. |
| Documents and collaboration | Attach documents to business records, route signature and approval requests, and follow conversations and activities in Discuss and Chatter. |

## Screenshot gallery

Captured on 2 December 2026 from a dev instance using demo data. Select an image to inspect the original detail.

**Purchase order.** Open the receipt and vendor bill from the same purchase order.

[![Open the receipt and vendor bill from the same purchase order.](docs/showcase/current/purchase.jpg)](docs/showcase/current/purchase.jpg)

**Project planning.** Review a task on the quarter timeline, drill into the week and open its record.

[![Review a task on the quarter timeline, drill into the week and open its record.](docs/showcase/current/project-gantt.jpg)](docs/showcase/current/project-gantt.jpg)

**POS shift reconciliation.** Compare expected and counted cash and follow the closing journal entry.

[![Compare expected and counted cash and follow the closing journal entry.](docs/showcase/current/pos-close.jpg)](docs/showcase/current/pos-close.jpg)

**Vendor bill dimensions.** Inspect how one expense is posted across two cost centers in the journal.

[![Inspect how one expense is posted across two cost centers in the journal.](docs/showcase/current/bill-dimensions.jpg)](docs/showcase/current/bill-dimensions.jpg)

**Saved Insights.** Reopen the monthly sales chart and select a month to inspect the orders behind it.

[![Reopen the monthly sales chart and select a month to inspect the orders behind it.](docs/showcase/current/saved-insight.jpg)](docs/showcase/current/saved-insight.jpg)

The full gallery also includes the shift calendar, organization chart, helpdesk board and contact map. [Browse all screenshots](docs/showcase/README.md)

## Get started

The installer supports Linux x86_64 and macOS on Apple Silicon. Install Rust with rustup and have Docker or PostgreSQL 18 available. The install guide lists the remaining prerequisites and options for selecting additional modules. [Installation guide](docs/install.md)

```sh
git clone https://github.com/IndoERP/ERPForAll.git
cd ERPForAll
scripts/install.sh
```

Open <http://127.0.0.1:8069/erp> and sign in as `admin`. The default installer writes the generated password to `~/.erpforall/local/private/admin-password`. The gallery shows additional installed addons, including POS and AI Assistant.

## How an addon looks

An addon declares dependencies in `manifest.toml` and contributes models, views, actions, access rules or demo data. A data-only addon can declare models in TOML and compose views in XML. Native Rust addons extend typed records through the SDK. The repository includes a small data-only library, a native product extension for Chatter and sandboxed WebAssembly examples.

[Data-only addon](addons/sample_library/) · [Rust extension](addons/product_mail/src/lib.rs) · [WebAssembly examples](examples/) · [Developer guide](docs/development.md)

## Framework and operations

| Area | Implementation |
| --- | --- |
| Data and access | Typed ORM over PostgreSQL 18, decimal quantities and money, relational fields, SQL domains, record rules and multi-company access. |
| Application platform | Addon dependency resolution, versioned migrations, XML and CSV data, a TypeScript web client, JSON-2 model calls and the `erp` CLI. |
| Reporting and background work | Interactive financial reports with drill-down, PDF and spreadsheet exports, and durable jobs for work that can be processed asynchronously. |

[Core crates](crates/) · [Business addons](addons/) · [Web client](web/) · [Deployment](docs/deployment.md) · [Benchmark reports and methodology](docs/benchmarks/)

## Contributing

Include tests for behavior changes and contribute only material you have the right to license. Commit sign-off is optional. Report security concerns through the private channel in the security policy.

[Contribution guide](CONTRIBUTING.md) · [Security policy](SECURITY.md) · [Discussions](https://github.com/IndoERP/ERPForAll/discussions) · [Agent toolkit](https://github.com/IndoERP/erpforall-agent-kit)

## License

Dual-licensed under either of **[Apache License, Version 2.0](LICENSE-APACHE)** or **[MIT License](LICENSE-MIT)** at your option. See [`NOTICE`](NOTICE) and `vendor/` for third-party notices. Five reference data files derived from Odoo Community are the exception: they remain under [LGPL-3.0](LICENSES/LGPL-3.0-only.txt), as `NOTICE` lists.

<sub>Odoo is a trademark of Odoo S.A. ERPForAll is an independent open-source project, not affiliated with, sponsored by or endorsed by Odoo S.A.</sub>
