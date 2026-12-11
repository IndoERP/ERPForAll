# Run the release candidate with Docker

Install Docker Engine with Compose v2 (or Docker Desktop) and curl. From the
checkout, run:

```sh
scripts/install.sh --docker
```

The standalone script also works outside a checkout:

```sh
curl -fLO https://raw.githubusercontent.com/IndoERP/ERPForAll/main/scripts/install-docker.sh
bash ./install-docker.sh
```

Open <http://127.0.0.1:8069/erp>. Sign in as `admin` using the initial
password in `~/.erpforall/docker/private/admin-password`. On first install the
script verifies an administrator login with a CSRF token, a session cookie
and an authenticated visit to the ERP. Use **Apps** to install additional
applications. The initial database includes the web client, Contacts and demo data.

The default application image is the public
`ghcr.io/indoerp/erpforall:rc` for **Linux amd64**. Other architectures need
Docker's amd64 emulation. A fresh installation resolves the tag once and saves
the registry digest. Supply a GHCR tag (without the Git tag's leading `v`)
or a full image reference to select a specific candidate:

```sh
scripts/install.sh --docker --tag 1.0.0-rc.1 --port 8070 --state-dir "$HOME/.erpforall/rc1"
```

For a digest pin use `--image ghcr.io/indoerp/erpforall@sha256:<digest>`.
The release's `RELEASE.json` contains the digest. See the
[release guide](release-v1.md).

## State, credentials and restart

Each installation owns a Compose project, bridge network, PostgreSQL 18
data volume, configuration volume and runtime volume. PostgreSQL uses separate
owner, request, node and maintenance roles. The ERP runs as the image's
unprivileged `erp` user. A non-root Nginx TCP relay shares its network
namespace so the direct-mode server keeps its loopback socket. Only the
loopback HTTP port is published on the host. This setup is for local use.

Run the same command again to start stopped containers using the saved port,
application digest and data. The administrator can change their password
after the first login. To inspect, stop or start the installation using Compose:

```sh
cd "$HOME/.erpforall/docker"       # or your --state-dir
docker compose ps
docker compose logs --tail 30 app
docker compose stop
docker compose up -d
```

Keep the state directory private and back it up together with PostgreSQL and
runtime data. To try a second candidate side by side, use a different state
directory **and** port.

## Build the image from source

```sh
git archive HEAD | docker build -t erpforall:local -
```

Operators with an initialized PostgreSQL database can supply their own
role-separated configuration following the [deployment guide](deployment.md).
The image contains the matching native addons at `/srv/erp/addons` and
the client asset manifest at `/srv/erp/assets/manifest.json`. For a
disposable configured database, `scripts/smoke-docker-image.sh` checks
readiness. To run the complete local-install smoke against a released
image, use `scripts/tests/install-docker.sh`.
