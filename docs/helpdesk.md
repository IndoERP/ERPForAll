# Helpdesk

Install **Helpdesk** from Apps and give support staff the Helpdesk Agent or Manager role.
The Project, Sales, Inventory and Accounting connectors are separate installable modules
named helpdesk_project, helpdesk_sale, helpdesk_stock and helpdesk_account.
Each connector installs automatically when its business app and Helpdesk are both installed.
A user initiating an after-sales action also needs access to the source document in its own app.
On an existing deployment, upgrade the Mail addon to 1.6.0 and include `helpdesk` in the web
asset bundle when deploying the rebuilt server. Existing queued email keeps its relay reply address.

## Setting up the support queue

Under **Helpdesk → Configuration → Support teams**, choose the company's agents, time zone,
working days, opening hours, and targets for first response, resolution, and customer updates.
Use **Service holidays** for closures. For a Jakarta team that works weekdays, enter
`Asia/Jakarta` and `1,2,3,4,5`. A ticket opened after closing starts consuming working time
when the team next opens. The team can pause its resolution clock while waiting for a customer.

On a saved team, use **Manage agents** to add or remove members by name. On a routing
tag, use **Manage specialists** to record who covers that specialty. Routing considers agents
who cover all the ticket's tags and selects the one with the fewest open tickets. The ticket
records the reason for the assignment. If no one qualifies, it appears in **Unassigned**
for manual triage. Use **Assign agent** on the ticket for a manual handoff. The queue also
has filters for approaching SLA deadlines and overdue
customer updates. **Reporting → Resolution history** preserves previous resolution cycles
when a customer reopens a ticket.

## Customer communication

Use the ticket form's customer reply for updates the customer should see. Use the internal chatter
for agent collaboration. A portal reporter opens **My Support Tickets** to see progress, reply or
rate the outcome. A public reply can contain a file of up to 512 KiB. The same selected file is included when
an agent replies by email. Under **Helpdesk →
Configuration → Customer Supervisors**, a manager can grant a nominated contact read and
download access to the organization's tickets for one ERP company and revoke that mandate.

## After-sales actions

The Project tab opens or creates a follow-up task. Sales links a customer order or prepares
a quotation. In Returns select the completed outbound transfer, then open the return or
arrange a replacement. In Accounting select a posted customer invoice and open its credit-note
wizard. Reopening a follow-up takes the agent to the existing document. The portal shows
published progress and customer references. Install the Inventory and Accounting connectors
with demo data to inspect the damaged-delivery example.

## Receiving email

Configure the company's SMTP relay and job runner as described in [deployment](deployment.md#company-smtp-relays).
Under **Helpdesk → Configuration → Mailboxes**, create a binding with the team's support
address, team, and a dedicated internal connector user. Give that user an RPC key in the mailbox
company. Each team has one reply address. Use a dedicated support inbox for each binding.
The separate connector process polls IMAP over verified TLS and calls JSON-2 with its own key.

Install the connector on the machine that can access the inbox. Use Python 3.11+ on Linux or
macOS. Run these commands from the checkout in a virtual environment.

~~~sh
python3 -m pip install -r integrations/helpdesk/requirements.txt
python3 integrations/helpdesk/mailbox_worker.py test /private/support.toml
python3 integrations/helpdesk/mailbox_worker.py sync /private/support.toml
python3 integrations/helpdesk/mailbox_worker.py run /private/support.toml
~~~

Example connector configuration for password or app-password authentication:

~~~toml
origin = "https://erp.example.org"
database = "erp"
company_id = 1
mailbox_id = 2
api_key_file = "/private/erp-api-key"
provider = "password"
host = "mail.example.org"
user = "support@example.org"
password_file = "/private/imap-password"
cursor_file = "/private/support-cursor.json"
interval_seconds = 60
import_existing = false
# Set this only when the receiving MTA strips forged results and stamps its own header.
# trusted_authserv_id = "mx.example.org"
~~~

Set the IDs to the actual database records. The worker account must own its private directory
(mode 0700) and every credential file (0600). Use ca_file when the IMAP server uses your own CA.
On first sync the default starts at the current end of INBOX. Set import_existing to true before
first sync to import historical messages. The worker opens INBOX read-only. The cursor advances
after ERP commits the delivery. Keep the cursor, encryption key and encrypted token when moving
the connector to another host. Run one supervised process per configuration.

For Microsoft 365 set provider to microsoft and tenant to the tenant ID. For Gmail set
provider to google. Register the application with the provider and configure the loopback
redirect URI http://127.0.0.1:8765/mailbox/callback. A different callback_port requires the
corresponding registered URI. Add these keys and omit the IMAP host and password.

~~~toml
client_id = "your-registered-client-id"
client_secret_file = "/private/oauth-client-secret"
encryption_key_file = "/private/mailbox-key"
token_file = "/private/support-token.enc"
~~~

Create the encryption key once in that private directory. Run **connect** with a browser on the
connector host, grant mailbox access, then use **test** and **run**. Microsoft requires delegated
IMAP and offline access. Gmail IMAP uses its full-mail scope and external applications may
require Google verification. **connect** replaces a revoked or expired grant.
[Microsoft IMAP OAuth](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth)
and [Gmail IMAP OAuth](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol).

~~~sh
(umask 077; python3 -c 'import sys; from cryptography.fernet import Fernet; sys.stdout.buffer.write(Fernet.generate_key())' > /private/mailbox-key)
python3 integrations/helpdesk/mailbox_worker.py connect /private/support.toml
~~~

**Incoming Mail** shows received messages, the ticket they created or updated, and the reason a
message needs review. For a new email, verify the reporter before linking a portal contact.
Automatic routing of replies checks the reference to an outgoing notification and its recipient
against the current reporter and team, and requires an aligned DMARC pass in the first
Authentication-Results header from the configured trusted receiving MTA. Leave trusted_authserv_id
unset when that boundary cannot be verified. Those replies go to the manager's review queue.
After checking an ambiguous message, use **Review and Route** to publish it to a ticket.
Unsupported MIME, oversized messages and ambiguous replies
are retained in the source mailbox for review. The mailbox form shows connection status and
last successful sync. A neutralized database refuses imports.
