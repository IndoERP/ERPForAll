# WASM addon completeness — PR acceptance gates

This branch starts from main, independently of the release integration branch.
The contract remains WIT ABI 1.0. A draft PR and a test-first commit are not
proof that the tests are green.

## Implemented in this slice (awaiting execution and review)

| Area | Scope | Evidence required |
| --- | --- | --- |
| Model declarations | JSON, monetary, date_range, datetime_range, one2many, generated many2many | Valid/invalid declaration unit tests; actual installed package |
| Runtime codecs | JSON and temporal ranges, including nullable values and exact timestamps | Scalar and column tests; actual guest ORM read/write roundtrip |
| Guest relational API | Typed link, unlink, delete, clear and set | Lifecycle fixture exercises link and clear; remaining command and denied-operation cases required |
| Lifecycle | Install a real unlinked guest, write/read data, upgrade and uninstall | PostgreSQL component test |
| Frozen ABI | Do not silently reinterpret UUID, Xid8, TimestampTz, BigInt or binary as an ABI1 scalar | Existing native-field refusal tests |

Explicit physical many2many tables are rejected; generated names use the
normal registry rules. Nested relational create/update is not implemented
by this slice. Create/update the target through the ordinary checked ORM
operations instead. A new field must not weaken existing ACLs, record
rules, company boundaries or core constraints.

## Reproducible test gate

From a reviewed checkout with the pinned Rust toolchain, Python 3, and
PostgreSQL 18 server binaries:

```sh
bash scripts/wasm-validation.sh --unit
bash scripts/wasm-validation.sh --integration
```

The first command runs focused host/module unit tests and compiles the
real wasm32-wasip2 component. It explicitly does not prove database behavior.
The second includes native PostgreSQL 18, module lifecycle integration,
and component-dependent tests normally ignored. Both use an owned temporary
Cargo target. The second starts a private loopback cluster with random
credentials, checks its identity, and removes only the private resources
after execution. No production database, Docker or global cache pruning.
Persistent CI runners must only execute reviewed revisions.

The public PR workflow runs the unit/guest gate on an ephemeral hosted
runner. Integration remains a required maintainer verification, not a
claimed passing automated check. For full CLI package/browser coverage,
the existing scripts/wasm-poc.sh is still needed with a disposable database.

## Remaining scope and test-first acceptance

These are open implementation tasks, not completed features. Do not
merge on the assumption that ABI1 business-field parity closes them.

| Gap | Required behavior and regression cases |
| --- | --- |
| Onchange | Request-local draft records; changed fields and dependency ordering; typed warning/value results; no persistent mutation; rejected forged IDs, ACL/company escape and recursion |
| Compute parity | Asynchronous ORM reads with explicit read capabilities; chained native/WASM overrides; relational dependencies; null/JSON/range values, recompute and rollback; deterministic errors for prohibited writes and cycles |
| ABI2 native scalars | Versioned host and SDK negotiation; keep existing ABI1 packages readable; lossless BigInt, UUID, Xid8, TimestampTz and binary; null, limits, malformed payloads and cross-version refusal |
| Relational completeness | Nested create/update with explicit typed commands; all operations, duplicates, missing records, company checks, denied create/write/unlink, cascade and rollback; no unrestricted relation-table reuse |
| Other field metadata | Related fields, named digits, dynamic selection/default/inverse support after checking native semantics and security; malformed and forbidden redefinitions refused |
| Package automation and UI | Audited package-declared actions and versioned upgrades; frontend artifact verification; test legitimate action and view execution and reject tampering, privilege escalation and unsupported assets |
| Outbound HTTP | Explicit per-package capability, destination allowlist and bounded time/body; DNS/redirect revalidation, reject private/loopback/metadata destinations; prove unapproved access denied and revoke grants on upgrade |
| Temporary filesystem | Isolated per-instance storage, quotas, lifecycle cleanup, no ambient host filesystem; reject traversal, symlinks and access to other instances |
| End-to-end regression | Real components, mixed native/WASM dependency trees, ACL/company tests, failure rollback, upgrades/uninstalls and multi-node refresh |

Native security boundaries, ORM method authorization, and forbidden arbitrary
SQL/host access are intentional restrictions, not feature gaps to bypass.
Luau event automation is a separate architecture concern from WASM runtime
compatibility.
