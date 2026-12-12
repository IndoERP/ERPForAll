<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
    <img src=".github/assets/logo.svg" alt="ERPForAll" width="360">
  </picture>
</p>

<h3 align="center">A self-hosted ERP framework built with Rust and PostgreSQL</h3>

<p align="center">Follow a sale from the first opportunity to the payment, receive goods against a purchase order, or close a retail shift and trace its journal entry. Teams share the same documents through role- and company-scoped views.</p>

<p align="center"><strong><a href="#guided-setup">Guided setup</a> · <a href="#linux-binary">Install the Linux binary</a> · <a href="#docker">Run with Docker</a> · <a href="#source">Build from source</a></strong></p>
<p align="center"><a href="https://github.com/IndoERP/ERPForAll/releases">Releases</a> · <a href="https://indoerp.github.io/ERPForAll/">Documentation</a> · <a href="#screenshot-gallery">Screenshots</a> · <a href="https://github.com/IndoERP/erpforall-portal">Customer portal</a></p>

[![ERPForAll app launcher in dark mode](docs/showcase/current/workspace-dark.jpg)](docs/showcase/current/workspace-dark.jpg)

ERPForAll is in early development. Use the demo to explore workflows and evaluate addons. The project is available under your choice of the MIT or Apache 2.0 license.

## Get started

Set up a clean company or explore a demo. The default local workspace opens at **<http://127.0.0.1:8069/erp>**.

| Install with | Choose this when | What you need |
| --- | --- | --- |
| [Guided setup](#guided-setup) | Choose applications in the browser, start a company and manage separate local workspaces. | Checkout of `main`, Python 3.10+, Bash, curl and Docker Compose v2 with `linux/amd64` support |
| [Linux binary](#linux-binary) | You want to run the published release on the host. The bundle includes the ERP server, addons and web client. | Linux x86_64 (Ubuntu 22.04 or compatible), Bash, Python 3, curl, and PostgreSQL 18+ or Docker |
| [Docker](#docker) | You want the application and its database in containers. The public image is ready to pull. | Bash, curl and Docker with Compose v2 and `linux/amd64` support |
| [Source](#source) | You want to change an addon, work on the framework or build a specific commit. | Linux x86_64 or Apple Silicon macOS, Rust via rustup, a C toolchain, and PostgreSQL 18+ or Docker |

PostgreSQL 18 is the default for a new managed database. Choose PostgreSQL 19 in Advanced setup or pass `--pg-version 19` on the command line. When connecting the native installer to an existing server, it detects the installed major. Each installation retains its database version on restart.

### Guided setup

From a checkout of `main` on Linux or macOS, run the local setup wizard.

```sh
scripts/install.sh --setup
```

Choose **Simple** for an industry preset or **Advanced** to select apps and the PostgreSQL version.
Review the company name, time zone, local port and sample data before installing.
The wizard uses the public Docker image. No local compilation is required.
Return to **Databases** to open, stop, back up or duplicate a workspace.
[Setup and database manager guide](docs/install.md#guided-setup-and-database-manager) · [Preview the wizard](docs/showcase/current/guided-setup.png)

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

The repository ships 100 addons, including business applications, integrations and developer examples. Open **Apps** to install the workflows your team needs. For example, start with Purchase to compare quotations. Add Purchase Stock to receive an order, then Purchase Bill Matching to compare the order, receipt and vendor bill. [Business addons](addons/)

### Sales, marketing and customer service

| Workflow | What a team can do |
| --- | --- |
| CRM and Sales | Qualify a lead, move the opportunity through its stages and create a quotation. Follow the confirmed order through delivery, invoicing and payment with the Sales connectors. [CRM](addons/crm/) · [Sales and CRM](addons/sale_crm/) |
| Email marketing | Collect opt-ins, choose an audience and schedule a mailing through the company's SMTP relay. Review sends, opens, tracked clicks and unsubscribes by campaign. [Email marketing guide](docs/email-marketing.md) |
| Helpdesk and customer portal | Route tickets by team and specialty, track service deadlines, and keep customer replies separate from internal notes. Customers can open a ticket, send attachments and read agent replies in the separately deployed portal. [Helpdesk guide](docs/helpdesk.md) · [Customer portal](https://github.com/IndoERP/erpforall-portal) |
| Point of Sale | Open a shift, apply a promotion or membership reward, issue the receipt and reconcile counted cash at closing. The Restaurant addon adds table orders, kitchen preparation and split bills. [Point of Sale](addons/point_of_sale/) · [Restaurant](addons/pos_restaurant/) |

### Supply, manufacturing and finance

| Workflow | What a team can do |
| --- | --- |
| Purchasing | Approve a purchase request to reserve budget, compare supplier quotations and confirm an order. Match billed quantities against the order and receipts, then check the vendor bill's payment status from the order. [Budget reservations](docs/purchase-budget-reservations.md) · [Three-Way Match](addons/purchase_three_way_match/) · [Payment status](docs/purchase-payment-status.md) |
| Inventory | Receive, transfer and deliver stock. Use Stock Barcode to scan receipts or count inventory, and Stock Card to trace a product's opening balance, movements and closing quantity for a warehouse. [Stock Barcode](addons/stock_barcode/) · [Stock Card](addons/stock_card/) |
| Manufacturing | Choose an effective bill of materials or recipe, release the order and record component consumption and finished output. The Manufacturing Suite adds capacity planning, shop-floor barcode entry, inspection, subcontracting and lot traceability. [Manufacturing guide](docs/manufacturing.md) |
| Accounting and reporting | Allocate a vendor bill across cost centers and projects, post it, and match its payment on a bank statement. Review aged receivables and the trial balance. At period close, post due deferrals in a batch and reconcile remaining balances to journal entries as of a chosen date. [Deferrals](docs/feature-settings.md#deferrals) · [Analytic dimensions](docs/analytic-dimensions.md) · [Financial reports](addons/account_reporting/) |

### People, projects and shared records

| Workflow | What a team can do |
| --- | --- |
| Recruitment and onboarding | Publish a position on the careers portal, accept a CV, move the applicant to interview and record the hire. Assign onboarding tasks with owners and due dates. [Recruitment](addons/hr_recruitment/) · [Careers portal](https://github.com/IndoERP/erpforall-portal) |
| Employees, attendance and leave | Find an employee in the org chart and plan their shifts. Employees check in and out, including overnight shifts. HR can correct an interval with a reason and review its history. Leave requests go to the approver. [Attendance](docs/hr-attendance.md) · [Workforce guide](docs/workforce.md) |
| Payroll | Assign a salary structure to employment contracts, calculate a batch, review payslips and approve pay. Payroll Accounting posts the approved batch to a journal. Indonesian payroll rules and bank exports are separate addons. [Payroll guide](docs/payroll.md) |
| Projects, timesheets and expenses | Plan project tasks, submit a weekly timesheet and review it as the employee's manager. With Billable Timesheets, approved service time can be billed. Employees can submit expense claims with receipts for approval and reimbursement. [Timesheets](docs/timesheets.md) · [Expenses](docs/expenses.md) |
| Documents, signatures and approvals | Organize files in workspaces and link them to business records. Assign PDF fields to signers and retain the completed document and evidence. Route business changes for approval and use Chatter for conversations on the record. [Documents and Sign](docs/documents-and-sign.md) · [Approvals](addons/approvals/) |
| AI Assistant | Explore ERP data within the signed-in user's permissions, chart the results in Canvas and save an insight that can be reopened against its source records. [AI Assistant](addons/ai_base/) |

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
