<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
    <img src=".github/assets/logo.svg" alt="ERPForAll" width="360">
  </picture>
</p>

<h3 align="center">A self-hosted ERP framework built with Rust and PostgreSQL</h3>

<p align="center">Follow a sale from the first opportunity to the payment, receive goods against a purchase order, or close a retail shift and trace its journal entry. Teams share the same documents through role- and company-scoped views.</p>

<p align="center"><strong><a href="#linux-binary">Install the Linux binary</a> · <a href="#docker">Run with Docker</a> · <a href="#source">Build from source</a></strong></p>
<p align="center"><a href="https://github.com/IndoERP/ERPForAll/releases">Releases</a> · <a href="https://indoerp.github.io/ERPForAll/">Documentation</a> · <a href="#screenshot-gallery">Screenshots</a> · <a href="https://github.com/IndoERP/erpforall-portal">Customer portal</a></p>

[![ERPForAll app launcher in dark mode](docs/showcase/current/workspace-dark.jpg)](docs/showcase/current/workspace-dark.jpg)

ERPForAll is in early development. Use the demo to explore workflows and evaluate addons. The project is available under your choice of the MIT or Apache 2.0 license.

## Get started

Choose how you want to run the local demo. Each path opens the staff workspace at **<http://127.0.0.1:8069/erp>**.

| Install with | Choose this when | What you need |
| --- | --- | --- |
| [Linux binary](#linux-binary) | You want to run the published release on the host. The bundle includes the ERP server, addons and web client. | Linux x86_64 (Ubuntu 22.04 or compatible), Bash, Python 3, curl, and PostgreSQL 18+ or Docker |
| [Docker](#docker) | You want the application and its database in containers. The public image is ready to pull. | Bash, curl and Docker with Compose v2 and `linux/amd64` support |
| [Source](#source) | You want to change an addon, work on the framework or build a specific commit. | Linux x86_64 or Apple Silicon macOS, Rust via rustup, a C toolchain, and PostgreSQL 18+ or Docker |

PostgreSQL 18 is the default for a new managed database. Choose PostgreSQL 19 with `--pg-version 19` on any installer. When connecting the native installer to an existing server, it detects the installed major. Each installation retains its database version on restart.

### Linux binary

Download the two installer files into an empty directory and run them as your own user. The installer selects a published release, verifies the archive checksum and initializes the demo. No Rust or Node.js toolchain is required.

```sh
mkdir -p erpforall-install && cd erpforall-install
scripts_url=https://raw.githubusercontent.com/IndoERP/ERPForAll/main/scripts
curl -fsSLO "$scripts_url/install.sh" && curl -fsSLO "$scripts_url/fetch-release.py" &&
  bash install.sh --binary
```

To install a particular candidate, add `--tag TAG` using a tag from [GitHub Releases](https://github.com/IndoERP/ERPForAll/releases). With an existing PostgreSQL 18+ instance, pass `--pg-user USER` and its connection settings. [Binary installation and database options](docs/install.md#linux-binary)

### Docker

The installer pulls the ERPForAll image from GHCR and starts it alongside your selected PostgreSQL version (18 by default). The demo opens with Contacts. Add more applications from **Apps**. The database and configuration persist across restarts.

```sh
curl -fsSLO https://raw.githubusercontent.com/IndoERP/ERPForAll/main/scripts/install-docker.sh &&
  bash install-docker.sh
```

Run the same command again to reuse the installation. [Docker setup, version pinning and operations](docs/docker-image.md)

### Source

```sh
git clone https://github.com/IndoERP/ERPForAll.git
cd ERPForAll
scripts/install.sh --source
```

The installer builds the CLI and browser assets. It uses the Rust version pinned in the checkout and installs the project's Node.js and pnpm toolchain. [Source prerequisites and build profiles](docs/install.md#source-installation)

**First sign-in.** Open the workspace and sign in as `admin`. Read the generated password from the private file for your installation. The default paths are `~/.erpforall/binary/private/admin-password`, `~/.erpforall/docker/private/admin-password` and `~/.erpforall/local/private/admin-password`, respectively. The demo listens on loopback. For a shared deployment, configure HTTPS, separate database roles and backups using the [deployment guide](docs/deployment.md).

## What works today

| Workflow | What to try |
| --- | --- |
| CRM and Sales | Open a won opportunity, follow its quotation into a sales order, then trace delivery, invoicing and payment. |
| Purchase and Inventory | Compare RFQs, confirm an order and match received quantities with the vendor bill. Use barcode, quality and valuation addons for warehouse workflows. |
| Accounting | Reconcile a bank statement with an invoice, drill into financial reports, track budget availability before confirming a PO, and post a vendor bill across multiple cost centers. |
| Point of Sale | Open a register shift, apply a promotion and membership points, inspect the paid receipt, then compare counted cash with the closing journal. |
| Employees, Leave and Timesheets | Find a colleague through the directory or org chart, plan shifts in calendar and timeline views, and review attendance, leave approvals and project time. |
| Project and Helpdesk | Plan tasks on a Gantt timeline, manage support tickets on a kanban board and follow related project work. |
| Recruitment and onboarding | Open and publish a position, review applications, and assign owners and due dates to onboarding tasks after a hire. |
| Customer and careers portal | Customers can open tickets, attach files to replies and read agent updates. Candidates can browse published positions and submit a CV through the separately deployable [ERPForAll Portal](https://github.com/IndoERP/erpforall-portal). |
| AI Assistant | Analyze ERP records with the permissions of the signed-in user. Explore charts and tables in Canvas, save an insight and drill back to its source records. |
| Documents and collaboration | Attach documents to business records, route signature and approval requests, and follow conversations and activities in Discuss and Chatter. |

## Screenshot gallery

The staff workspace below uses dark mode and the bundled demo records. The public support center is the separate Next.js and Svelte portal. Select an image to view it at full resolution.

### Sales pipeline

Follow demo opportunities across CRM stages, then open a card to inspect the deal.

[![Opportunity cards grouped by sales stage in the dark CRM workspace](docs/showcase/current/pipeline-dark.jpg)](docs/showcase/current/pipeline-dark.jpg)

### Purchasing

Review product quantities and unit prices on a request for quotation before confirming the purchase order.

[![A demo request for quotation with two product lines in dark mode](docs/showcase/current/purchase-dark.jpg)](docs/showcase/current/purchase-dark.jpg)

### Customer support portal

Customers can search the public support guide before signing in to open a ticket or follow its replies. The portal repository includes instructions for connecting Helpdesk sessions, recruitment and the same-origin gateway. [Portal integration guide](https://github.com/IndoERP/erpforall-portal/blob/main/docs/integrasi.md)

[![The public support center with ticket links, guide search and an expanded customer question](docs/showcase/current/customer-portal.jpg)](docs/showcase/current/customer-portal.jpg)

[Browse all screenshots, including the shift calendar, organization chart and financial reports](docs/showcase/README.md)

## How an addon looks

An addon declares dependencies in `manifest.toml` and contributes models, views, actions, access rules or demo data. A data-only addon can declare models in TOML and compose views in XML. Native Rust addons extend typed records through the SDK. The repository includes a small data-only library, a native product extension for Chatter and sandboxed WebAssembly examples.

[Data-only addon](addons/sample_library/) · [Rust extension](addons/product_mail/src/lib.rs) · [WebAssembly examples](examples/) · [Developer guide](docs/development.md)

## Framework and operations

| Area | Implementation |
| --- | --- |
| Data and access | Typed ORM over PostgreSQL 18+, decimal quantities and money, relational fields, SQL domains, record rules and multi-company access. |
| Application platform | Addon dependency resolution, versioned migrations, XML and CSV data, a TypeScript web client, JSON-2 model calls and the `erp` CLI. |
| Reporting and background work | Interactive financial reports with drill-down, PDF and spreadsheet exports, and durable jobs for work that can be processed asynchronously. |

[Core crates](crates/) · [Business addons](addons/) · [Web client](web/) · [Deployment](docs/deployment.md) · [Benchmark reports and methodology](docs/benchmarks/)

## Contributing

Include tests for behavior changes and contribute only material you have the right to license. Commit sign-off is optional. Report security concerns through the private channel in the security policy.

[Contribution guide](CONTRIBUTING.md) · [Security policy](SECURITY.md) · [Discussions](https://github.com/IndoERP/ERPForAll/discussions) · [Agent toolkit](https://github.com/IndoERP/erpforall-agent-kit)

## License

Dual-licensed under either of **[Apache License, Version 2.0](LICENSE-APACHE)** or **[MIT License](LICENSE-MIT)** at your option. See [`NOTICE`](NOTICE) and `vendor/` for third-party notices. Five reference data files derived from Odoo Community are the exception: they remain under [LGPL-3.0](LICENSES/LGPL-3.0-only.txt), as `NOTICE` lists.

<sub>Odoo is a trademark of Odoo S.A. ERPForAll is an independent open-source project, not affiliated with, sponsored by or endorsed by Odoo S.A.</sub>
