#!/usr/bin/env bash
# Run on a fresh GitHub-hosted publisher only. No build or execution of candidate code.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[[ "${GITHUB_ACTIONS:-}" == true && "${GITHUB_REPOSITORY:-}" == IndoERP/ERPForAll \
   && "${GITHUB_REF:-}" == refs/heads/release/v1.0-rc \
   && ( "${GITHUB_EVENT_NAME:-}" == push || "${GITHUB_EVENT_NAME:-}" == workflow_dispatch ) ]] || {
  echo "RC publication is restricted to the trusted release branch workflow" >&2; exit 2;
}
[[ "${GH_TOKEN:-}" ]] || { echo "Missing publisher token" >&2; exit 2; }
[[ "$(git rev-parse HEAD)" == "$GITHUB_SHA" ]] || { echo "Publisher revision mismatch" >&2; exit 2; }
export GH_REPO="$GITHUB_REPOSITORY"
remote="https://github.com/$GITHUB_REPOSITORY.git"
registry="ghcr.io/indoerp/erpforall"
candidate="1.0.0-rc.g${GITHUB_SHA:0:12}"
local_image="$registry:$candidate"
dir="$(cd "${1:?Candidate artifact directory required}" && pwd -P)"
base="erpforall-$candidate"
image_archive="$base-linux-amd64.docker.tar.gz"
native="$base-linux-amd64.tar.gz"
source="$base-source.tar.gz"
expected_id="$(python3 -I scripts/rc-release-gate.py verify "$dir" "$GITHUB_SHA")"

# This runner loads an image, not a workspace build. Release assets have a 2 GiB
# per-file limit; the offline image archive stays in Actions, GHCR serves images.
for f in "$native" "$source"; do
  (( $(stat -c %s "$dir/$f") < 2147483648 )) || { echo "Release asset exceeds GitHub limit: $f" >&2; exit 1; }
done
check_head() {
  local head
  head="$(git ls-remote --exit-code "$remote" "$GITHUB_REF" | cut -f1)"
  [[ "$head" == "$GITHUB_SHA" ]] || { echo "Release branch advanced; refusing stale RC publication" >&2; exit 1; }
}
check_head
tmp="$(mktemp -d)"
export DOCKER_CONFIG="$tmp/docker-config"
mkdir -p "$DOCKER_CONFIG" "$tmp/public"
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

docker load --input "$dir/$image_archive"
# Compared by config digest, read back from this daemon: its image store, and so the image ID it
# reports, need not be the builder's.
loaded_id="$(docker image save "$local_image" | python3 -I scripts/rc-release-gate.py image-id -)"
actual="$loaded_id $(docker image inspect "$local_image" --format '{{.Os}} {{.Architecture}} {{index .Config.Labels "org.opencontainers.image.revision"}}')"
expected="$expected_id linux amd64 $GITHUB_SHA"
[[ "$actual" == "$expected" ]] || { echo "Loaded image mismatch: got '$actual', expected '$expected'" >&2; exit 1; }

# Publisher jobs serialize globally. Reserve a never-used numeric RC tag only
# after verification, and never overwrite one on a retry or subsequent build.
check_head
git ls-remote --refs --tags "$remote" 'refs/tags/v1.0.0' 'refs/tags/v1.0.0-rc.*' > "$tmp/refs"
tag="$(python3 -I scripts/rc-release-gate.py next-tag "$tmp/refs" "$GITHUB_SHA")"
version="${tag#v}"
image="$registry:$version"

# Authenticate only in this isolated hosted job; no publication credentials
# reach the self-hosted runner, build, test database or Dockerfile.
printf '%s' "$GH_TOKEN" | docker login ghcr.io -u "$GITHUB_ACTOR" --password-stdin
gh api --method POST "repos/$GITHUB_REPOSITORY/git/refs" \
  -f "ref=refs/tags/$tag" -f "sha=$GITHUB_SHA" >/dev/null
cat > "$tmp/notes.md" <<EOF
ERPForAll $version — release candidate, **not production-ready**.

- Source commit: \`$GITHUB_SHA\`
- Validation: Agent Kit normal, explicit RC package scope, PostgreSQL 18 tests.
- Linux amd64 optimized build; startup smoke without a database.
- Docker: \`docker pull $image\`
- Full workspace validation, valuation backfill, accounting reconciliation,
  database readiness and stable-release approval remain separate requirements.
- Build artifacts retain their source-SHA names; RELEASE.json records the public
  version and image digest. Offline Docker archive is in the Actions artifact.

Workflow: https://github.com/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID
EOF
gh release create "$tag" --verify-tag --draft --prerelease --latest=false \
  --title "ERPForAll $version" --notes-file "$tmp/notes.md"
for f in "$native" "$source" BUILD.json validation-receipt.json; do
  ln "$dir/$f" "$tmp/public/$f" || cp "$dir/$f" "$tmp/public/$f"
done
gh release upload "$tag" "$tmp/public/$native" "$tmp/public/$source" \
  "$tmp/public/BUILD.json" "$tmp/public/validation-receipt.json"

docker tag "$local_image" "$image"
docker push "$image" | tee "$tmp/push.log"
digest="$(sed -nE 's/.*digest: (sha256:[0-9a-f]{64}).*/\1/p' "$tmp/push.log" | tail -n1)"
[[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || { echo "Registry did not return an image digest" >&2; exit 1; }
python3 -I - "$tmp/public/RELEASE.json" "$GITHUB_SHA" "$version" "$image" "$digest" "$expected_id" <<'PY'
import json, pathlib, sys
out, revision, version, image, digest, image_id = sys.argv[1:]
pathlib.Path(out).write_text(json.dumps({
    "source_revision": revision, "release_version": version,
    "status": "release-candidate-not-stable", "validation": "normal",
    "platform": "linux/amd64", "image": image, "image_digest": digest,
    "image_id": image_id, "database_readiness": "not-verified-by-image-smoke",
}, indent=2) + "\n")
PY
(
  cd "$tmp/public"
  sha256sum "$native" "$source" BUILD.json validation-receipt.json RELEASE.json > SHA256SUMS
  sha256sum -c SHA256SUMS
)
gh release upload "$tag" "$tmp/public/RELEASE.json" "$tmp/public/SHA256SUMS"
check_head
gh release edit "$tag" --draft=false --prerelease --latest=false
# Publish the rolling alias last, only if the release branch still names this SHA.
check_head
docker tag "$image" "$registry:rc"
docker push "$registry:rc"
printf 'Published %s and %s (%s)\n' "$tag" "$image" "$digest"
printf 'Release: https://github.com/%s/releases/tag/%s\n' "$GITHUB_REPOSITORY" "$tag"
