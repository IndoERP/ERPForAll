# ERPForAll documentation

[Everyday operating procedures](operating-procedures.md) covers common administration, sales, purchasing, inventory and accounting tasks with examples and result checks.

The full documentation is the website [indoerp.github.io/ERPForAll](https://indoerp.github.io/ERPForAll/): the addon
guide, installation and operation pages, and a search. The three short guides here cover installing, developing and
deploying ERPForAll from this repository.

- [Installation](install.md): prerequisites, building, creating the database, starting the server, the first
  sign-in, and installing an addon from a folder.
- [Development](development.md): repository layout, the crates, how a change flows, writing an addon, the web client,
  pull request rules.
- [Deployment](deployment.md): a release build, roles and configuration, running as a service (systemd, Docker),
  HTTPS behind a reverse proxy, upgrades, backups and rollback.

The [feature settings guide](feature-settings.md) explains how configuration, access rights and navigation interact across addons.

The [Product bundles guide](product-bundles.md) covers package setup, warehouse assembly and the Jakarta retail examples.

The [Helpdesk guide](helpdesk.md) covers ticket operations, the customer portal and connecting a support mailbox.

The [Automation guide](automation.md) covers server actions and scheduled actions written in Luau, with examples.

The [Payroll guide](payroll.md) covers salary rules, Indonesian payroll, accounting, bank files and historical migration.

The [Workforce guide](workforce.md) covers Leave, Expenses, Timesheets, shared availability and calendar connections.

Contributing rules (licence, sign-off, build and test commands) are in [CONTRIBUTING.md](../CONTRIBUTING.md);
reporting a security problem is in [SECURITY.md](../SECURITY.md).

The [manufacturing guide](manufacturing.md) covers weekly planning, shop-floor execution and the three demo definitions.
