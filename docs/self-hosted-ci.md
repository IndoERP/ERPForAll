# Rust verification on a self-hosted runner

Hosted CI performs Rust formatting, layer and Cargo metadata checks,
shell regression tests and affected web checks. It does not require DCO sign-off. It never runs Cargo
compilation, Clippy, nextest or workspace doctests. The previous scheduled
and manual hosted full Rust build has been removed. Run advanced validation
explicitly on an isolated self-hosted runner before promoting to stable.

## Provisioning

Use an isolated Linux x86-64 VM, dedicated to ERPForAll, not a production
server. A useful starting size is 16 CPU cores, 64 GiB RAM, 1 TiB NVMe.
Install Git, Python 3.10+, Bash, rustup, lld, a Docker-compatible daemon
accessible to the runner account, cargo-nextest, and the pinned web toolchain
if needed. The runner needs outbound access for Cargo, Rustup, container images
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
Set `CARGO_TARGET_DIR` in the runner environment to a dedicated fast disk if
the default sibling-of-checkout directory is insufficient. Do not share the
build cache with untrusted jobs. Monitor usage and prune only on that runner.

Normal/advanced use a short-lived PostgreSQL 18 container bound only to
loopback on a dynamically assigned port, with an ephemeral random password.
The script never uses a production DB. No deploy or upgrade is performed by
Agent Kit. The workflow publishes JSON test receipts, not the database
credentials, and removes the per-run database on exit. Clean up an orphan
container manually after a hard cancellation if necessary.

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
