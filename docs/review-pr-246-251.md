# Integration review of PRs #246–#251 (DRAFT)

This branch preserves the original PR commits and contains review remediations.
It is not a merge approval. The submitter must review the changes and ensure
contribution rights. Commit sign-off is optional. No production deployment is authorized.

| PR | Remediation | Remaining acceptance criteria |
| --- | --- | --- |
| 246, 249 | Shared accounting rule engine; visible-document scope; combined/foreign-currency amounts marked unavailable. | Exact order attribution including non-order lines, currency policy, ACL behavior, consolidated invoice/bill integration tests, cache invalidation and list/form reads. |
| 247 | Exclude common local secrets; tracked-source build context; deployment documentation and readiness smoke script. | Build and run the image with isolated PostgreSQL 18, verify addon identity, mount permissions, UI assets and upgrades. |
| 248 | Infer legacy profile only from a sole complete binary pair; reject ambiguous choice; persist after successful restart; regression script. | Test old fast/release installations, profile switching, reset, clean-cache, interrupted rebuild and server reuse on supported hosts. |
| 250 | Revalidate product/lot scope, bound aggregate groups and add a forged-expansion regression test. | Non-superuser and serial/lot tests, large-data query plans, historical corrections. |
| 251 | Projection withdrawn (see `valuation-journal-coverage.md`): its rows tripped the bundle and costing-method guards of `stock_account`. The Stock Card takes its value columns from the cost distribution ledger through `stock_card_account` (whole-company scope, stock managers). | Historical backfill, landed-cost attribution, category evidence, unsupported costing events, GL reconciliation. No monetary reporting certification. |

## Agent Kit verification

Use the official [ERPForAll Agent Kit](https://github.com/IndoERP/erpforall-agent-kit).

```sh
erpforall-addon-graph impact $(git diff --name-only 41dc614a1e278f3a35f07d3d5b73cb3c4ea19ece)
for addon in account sale_payment_status purchase_payment_status stock stock_card valuation; do
  erpforall-addon-lint --strict "addons/$addon" --addons-path addons || exit 1
done
bash scripts/test-install-profile.sh
cargo fmt --all -- --check
python3 -I scripts/check-layers.py
python3 -I scripts/affected-packages.py --base origin/main --format json
scripts/check.sh -p erp-addon-account -p erp-addon-sale-payment-status -p erp-addon-purchase-payment-status -p erp-addon-stock-card -p erp-addon-stock -p erp-addon-valuation -p erp-suite-sale -p erp-suite-stock -p erp-cli --tests
```

Run with PostgreSQL 18 and cargo-nextest. The Cargo.lock change may expand the
affected plan; verify the scope. Investigate seven reported baseline stock
failures separately. Use the toolkit's test-level receipt before approving.
No automated ERP build, integration test, Docker test, benchmark or toolkit
lint has been run for this integrated revision. Keep the PR in draft until
the technical and accounting acceptance criteria are satisfied.

## CI and review follow-up

The initial CI run (47745756172) passed the layer check but stopped at three
Rustfmt differences; DCO also failed for three new non-merge commits. The
reported formatting differences have been applied. The payment lineage guard
now also detects unlinked commercial items; a sales integration regression
test was added. No compilation result is claimed for the new revision.

See [self-hosted CI](self-hosted-ci.md) for the new manual test workflow. Keep
the branch in draft; the historical valuation/backfill and exact order
allocation design remain unresolved. Preserve the original PR commits.
The maintainer has removed the mandatory DCO CI check; voluntary sign-offs remain valid.

## v1.0 packaging follow-up

The optional manual release-candidate packaging step builds only after
passing scoped normal or full advanced validation for the exact clean
revision. It does not publish a stable release or image. See
[release preparation](release-v1.md). Rust compilation, database readiness
and accounting acceptance remain required; no artifact build has been run
for this revision yet.

## RC publication automation

The dedicated release/v1.0-rc branch runs scoped normal tests only, using
scripts/rc-packages.txt. Passing receipt and runtime build smoke gate a
separate hosted publisher that allocates a numeric v1.0.0-rc.N pre-release,
publishes its matching GHCR image and advances the rc alias. No stable
release, main merge or production deployment follows automatically.
The release branch, runner group and environment must remain trusted.
See [release guide](release-v1.md). Full Rust compilation, normal tests,
image build and publication are not claimed until the workflow reports
their actual results.

## Normal CI failure triage (run 47752691632)

Clippy succeeded. Nextest ran 1859 tests: 1815 passed, 43 failed, one timed
out, and 34 were skipped. Test execution was 2412.565 seconds (40m12s),
after a 6m53s test compile. The failures include stock harness/topology and
security assertions, accounting/installed-manifest assertions, browser
prerequisites (missing esbuild/UI compiler), AI-budget assertions, addon
artifact identity changes during concurrent tests, and a full-addon install
timeout. These are not all attributable to the PostgreSQL container; the
seven stock failures need a separate baseline comparison. Do not waive them,
alter assertions merely to get green CI, or claim a passing release receipt.

The next iteration uses native PostgreSQL 18 per run, prepares browser
dependencies, limits test/build concurrency, fails fast on normal failures,
and cleans the cluster and test target on exit. Full-scope successful normal
validation remains the RC gate. Receipts/artifacts are uploaded before
deleting the run-owned output; no production service or global cache is
pruned. The previous shared target is not automatically deleted because its
ownership/use outside these jobs has not been verified.

## Existing native PostgreSQL service

Run 47766518837 passed hosted Rust static checks, but stopped before Rust
tests because initdb/PostgreSQL 18 server binaries were not available in the
runner's expected path. Use the maintainer-provisioned local erpforall login
with CREATEDB instead. Credentials are supplied outside git; server version,
role and extension preflight remain mandatory. Exact-run database tags and
ownership restrict cleanup. Do not use a production cluster or broad database
sweep. The prior 43 failures are still unverified until actual normal tests run.

## CI #701 follow-up

Native PostgreSQL 18 on port 5436 passed preflight; Clippy and Rust test
compilation completed. Nextest stopped after 373 tests (372 passed, one failed)
when the stock batch identity regression tried to create another company
after deliberately rejected stock operations. Provision the alternate company
before those operations and isolate each expected refusal in a savepoint;
retain the batch/link assertions and verify final state. The remaining normal
tests were not executed. Collect failures in one normal run by default instead
of stopping at the first failure, to reduce repeated rebuilds during repair.
No test exclusions or release-gate changes. Cleanup succeeded in run #701.

## PostgreSQL fixture roles follow-up

The dedicated PostgreSQL 18 service was reachable, but the earlier preflight
incorrectly prohibited CREATEROLE. Security/role integration fixtures in
stock lines_schema, CLI native_http, uom_grants, sql_object_publication,
and testkit read_only_role create temporary PostgreSQL roles, grant object
privileges, and exercise ownership and SET ROLE. The CI database administrator
therefore needs CREATEROLE and createrole_self_grant = 'set, inherit', while
remaining NOSUPERUSER, NOREPLICATION and NOBYPASSRLS. Validate before building
with a transactional CREATE ROLE/SET ROLE/ROLLBACK probe. The running #703
job log was not yet downloadable; this correction follows verified fixture
requirements, not a claim that every reported ACL failure has this cause.
The existing cleanup continues to remove exact-run tagged databases only;
fixture roles are cleaned by their tests, and failed tests can leave roles
requiring separate inspection. Never perform global role or database cleanup.

## CI #705 attempt 2: 18 failures

1859 tests executed; 1841 passed, 18 failed, 34 previously skipped. Authentication,
role preflight and cleanup succeeded. No test exclusions were added.

Nine stock/sale tests confused group XML IDs with Settings toggle keys;
use the exact settings-panel keys, including lot tracking for serial ACLs.
Two account installation tests share the oracle: include the Budget Account
Groups menu and receipt actions with their exact domains. Release ended AI
search fixture transactions to return pool connections. Update the browser
fixtures for Discuss's short route, the explicit one2many line form button,
and the model selector. Only the vendor catalog in the browser UI test is
stubbed; the real endpoint, authentication, CSRF and upstream protocols are
independently tested. Browser reads and writes still use the native server.
Two lifecycle secret-leak assertions matched the old password embedded in
public database names; retain those assertions and use a random secret.
The maintenance fixture transfers ownership and revokes system-function ACLs;
a restricted persistent role cannot perform all of those operations. PG18
server binaries are now installed: use a disposable native initdb cluster
under the runner with a private administrator, random password and loopback
port, and remove the whole cluster including roles after tests. No Docker,
sudo, host-service changes or connection to the existing PG18 on 5436.

The next exact-SHA normal receipt must validate the changes; none of the
18 failures is declared fixed by edits alone.

## CI #707 follow-up: four failures and one timeout

Private native PostgreSQL startup, role-sensitive integration tests and cleanup
passed. Nextest ran 1859 tests: 1854 passed, four failed and one timed out;
34 pre-existing skips remained. Static and web checks passed.

- Approval browser canonical route: assert /erp/workflows-<action> after
  following the legacy action bookmark (retain the rest of the approval flow).
- Served Accounting/Inventory: confirm representative disabled actions return
  Access, enable the actual feature settings and the company cash-rounding
  field using the real RPC, and continue to require every action/subview to
  open before and after lifecycle changes. Fix the actual bank-statement
  list by removing the unsupported optional attribute from matched_batch_id;
  retain its domain and the column. No general UI validation relaxation.
- Stock topology: enable Packages before asserting ordinary-user ACL denial.
- Pick/pack/ship: run order confirmation, refused early validation, assignment
  and each validation in their own transactions as the native UI does. Keep
  all quantity/stage assertions and the ascending stock-balance lock rule.
- Stock Card: the exact all-addon install test passed #705 in 293.966s and
  timed out at 300s in #707. Give only this test a ten-minute bound and reserve
  the nextest slots, log installation progress and explicitly clean its DB.
  Keep the existing addon set and checks unchanged, with no new skips/retries.

These fixes require a new normal receipt on the exact revision; no release
or successful test verdict is inferred from the patch alone.
