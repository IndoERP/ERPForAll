# Payroll

Open **Employees → Payroll** to configure a salary structure and assign it to employment contracts. A Payroll Officer prepares batches and inputs. A Payroll Manager maintains rules and approves calculated pay. Assign the separate Payroll Accountant role to the people who map accounts, post payroll journals and prepare bank files. Employees can read their own approved slips under **My Payslips**.

A system administrator has no payroll role unless one is assigned on the user. Before version 1.2 every administrator was a Payroll Manager; the upgrade to 1.2 withdraws that. Give the Payroll Manager role to the people who approve pay before or right after that upgrade, or rules and approvals have nobody to act on them. While access protection is off, an administrator can assign payroll roles to any user, including themself.

**Compensation** gives HR staff access to employee bank details and the monthly wage on employees and their contract history. Assign it alongside the employee access their job requires. Payroll Officer includes Compensation. On upgrade to Employees 1.8, users with a direct HR Officer or HR Administrator assignment retain access. Someone who obtained HR administration solely through Settings Administration requires a separate assignment.

## Protect payroll access

Review the installed Compensation, Payroll Officer, Payroll Manager and Payroll Accountant assignments with the host operator. Compensation members steward their group. Payroll Managers steward all three payroll roles. An existing member keeps their role when protection is enabled, including a payroll manager who is also an administrator.

The operator runs `erp access report -d <database>`, reviews the member IDs, administrator overlaps, local access rules and server actions with HR, then runs `erp access protect -d <database>`. Each installed governed group needs an active steward before the command succeeds. The switch is per database and starts off after installation or upgrade. Once enabled, a change to effective membership, including one made through another group's implied roles, requires that group's steward or System and ordinary permission to edit the users or groups involved.

In protected mode the host installs payroll access rules. A field override may narrow access. Administrator-configured scripts and server actions cannot operate on governed models or fields, or change access policy and credentials. A protected account holder, an eligible steward or System can manage its credentials within their ordinary permissions. If every steward is locked out, the host operator runs `erp access unprotect -d <database>`, repairs the assignments with HR, reviews them and protects the database again. The audit trail records the switches. [Deployment trust boundaries](deployment.md#who-can-read-what)

## Encrypting stored amounts

From version 1.2 the payroll addons can store pay figures encrypted (see [Encrypted fields](deployment.md#encrypted-fields)). The deployment decides: a node that has a key file (`field_key_file`) encrypts them, a node without one stores them in clear, as before. The fields are:

- `hr` from Employees 1.8: monthly wages on employees and contracts, and the employee bank account number. The bank name stays in clear storage.
- `hr_payroll`: the net pay and the calculation source values of a payslip, the amount and the calculation snapshot of a payslip line, payroll input amounts and contract payroll values;
- `hr_payroll_history`: the amounts of imported payslips, of their lines (total, unit amount, quantity and rate) and of tax basis reviews;
- `l10n_id_hr_payroll`: the JKN minimum wage and the fixed allowances of a contract, and the tax, KPJ and JKN identification numbers;
- `l10n_id_hr_payroll_bank`: the account number of an approved payment destination.

**Without a key file** nothing changes: the columns are clear, lists sort and total them, and the journal posting lets the database sum the lines.

**To turn encryption on**, set `field_key_file` (or pass `--field-key-file` to `erp module install` and `erp module upgrade`) and install the payroll addons. On a database that already has them, run `erp module upgrade` for `hr` with the key file: the addons that depend on it are upgraded too, and the upgrade encrypts the existing values in the same transaction (on a database with years of payslips this lengthens it). Until that upgrade has run, a server that has the key file does not load the database; its error names the first column that is still clear. Back the key file up apart from the database: a dump without it cannot be read for these fields.

**There is no way back yet.** A database whose payroll columns are encrypted is refused by a node without the key file, with an error naming the first such column; decrypting a column is not built.

What changes for users once the amounts are encrypted: these columns cannot be sorted, grouped, filtered or totalled in a list, and they are not offered for import, export, the MCP catalog or the assistant. Rule codes, line names, employees, periods and states stay clear, so someone who reads the database still sees who was paid in which period and which pay components a person has, but no amount. Who can read what, and what is not covered, is in [Who can read what](deployment.md#who-can-read-what).

## Calculate a batch

Choose a company, the inclusive dates and a batch kind. Regular payroll covers the eligible days of each contract. The wage for a partial month uses covered calendar days divided by the number of calendar days in that month. A structure on the batch limits the contracts selected. An open attendance or overlapping eligible contracts prevents calculation. If a person changes contract during the period, assign their inputs to the relevant contract.

Rules run in sequence order, with the record ID breaking ties. The batch end date selects the effective rule version. Duplicate versions of the same code in a structure must have disjoint date ranges. Fixed, wage, input, percentage and Luau rules can contribute to take-home pay. Clear **Include in net pay** on informational lines such as employer costs. A percentage can use a previously computed line or the period wage. Categories accumulate each earlier rounded line assigned to that category, including informational lines.

For a Luau rule, declare required earlier rule codes and any dated decimal parameter keys. Configure the parameter values in the standard Dated Parameters model; the company, ancestors and shared values follow the resolver's usual precedence. Use **Test formula** on the rule to evaluate a sample JSON context using the company's rounding. For example, a taxable project bonus can depend on a company-specific parameter and an entered fee basis.

```lua
return money.mul(inputs.PROJECT_FEE, parameters["payroll.project_bonus_rate"])
```

In a sample context, enter money as exact decimal strings.

```json
{"inputs":{"PROJECT_FEE":"1000000"},"parameters":{"payroll.project_bonus_rate":"0.025"}}
```

The result before currency rounding is 25000. The same sandbox provides `wage`, `net_so_far`, `scheduled_hours`, `scheduled_days`, `worked_hours`, `worked_days`, `leave_hours`, `date_from`, `date_to`, `run_kind`, `results` and `categories`. Contract-specific numeric terms, such as a position allowance or an hourly rate, are set under **Contract payroll values** on the employee contract. A formula reads them by code, for example `contract_values.ROLE_RATE`. Each computed payslip freezes the values from its matching contract version. Use `money.add`, `sub`, `mul`, `div`, `cmp` and `round` in the `money` namespace. A returned decimal string preserves the exact amount through currency rounding.

Use **Compute payslips** to run synchronously or select draft batches and use **Compute draft payroll batches** to queue the same operation for the job worker. Open a slip from its batch or the employee form. Payroll staff can inspect the saved contract and input context and the calculation captured for each line. Return a computed batch to draft to change it. Approval freezes its result. Use an adjustment batch for a subsequent correction.

## Accounting and payments

Install `hr_payroll_account`. Choose a general journal for the company and map each payable or employer-cost rule to a debit and a credit account. Mark a rule as memo to explicitly exclude it from posting. Post an approved batch once. Finance can open the journal from a slip, open the source batch from the journal and create a linked reversal from the batch. The original entries and slip amounts remain available for reconciliation.

Install `l10n_id_hr_payroll` for Indonesia. Open a salary structure and install the Indonesian rules. Complete the contract's tax, insurance and wage-base settings before computing. The localization guide documents the effective periods, source regulations, input codes and Coretax/BPJS profiles. [Indonesian payroll](../addons/l10n_id_hr_payroll/README.md)

Install `l10n_id_hr_payroll_bank` to prepare an IDR payment file. Set the beneficiary account, bank code and channel on each employee. Approval freezes one payment destination per employee for the batch. Changes to an employee’s bank account apply to future approvals. For older approved batches that lack a destination, Finance verifies the details and uses **Confirm Missing Beneficiary** before preparing the file. The wizard requires an approved batch and a payment date and debit account. It adds eligible contract slips per employee, excludes zero balances, and shows the number of recipients and control total for the selected channel.

| Bank profile | Provisional export layout |
| --- | --- |
| BSI CUZ | UTF-8 TXT, CRLF, pipe separator. Header contains H, portal File ID, date, debit account, recipient count, IDR and total. Detail contains D, beneficiary account, IDR, amount, reference and name. |
| Mandiri Kopra | UTF-8 CSV, CRLF, comma separator with quoting. Header contains P, date, debit account, recipient count and total. Detail contains account, name, IDR, amount, bank code and reference. |

Both assumed layouts use YYYYMMDD and preserve leading account digits. The CUZ demonstration establishes the File ID and TXT workflow. Kopra publishes supported file types and makes the active template available in the upload menu. Column definitions for these profiles still require a portal preview with a synthetic batch before operational use. [BSI payroll](https://www.bankbsi.co.id/produk%26layanan/tipe/bisnis/parent/produk/layanan-payroll-perusahaan) · [CUZ demonstration](https://www.youtube.com/watch?v=MCz9asFTBA0&t=406s) · [Mandiri Kopra](https://www.bankmandiri.co.id/en/services-kopra-cash-management)

## Historical payroll

Install `hr_payroll_history` and use the Odoo 16 payroll profile in IndoERP migration-tools to map the source companies and employees. Prepare and review the private configuration for live rules and tax control totals. Historical slips keep source status, line values, worked days, inputs and links to shared source journals. The migration-tools profile documents preparation, reruns and reconciliation. [Migration tools](https://github.com/IndoERP/migration-tools)

When a finalized source slip arrived before its tax classification, a payroll manager can open **Historical Payslips**, select the slip and choose **Review tax basis**. Enter the signed taxable gross, withholding, eligible pension and religious deductions, including explicit zeroes. Cite the approval document. A refund can carry negative withholding. The slip must link to a native employee. Each decision records its author, timestamp and payroll revision. To correct it, select the same slip and supersede its latest decision. Return affected computed batches to draft and recompute before approval.

The benchmark drivers use synthetic employees and compare every persisted line and take-home amount across both engines. [Reproducing the payroll benchmark](../scripts/benchmarks/payroll/README.md)
