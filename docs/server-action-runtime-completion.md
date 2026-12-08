# Server action runtime completion

This draft implements Duplicate Record by invoking native ORM copy, with no new scripting
language, SQL bypass, or change to transaction admission. Empty selection is a no-op.
The existing ORM copy semantics determine what is copied (including field flags and
model overrides), and copy errors propagate so the action caller rolls back.

## Acceptance

- Run the new duplicate tests and full server_actions suite on PostgreSQL 18 with strict
  Clippy. Verify multiple selections, original records, restricted groups, read/create
  rules, model copy overrides, company boundaries, copy limits and rollback on failure.
- Exercise Duplicate Record from list/form with the contextual action UI once integrated.
  The normal result is no navigation; refresh the affected list.

## Remaining runtime plan (not implemented)

1. Update from Sequence: define a typed sequence reference; authorize use in the action's
   company, verify text-compatible targets, respect date ranges, no-gap and rollback semantics,
   and use secured native sequence dispatch. Never make general sequence allocation an
   unchecked user RPC.
2. Create Record: add checked, typed field mappings beyond the rec_name and optional
   relationship. Reuse ORM defaults, required-field and company checks.
   Luau equations are bounded and evaluated under admitted caller authority.
3. Webhook: define a reviewed outbound capability, destination allowlist (including DNS,
   IP/redirect revalidation), bounded delivery, protected secret references, masked
   logging, and transactionally staged durable outbox. Network delivery must happen only
   after commit; use idempotency, retry/backoff and explicit terminal failure.
4. Validate the whole action tree before execution where feasible. Refuse unsupported
   configuration with named errors; never silently emulate unsupported cases.

Tests in this PR have not been executed. No claim that remaining features are delivered.
