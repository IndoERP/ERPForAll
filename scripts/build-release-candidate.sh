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

# RC packaging accepts only normal tests for the exact package set and revision.
python3 -I scripts/rc-release-gate.py receipt "$receipt_dir" "$revision" "$out/validation-receipt.json"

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

# A disposable BuildKit builder and local tag belong to this packaging attempt.
# Never prune the machine's shared Docker daemon or remove pre-existing images.
if docker image inspect "$image" >/dev/null 2>&1; then
  echo "Candidate image tag already exists locally; inspect/remove that exact tag before retrying." >&2
  exit 2
fi
builder="erpforall-rc-${revision:0:12}-$(date +%s)-$$"
stage="$(mktemp -d)"
container=""
builder_created=0
image_owned=0
cleanup() {
  local status=$? failed=0
  trap - EXIT
  set +e
  if [[ -n "$container" ]]; then docker rm -f "$container" >/dev/null || failed=1; fi
  if (( image_owned )) && docker image inspect "$image" >/dev/null 2>&1; then
    if [[ "$(docker image inspect "$image" --format '{{index .Config.Labels "org.opencontainers.image.revision"}}')" == "$revision" ]]; then
      docker image rm "$image" >/dev/null || failed=1
    else
      echo "Refusing to remove a changed local image tag" >&2; failed=1
    fi
  fi
  if (( builder_created )); then docker buildx rm "$builder" || failed=1; fi
  rm -rf -- "$stage" || failed=1
  if (( status == 0 && failed != 0 )); then status=$failed; fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
docker buildx create --name "$builder" --driver docker-container >/dev/null
builder_created=1
image_owned=1

# The archive is the exact source used for the Docker build; no working-tree
# state, local configuration, database passwords or Git credentials are copied.
source="erpforall-$version-source.tar.gz"
git archive --format=tar --prefix=erpforall/ "$revision" | gzip -1 > "$out/$source"
# Dockerfile paths require an unprefixed build context.
git archive --format=tar "$revision" | docker buildx build --builder "$builder" --load --platform linux/amd64 \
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

# The config digest: `docker image inspect` reports another ID in the containerd image store.
image_id="$(python3 -I scripts/rc-release-gate.py image-id "$out/$bundle.docker.tar.gz")"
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
printf 'Image %s was archived; the temporary local tag/builder are retired on exit.\n' "$image"
