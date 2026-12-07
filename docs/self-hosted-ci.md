# Rust verification on a self-hosted runner

Hosted CI performs Rust formatting, layer and Cargo metadata checks,
shell regression tests and affected web checks. It does not require DCO sign-off. It never runs Cargo
compilation, Clippy, nextest or workspace doctests. The previous scheduled
and manual hosted full Rust build has been removed. Run advanced validation
explicitly on an isolated self-hosted runner before promoting to stable.

## Provisioning

Use an isolated Linux x86-64 VM, dedicated to ERPForAll, not a production
server. A useful starting size is 16 CPU cores, 64 GiB RAM, 1 TiB NVMe.
Install Git, Python 3.10+, Bash, rustup, lld, cargo-nextest, and native
a running dedicated native PostgreSQL 18 server and PostgreSQL client `psql`.
A Docker daemon is needed only for release images, not test databases.
The CLI browser tests also need Chrome/Chromium system libraries; CI prepares
the pinned Node/pnpm dependencies and UI compiler before testing. The runner needs outbound access for Cargo, Rustup, container images
and GitHub. Do not store deployment credentials or connect production services.

In GitHub, open repository **Settings → Actions → Runners → New self-hosted
runner**, follow the generated registration instructions and assign the custom
label `erpforall-rust`. The job also selects the default labels
`self-hosted`, `linux`, and `x64`.

Create the GitHub environment `erpforall-rust-review` and configure required
reviewers and trusted deployment branches where supported. Restrict runner
access to this repository; use an ephemeral or dedicated runner, with no
production credentials, no sensitive mounts and no trusted LAN access.
A label and the environment gate in this workflow are not an authorization
boundary against a pull request that modifies workflow files. Prefer an
organization runner group restricted to selected trusted workflow refs
(`IndoERP/ERPForAll/.github/workflows/ci.yml@refs/heads/main` and, only while
reviewing this draft, the reviewed integration branch ref and
`IndoERP/ERPForAll/.github/workflows/ci.yml@refs/heads/release/v1.0-rc`), if that control
is available to your organization. Restrict access and protect those refs.
Do not attach a persistent, unrestricted runner to a public repository.
If workflow-level runner restrictions are unavailable, use a disposable
isolated host with the manual validation procedure, or a private trusted
validation repository, instead. Review the exact workflow and branch SHA
before dispatch. Never dispatch a fork or an unreviewed branch.

## Run PR #252

In **Actions → CI → Run workflow**, select `review/integrate-pr-246-251`.
Use level `basic` to compile and lint, without PostgreSQL or tests, then
level `normal` for targeted tests. For both levels use the following exact
space-separated input when reviewing the current integration:

```text
erp-addon-account erp-addon-sale-payment-status erp-addon-purchase-payment-status erp-addon-stock erp-addon-stock-card erp-addon-valuation erp-suite-sale erp-suite-stock erp-cli
```

The workflow already exists on the default branch; the selected branch uses
its updated workflow definition. If the UI does not expose the new inputs
until the default branch has the new workflow, use the manual runner
procedure below rather than dispatching the old hosted full build.

The Agent Kit is pinned to the reviewed revision
`bc516afbe4c40fab190d5b72abb24edfadf13e56`. Basic/normal refuse an
unbounded affected plan without explicit packages. Advanced runs the whole
workspace and must have an empty package input. The script refuses builds
below 30/50/100 GiB free for basic/normal/advanced respectively. These are
minimum start thresholds, not guarantees that a full build will fit.
CI sets `CARGO_TARGET_DIR` to a private per-run directory on the runner temp
volume. It deletes that target immediately after tests, including on failure.
Cargo dependency downloads and optionally provisioned sccache remain reusable.
The default is six Cargo build jobs and six nextest threads; configure
`CARGO_BUILD_JOBS` / `ERPFORALL_TEST_THREADS` for the dedicated host. Normal
CI collects all failures in its bounded package scope to avoid recompiling for
each individual failure. Set `ERPFORALL_CI_FAIL_FAST=1` for a fast diagnostic
iteration if needed; successful RCs always require all scoped tests.
Never use a shared build cache with untrusted jobs.

Normal/advanced connect to the existing native PostgreSQL **18** service on
`127.0.0.1:5436` (the runner default) as the dedicated login role `erpforall` with CREATEDB and
CREATEROLE, without superuser, replication or BYPASSRLS. On the dedicated test
cluster only, configure:
```sql
ALTER ROLE erpforall WITH CREATEDB CREATEROLE NOSUPERUSER NOREPLICATION NOBYPASSRLS;
ALTER ROLE erpforall SET createrole_self_grant = 'set, inherit';
```
The second setting lets the test administrator inherit privileges of its newly
created fixture roles and use SET ROLE. It does not grant privileges on
pre-existing roles. Required by role/ownership/security integration tests.
Preflight checks these settings and creates and switches to a probe role
inside a transaction that is rolled back. Do not grant CREATEROLE on a
production or shared application cluster. The admin database
is `postgres`. CI verifies the actual server version, role and pg_trgm
availability before building. For another local PG18 port, set repository
variable `ERPFORALL_CI_PG_PORT`. Do not point this at a production cluster.

Provide the password in environment secret `ERPFORALL_CI_PG_PASSWORD`
(restricted to erpforall-rust-review) or create the runner user's
`~/.config/erpforall/ci-pg-password` with mode 0600 and a single line.
The secret takes precedence. Never commit the password or DSN in this public
repository. No service restart is needed for the file. CI sets an exact
`ERP_TESTKIT_RUN_ID` for the run. On success/failure it drops only test and
template databases that have the expected testkit name, that exact run tag
and ownership by the CI role. Other runs, untagged databases and system
databases are not touched. The native service stays running; no cluster
settings or other databases are changed. The remaining run files and target
are cleaned up as before. Hard kills can require inspecting leftover tagged
or untagged test databases manually.

## Manual fallback before workflow availability

On the isolated machine, fetch the PR branch, check out the exact reviewed
revision, install the Agent Kit separately, and run its checks:

```sh
git fetch origin review/integrate-pr-246-251
git switch --detach origin/review/integrate-pr-246-251
git rev-parse HEAD
erpforall-test basic --no-deploy \
  -p erp-addon-account -p erp-addon-sale-payment-status \
  -p erp-addon-purchase-payment-status -p erp-addon-stock \
  -p erp-addon-stock-card -p erp-addon-valuation \
  -p erp-suite-sale -p erp-suite-stock -p erp-cli
```

Then run normal with the same package list and an isolated PostgreSQL 18
database configured using the testkit requirements. Review the receipt for
the exact SHA and scope. Commit sign-off is optional; never fabricate a
contributor's attestation. Hosted static success does not substitute for a
successful self-hosted normal/advanced receipt. If the retired `dco` job
is still a required status check, remove that check from the repository's
branch protection or ruleset. Keep the technical and security checks in place.

## Automatic release candidate

Only the dedicated `release/v1.0-rc` branch triggers automatic RC builds
and publication. A push runs scoped **normal**, never full/advanced, with
the exact packages from scripts/rc-packages.txt; after passing tests the
runner packages the candidate and a separate hosted job publishes the
pre-release and GHCR image. Add the release workflow ref to the allowed
runner group and environment branches and protect the branch. For manual
test-only runs on other branches leave `release_candidate=false`.
See [release guide](release-v1.md).
