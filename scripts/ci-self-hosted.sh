#!/usr/bin/env bash
# Run only on an isolated runner, after a maintainer has reviewed the exact revision.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

level="${ERPFORALL_CI_LEVEL:?Set basic, normal or advanced}"
requested="${ERPFORALL_CI_PACKAGES:-}"
if [[ "${ERPFORALL_RC:-false}" == true ]]; then
  [[ "$level" == normal ]] || { echo "RC requires normal tests, not basic or advanced" >&2; exit 2; }
  requested="$(paste -sd ' ' scripts/rc-packages.txt)"
fi
kit="${ERPFORALL_AGENT_KIT_DIR:?Missing Agent Kit checkout}"
receipts="${ERPFORALL_CI_RECEIPTS:?Missing test receipt directory}"
[[ -f "$kit/tools/test-levels.py" ]] || { echo "Agent Kit not found" >&2; exit 2; }
case "$level" in
  basic) floor=30 ;;
  normal) floor=50 ;;
  advanced) floor=100 ;;
  *) echo "Invalid validation level" >&2; exit 2 ;;
esac

packages=()
if [[ -n "$requested" ]]; then
  [[ "$requested" != *$'\n'* && "$requested" != *$'\r'* ]] || { echo "Use one space-separated package list" >&2; exit 2; }
  read -r -a packages <<< "$requested"
fi
args=()
for p in "${packages[@]}"; do
  [[ "$p" =~ ^[A-Za-z0-9_][A-Za-z0-9_-]*$ ]] || { echo "Invalid Cargo package name" >&2; exit 2; }
  args+=(--package "$p")
done
if [[ "$level" == advanced && ${#args[@]} -ne 0 ]]; then
  echo "advanced always checks the full workspace; leave packages empty" >&2
  exit 2
fi
if [[ "$level" != advanced && ${#args[@]} -eq 0 ]]; then
  mode="$(python3 -I scripts/affected-packages.py --base origin/main --committed-only --format json | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["mode"])')"
  if [[ "$mode" != affected ]]; then
    echo "Plan is $mode. Supply explicit packages for a bounded build, or choose advanced." >&2
    exit 2
  fi
fi

# Keep the target outside the checkout. A dedicated runner can reuse the cache.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(dirname "$(pwd)")/erpforall-ci-target}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
mkdir -p "$CARGO_TARGET_DIR" "$receipts"
df -h "$CARGO_TARGET_DIR"
free_kib="$(df -Pk "$CARGO_TARGET_DIR" | awk 'END { print $4 }')"
if (( free_kib < floor * 1024 * 1024 )); then
  echo "Refusing Rust build: need at least $floor GiB free on target volume." >&2
  exit 1
fi
rustup show
cargo --version
cargo clippy --version
git rev-parse HEAD

db=""
cleanup() {
  if [[ -n "$db" ]]; then docker rm -f "$db" >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ "$level" != basic ]]; then
  cargo nextest --version
  command -v docker >/dev/null
  db="erpforall-ci-${GITHUB_RUN_ID:?Missing run ID}-${GITHUB_RUN_ATTEMPT:?Missing attempt}"
  POSTGRES_PASSWORD="$(python3 -I -c 'import secrets; print(secrets.token_hex(24))')"
  export POSTGRES_PASSWORD
  echo "::add-mask::$POSTGRES_PASSWORD"
  docker run -d --rm --name "$db" --publish 127.0.0.1::5432 \
    -e POSTGRES_PASSWORD -e POSTGRES_DB=erpforall_ci \
    postgres:18 -c max_connections=200 -c max_locks_per_transaction=256 >/dev/null
  port="$(docker port "$db" 5432/tcp | sed -n 's/^127[.]0[.]0[.]1://p' | head -n1)"
  [[ "$port" =~ ^[0-9]+$ ]] || { echo "Cannot resolve test database port" >&2; exit 1; }
  ready=0
  for ((i=0;i<60;i++)); do
    if docker exec "$db" pg_isready -h 127.0.0.1 -U postgres -d erpforall_ci >/dev/null; then
      ready=1
      break
    fi
    sleep 2
  done
  [[ "$ready" == 1 ]] || { echo "PostgreSQL test database did not become ready" >&2; exit 1; }
  export DATABASE_URL="postgres://postgres:$POSTGRES_PASSWORD@127.0.0.1:$port/erpforall_ci"
  export ERP_TEST_DATABASE_URLS="$DATABASE_URL"
  echo "::add-mask::$DATABASE_URL"
else
  # Do not let an inherited production DB configuration reach this job.
  unset DATABASE_URL ERP_TEST_DATABASE_URLS
fi

python3 -I "$kit/tools/test-levels.py" "$level" --no-deploy --base origin/main \
  --out "$receipts" --min-free-gib "$floor" "${args[@]}"
python3 -I "$kit/tools/test-levels.py" status --out "$receipts" --require "$level"
