# Point of Sale backend

Install `point_of_sale` to enable register operations, Promotion Manager and Membership. Add `pos_restaurant` for table service. **Point of Sale → Overview** shows the active cashier and shift for each register, shift sales and refunds, and its last closing variance. When a register is idle the card shows the next scheduled shift or the last closed one. A cashier sees shifts available under their role.

## Set up a register

1. Select the company, assortment, company-currency pricelist, outgoing and incoming stock operations. Set a common store code for terminals that share promotions.
2. Select a sales journal for customer invoices, a general journal for closing, revenue, cash, transfer and variance accounts. Set the cash variance tolerance. Add named payment methods and their posting accounts. Cash uses the register's cash account. Voucher tenders use the membership finance profile's clearing account.
3. Configure promotion campaigns and their offers. Use **Promotions → Simulate a Basket** to inspect discounts, gifts and exclusions for a particular basket, store, date and combination of tenders.
4. To accept members, select a program, its operating company, participating companies and program currency. Configure each company's membership finance profile before processing settlements.
5. Schedule a shift, assign its cashier and opening float, then open it. Cash movements require a reason. At close, enter the physical count. A manager must explain a discrepancy that exceeds tolerance.

When demo data is enabled, the two example IDR registers are in Jakarta and Bandung. The demo member earns 10 points on a Rp100,000 sale in Jakarta. In Bandung the member exchanges 5 points for a Rp500 voucher and spends it with Rp49,500 cash on a Rp50,000 purchase. The two closed shifts and their settlement documents can be inspected alongside two scheduled shifts for practice. The Jakarta campaign has an optional `DEMO10` promotion code. All menus use the native ERP back office.

## JSON-2 v1

Use the existing authenticated `POST /json/2/{model}/{method}` route with the caller's selected company. Record methods take `ids: [id]`. Use the framework's UUID `Idempotency-Key` header for a retried write. In addition, each register receipt has a stable business key scoped to its originating shift.

| Model | Method | Inputs |
| --- | --- | --- |
| `pos.session` | `action_open` | Scheduled shift ID |
| `pos.session` | `catalog_v1` | Open shift ID. Returns a catalog ID, products and quantity tiers, tax definitions, available tenders and offline promotion definitions |
| `pos.session` | `catalog_changes_v1` | `previous_id` from the same shift. Replace changed products by ID, remove `removed_product_ids`, and replace `gift_products`, promotion definitions and payment methods. Gift-only products can be awarded by a promotion. The returned catalog ID identifies the new pricing basis |
| `pos.session` | `quote_v1`, `submit_v1` | `payload` containing a JSON-encoded cart. A quote accepts empty payments. Submission requires sufficient valid tender |
| `pos.order` | `receipt_v1` | Receipt ID. Reads the stored items, allocations, totals and tenders for reprinting |
| `pos.order` | `refund_v1` | Customer Service Returns or Retail Manager. `payload` containing a return against this receipt |
| `pos.order` | `accept_late_v1` | Manager. `session_id` of an open shift on the original register |
| `pos.session` | `cash_movement_v1`, `close_v1` | Signed decimal string `delta` and `reason` for a movement, or decimal string `counted` and `note` for closing |

Example cart, shown before encoding it as the `payload` string. IDs are examples. Obtain product and method IDs from the register.

```json
{
  "key": "terminal-02-00087",
  "lines": [{"key": "item-1", "product_id": 14, "qty": "2"}],
  "payments": [{"method_id": 3, "amount": "100000"}],
  "expected_total": "100000"
}
```

Use decimal strings for quantities and amounts. A cart accepts up to 256 lines and 16 tenders in a 256 KiB payload. Optional fields are `partner_id`, `member_id` (card ID), `code`, `invoice` and `catalog_id`. Request an invoice with an identified customer. Store the accepted order ID, receipt number, state, total and cash change. Repeating an identical cart with the same key returns its receipt. Reusing the key with different content raises a conflict.

For an offline sale retain its catalog ID and original `expected_total`. The server replays the stored price tiers, taxes and offline offers. Shared-quota promotions and voucher spending need a live connection. A sale arriving after close returns `review`; a supervisor accepts it into another open shift before stock, member points and settlement take effect.

Customer Service can look up receipts in the selected company and process refunds through an open shift assigned to them. A Retail Manager can process a refund through another open shift in the company. A refund payload contains `key`, `session_id`, `reason`, `lines` of `{line_id, qty}`, and `payments`. Specify explicit tenders, or send an empty payments array and either `refund_method_id` (exact automatic cash/bank reimbursement) or `issue_voucher: true`. Voucher restoration references the original voucher. Receipt line IDs are available from `pos.order.line_ids`. The last partial return receives any remaining currency rounding. A requested invoice or credit note must reproduce the recorded tax allocations.

## Desktop middleware and register events (1.1)

For the store service, desktop command queue, device bridge and pilot acceptance criteria, see the guide named `pos-middleware-plan.md`.

A desktop middleware can submit the same cashier commands and retrieve their results over JSON-2. Preserve the cashier identity, register, shift, original payload, receipt business key and request UUID across retries. Use separate credentials for reading events. An integration reader subscribes in two steps: give a dedicated user **Register Event Reader**, then add that user under **Registers → Middleware event readers** on each permitted register. Grant access to the relevant company and restrict the user's read-only RPC key to model `pos.config`, method `events_v1`. Store credentials on the middleware host. The role grants read access to assigned registers and their events. It has no POS command grants. A cashier using the web client can read events for their own shifts, and a Retail Manager can read them within the companies they can access.

Call `POST /json/2/pos.config/events_v1` with `Authorization: Bearer …`, `X-ERP-Database`, and JSON such as `{"ids":[7],"context":{"allowed_company_ids":[2]},"after":0,"limit":50}`. Read calls omit the idempotency header. The response shape is illustrated in the Neon guide (`pos-web-neon-plan.md`, section 5).

| Event type | Resource | When it becomes visible |
| --- | --- | --- |
| `shift.opened` / `shift.closed` | `pos.session` | Opening or closing has committed, including any closing journal. |
| `cash.moved` | `pos.cash.event` | An explicit cash-in or cash-out has committed. |
| `receipt.review_required` | `pos.order` | An offline receipt reached a closed shift and is waiting for review. |
| `receipt.paid` | `pos.order` | The sale settled, including acceptance into an open shift after review. The event's session identifies the settling shift. |
| `receipt.refunded` | `pos.order` | The refund settled. Its resource identifies the return receipt. |

The feed starts with operations committed after installation or upgrade. It keeps its journal in the ERP database. Each register serializes the allocation of positions within the business transaction. Replaying a previously accepted receipt returns the existing result. A page has 1–100 requested items, an exclusive numeric cursor (`after=0` starts the stream), `has_more`, and a `next_cursor` that equals the input on an empty page. Read access can create visible gaps. Scope each checkpoint to this database incarnation, reader, company and register. Timestamps are Unix milliseconds for display. Order by sequence. Fetch additional business details through authorized reads. Existing kitchen tickets and catalog changes have their own APIs.

### Deliver to RabbitMQ

The optional [relay](../../integrations/pos/rabbitmq_relay.py) runs on a Linux or macOS middleware host with Python 3.10+ and the pinned [AMQP dependency](../../integrations/pos/requirements.txt). Desktop subscribers can use any AMQP 0-9-1 client. No broker credentials are needed on a web terminal or the ERP server.

1. Create a durable topic exchange named `erpforall.pos.v1` in a dedicated vhost. Provision a durable queue per subscriber, bind `<source-uuid>.<company_id>.<register_id>.#` and give each consumer read access only to its assigned queues. Give the relay publish access to this exchange. Keep a stable source UUID for one database incarnation and rotate it after a reset or rewind.
2. Provide `POS_ERP_API_KEY` and `POS_AMQP_URL` through the service's secret store. Use HTTPS and AMQPS with trusted certificates. Plain connections are accepted for loopback development. Provide a private, persistent directory for the cursor file and a separate file per subscription. When changing reader, destination vhost or source, choose a fresh checkpoint and provision its consumer before starting. Run one active relay per subscription.
3. From a virtual environment run the following, replacing the example scope and UUID.

```sh
python -m pip install -r integrations/pos/requirements.txt
python integrations/pos/rabbitmq_relay.py --erp-url https://erp.example.com \
  --database retail --company 2 --register 7 \
  --source 5255cf8e-d145-4bd5-a27a-d1ec07ffce61 --cursor-file /var/lib/pos-relay/jakarta.json
```

Each persistent message contains `{version: 1, source, event}`. The routing key is `<source>.<company>.<register>.<event.type>` and message ID is `<source>/<event.event_id>`. The relay drains pages immediately and checks again after two seconds when caught up. It checkpoints after broker confirmation. Unroutable messages, a refused request, invalid data or a lost connection stop the worker with its last confirmed checkpoint. Run it under a supervisor with restart backoff and alert on repeated failures. Set `--once` to forward at most one page. The consumer stores the event ID and the resulting local effect atomically before acknowledging. A crash after publish can repeat a message. A broker confirmation proves acceptance by the broker. Physical printing requires its own job and outcome tracking.

## Member transactions

The Membership Desk can enroll members or redeem points. Cashiers can scan a member card and reserve an existing voucher. Use `membership.voucher.reserve_v1(code, reference, amount)` online. Pass the returned `voucher_id` and the same reference as `reservation` on the voucher tender. Use `release_v1` on the voucher if the customer abandons payment. The member card offers `refresh_balance_v1`, `redeem_voucher_v1(reference, points)` and `redeem_reward_v1(reference, reward_id, quantity)`. Redemption references are stable per operation. Merchandise gifts have a separate stock delivery step. Network finance can trace participating-company settlements to the member ledger and the corresponding accounting moves.

## Restaurant

Open a check with `pos.session.open_check_v1(name, guests, table_id)`. Omit the table for takeaway. On `pos.restaurant.check`, use the current `expected_revision` for changes. Clients reload the check after a revision conflict.

| Operation | Arguments after the revision |
| --- | --- |
| `add_item_v1` | JSON string `item` with product, station, course, decimal quantity and optional note |
| `change_quantity_v1` | `line_id`, new decimal `qty` |
| `send_course_v1`, `update_ticket_v1` | Course number, or ticket ID and next state (`ready`, `served`) |
| `move_table_v1`, `merge_check_v1`, `cancel_check_v1` | Destination table, or source check and its revision, or no further arguments |
| `quote_bills_v1`, `checkout_v1` | JSON string `options` with retail tender/member options and optional JSON string `split` |

Split by amount with `{"amounts":["40000","60000"]}` or by item with `{"items":[{"item-41":"1"},{"item-41":"2"}]}`. The shares must cover the original check, including gifts. Checkout produces one posted retail receipt and the allocated bills. Stock fulfilment currently accepts untracked products. Items that require explicit lot or serial selection must use a stock workflow that supplies those details.
