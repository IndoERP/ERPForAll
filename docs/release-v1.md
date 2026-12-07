# ERPForAll v1.0 release preparation

## Candidate, not stable release

The distribution version is `1.0.0-rc.g<12-character source SHA>`. The
workspace Cargo version is still `0.1.0`: this candidate version identifies
the tested distribution, not a claim that the compiled API is stable.
No final v1.0 tag, GitHub Release, GHCR publication or production deployment
is performed by this workflow. No multi-architecture build is claimed.

## Build on an isolated self-hosted runner

Review the exact workflow SHA and protect runner access as described in
[self-hosted CI](self-hosted-ci.md). Do not execute untrusted PRs on a runner
sharing a Docker daemon or network with business systems. LLD, Docker,
Rustup and cargo-nextest must be available to the runner user. The combined
test and release job needs sufficient disk both for Cargo and Docker; the
release script requires 120 GiB free at startup on the output and Docker
volumes. This is a minimum, not a peak-usage guarantee. Default release
compile parallelism is six jobs; do not prune unrelated Docker resources.

Dispatch CI for the reviewed integration branch with `level=normal` and
the complete explicit package list in the runner guide, or `advanced` and
an empty package list. Set `release_candidate=true`. The normal/advanced
Agent Kit validation must pass first. The release script independently
checks its receipt and refuses a different SHA, dirty worktree, basic-only
or incomplete package scope.

If the Actions UI still exposes only the old workflow on main, do not
dispatch it. On an isolated host, check out the reviewed revision and run
Agent Kit normal or advanced with a receipt directory outside the checkout.
Then use:

```sh
export ERPFORALL_CI_RECEIPTS=/absolute/path/to/agent-kit-receipts
bash scripts/build-release-candidate.sh /absolute/path/to/empty-output-directory
```

The build uses `cargo build --release --locked` inside the Docker build,
sets the binary build identity to the reviewed commit, and packages the
native distribution from that same final runtime image (no second release
compile). The UI addon selection matches the local installer. It runs a
read-only, network-disabled container smoke for binary startup, assets and
non-root user. This is not a database readiness or business-flow smoke.

## Outputs

- `erpforall-1.0.0-rc.g<sha>-linux-amd64.tar.gz`: optimized Linux x86_64
  binary, addons, built assets, project licenses and deployment guide.
- `erpforall-1.0.0-rc.g<sha>-linux-amd64.docker.tar.gz`: Docker image archive,
  local tag `ghcr.io/indoerp/erpforall:1.0.0-rc.g<sha>`.
- `erpforall-1.0.0-rc.g<sha>-source.tar.gz`: matching source, including
  vendored source and license notices.
- `BUILD.json`, `validation-receipt.json` and `SHA256SUMS`: provenance,
  sanitized passing test receipt and artifact checksums.

Download from the Actions run's candidate artifact. Verify the files before
loading:

```sh
sha256sum -c SHA256SUMS
gzip -dc erpforall-1.0.0-rc.g*-linux-amd64.docker.tar.gz | docker load
```

The native binary is built against the Debian bookworm runtime environment;
verify system-library compatibility on the target Linux distribution.
Use PostgreSQL 18 and an isolated test database with the deployment guide.
No image is pushed to a registry by this job, and no stable version is
created. The image archive and other output files remain on the runner
until its temporary storage is cleaned; Actions artifacts expire after 14 days.

## Before the first stable release

Resolve all review findings and tests for PR #252, including valuation
coverage/backfill, costing events, exact invoice attribution and GL
reconciliation. Run full advanced validation on the exact intended
revision, test upgrade and rollback on a database copy, run the real
PostgreSQL-backed Docker readiness and workflow smoke, validate the native
artifact identity and UI assets, and review license obligations for
redistributed dependencies. Confirm the product/workspace versioning
strategy, API compatibility, migration policy and release notes with
maintainers. Verify contribution rights, merge reviewed changes, and advance
`stable` only after full tests pass per AGENTS.md. Only then prepare and
approve `v1.0.0` publication and immutable image tags from that tested
revision. Never promote a candidate merely because it compiled.
