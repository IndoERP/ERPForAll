#!/usr/bin/env bash
# Package a reviewed, tested v1.0 candidate, never publish it as a stable release.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[[ "$(uname -s):$(uname -m)" == Linux:x86_64 ]] || {
  echo "Candidate build requires Linux x86_64" >&2; exit 2;
}
[[ -z "$(git status --porcelain)" ]] || {
  echo "Refusing release build from a dirty checkout" >&2; exit 2;
}
revision="$(git rev-parse HEAD)"
version="1.0.0-rc.g${revision:0:12}"
image="ghcr.io/indoerp/erpforall:$version"
receipt_dir="${ERPFORALL_CI_RECEIPTS:?Point to the Agent Kit test receipts for this revision}"
out="${1:?Output directory required}"
mkdir -p "$out"
out="$(cd "$out" && pwd -P)"
root="$(pwd -P)"
case "$out/" in "$root/"*) echo "Output must be outside the checkout" >&2; exit 2;; esac
[[ -z "$(ls -A "$out")" ]] || { echo "Output directory must be empty" >&2; exit 2; }
jobs="${ERPFORALL_RELEASE_JOBS:-6}"
[[ "$jobs" =~ ^[1-9][0-9]*$ ]] && (( jobs <= 12 )) || {
  echo "Set release jobs to an integer between 1 and 12" >&2; exit 2;
}

# A basic/compile-only receipt or a narrow unrelated test run is not enough.
# The integration candidate must cover the affected business addons and CLI.
python3 -I - "$receipt_dir" "$revision" "$out/validation-receipt.json" <<'PY'
import json
import pathlib
import sys
required = {
    "erp-addon-account", "erp-addon-sale-payment-status",
    "erp-addon-purchase-payment-status", "erp-addon-stock",
    "erp-addon-stock-card", "erp-addon-valuation",
    "erp-suite-sale", "erp-suite-stock", "erp-cli",
}
root, revision, output = sys.argv[1:]
passed = []
for path in pathlib.Path(root).rglob("receipt.json"):
    r = json.loads(path.read_text())
    if r.get("revision") != revision or r.get("verdict") != "passed" or not r.get("clean_tree"):
        continue
    scope = r.get("scope") or {}
    if r.get("level") == "advanced" and scope.get("kind") == "workspace":
        passed.append(r)
    elif (r.get("level") == "normal" and scope.get("kind") == "packages"
          and required.issubset(scope.get("packages", []))):
        passed.append(r)
if not passed:
    sys.exit("Need a clean passing normal receipt with all integration packages, or advanced, for this exact revision.")
# Export only the fields needed for provenance, not local paths or step logs.
r = max(passed, key=lambda item: item.get("finished_utc", ""))
safe = {k: r[k] for k in ("revision", "level", "verdict", "clean_tree", "scope", "finished_utc") if k in r}
pathlib.Path(output).write_text(json.dumps(safe, indent=2) + "\n")
PY

# Disk guard: release build, native bundle and image archive can coexist.
docker_root="$(docker info --format '{{.DockerRootDir}}')"
[[ -d "$docker_root" ]] || { echo "Use a local, isolated Docker daemon" >&2; exit 2; }
for volume in "$out" "$docker_root"; do
  df -h "$volume"
  free_kib="$(df -Pk "$volume" | awk 'END { print $4 }')"
  (( free_kib >= 120 * 1024 * 1024 )) || {
    echo "Need at least 120 GiB free on release and Docker volumes" >&2; exit 1;
  }
done

# The archive is the exact source used for the Docker build; no working-tree
# state, local configuration, database passwords or Git credentials are copied.
source="erpforall-$version-source.tar.gz"
git archive --format=tar --prefix=erpforall/ "$revision" | gzip -1 > "$out/$source"
# Dockerfile paths require an unprefixed build context.
git archive --format=tar "$revision" | docker build --platform linux/amd64 \
  --build-arg "SOURCE_REVISION=$revision" --build-arg "CARGO_BUILD_JOBS=$jobs" \
  --label "org.opencontainers.image.source=https://github.com/IndoERP/ERPForAll" \
  --label "org.opencontainers.image.revision=$revision" \
  --label "org.opencontainers.image.version=$version" \
  --label "org.opencontainers.image.title=ERPForAll release candidate" \
  --tag "$image" -

# Runtime-only smoke: no database, network or writable root filesystem.
# This proves the binary starts and packaged files exist; not ERP readiness.
docker run --rm --network none --read-only --entrypoint /bin/sh "$image" -ec '
  test "$(id -u)" -ne 0
  test -x /usr/local/bin/erp
  test -s /srv/erp/assets/manifest.json
  test -s /srv/erp/addons/base/manifest.toml
  erp --help >/dev/null
'

stage="$(mktemp -d)"
container=""
cleanup() {
  if [[ -n "$container" ]]; then docker rm -f "$container" >/dev/null 2>&1 || true; fi
  rm -rf "$stage"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
container="$(docker create --network none "$image")"
bundle="erpforall-$version-linux-amd64"
mkdir -p "$stage/$bundle/bin" "$stage/$bundle/addons" "$stage/$bundle/assets" "$stage/$bundle/licenses"
docker cp "$container:/usr/local/bin/erp" "$stage/$bundle/bin/erp"
docker cp "$container:/srv/erp/addons/." "$stage/$bundle/addons/"
docker cp "$container:/srv/erp/assets/." "$stage/$bundle/assets/"
docker cp "$container:/usr/share/doc/erpforall/." "$stage/$bundle/licenses/"
cp docs/deployment.md "$stage/$bundle/DEPLOYMENT.md"
printf '%s\n' "$revision" > "$stage/$bundle/SOURCE_REVISION"
printf '%s\n' "$version" > "$stage/$bundle/RELEASE_CANDIDATE"
tar -C "$stage" -czf "$out/$bundle.tar.gz" "$bundle"
docker image save "$image" | gzip -1 > "$out/$bundle.docker.tar.gz"

image_id="$(docker image inspect "$image" --format '{{.Id}}')"
python3 -I - "$revision" "$version" "$image" "$image_id" "$out/BUILD.json" <<'PY'
import json
import pathlib
import sys
revision, version, image, image_id, output = sys.argv[1:]
pathlib.Path(output).write_text(json.dumps({
    "source_revision": revision,
    "distribution_version": version,
    "status": "release-candidate-not-stable",
    "platform": "linux/amd64",
    "docker_image": image,
    "docker_image_id": image_id,
    "rust_profile": "release",
    "runtime_smoke": "passed-no-database",
    "database_readiness": "not-run-by-packaging-script",
    "published": False,
}, indent=2) + "\n")
PY
(
  cd "$out"
  sha256sum "$source" "$bundle.tar.gz" "$bundle.docker.tar.gz" BUILD.json validation-receipt.json > SHA256SUMS
  sha256sum -c SHA256SUMS
)
printf 'Candidate %s built locally from %s; artifacts: %s\n' "$version" "$revision" "$out"
printf 'Image %s is a local tag only, not a GHCR publication.\n' "$image"
