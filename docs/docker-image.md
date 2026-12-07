# Single-node Docker image (development)

Use only committed, reviewed source as the build context. Do not put secrets
in source-controlled files, build arguments, image layers, or logs.

```sh
git archive HEAD | docker build -t erpforall:local -
```

The image needs an initialized PostgreSQL 18 test database and role-separated
configuration as described in [deployment.md](deployment.md). Mount the server
configuration at /etc/erp with permissions readable by the non-root erp user.
Use absolute container paths for addons (/srv/erp/addons), assets manifest
(/srv/erp/assets/manifest.json), and writable runtime state as configured.
The database host must be reachable from the container; localhost normally
refers to the container itself. Publish runtime grants before starting.

For a disposable database, with any needed network arguments:

```sh
scripts/smoke-docker-image.sh erpforall:local /absolute/test-config-directory --network erp-test
```

Acceptance requires non-root execution, successful readiness, and matching
native addon identity. A successful image build alone does not prove these
properties. Verify module install, upgrade and UI assets separately.

## Tested release candidate

For the receipt-gated optimized build and downloadable Docker image archive,
see [v1.0 release preparation](release-v1.md). The candidate build also
packages the matching native binary, addons, assets and source archive.
