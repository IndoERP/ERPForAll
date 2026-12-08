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

# Each run owns its target and database. Keep dependency downloads in CARGO_HOME;
# do not keep a growing shared test target on the runner.
run="${ERPFORALL_CI_RUN_DIR:?Missing run directory}"
[[ "${CARGO_TARGET_DIR:-}" == "$run/target" && -f "$run/.erpforall-owner" ]] || {
  echo "Missing owned CI target" >&2; exit 2;
}
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
threads="${ERPFORALL_TEST_THREADS:-6}"
[[ "$threads" =~ ^[1-9][0-9]*$ ]] && (( threads <= 12 )) || {
  echo "Set ERPFORALL_TEST_THREADS between 1 and 12" >&2; exit 2;
}
# Normal still covers only the fixed RC packages. Collect all failures in one
# compile/test attempt rather than repeatedly rebuilding for each first failure.
# Keep fail-fast available as an explicit runner-side opt-in.
export ERPFORALL_CI_FAIL_FAST="${ERPFORALL_CI_FAIL_FAST:-0}"
# Optional compiler cache is provisioned by the runner owner, never auto-installed.
if [[ -z "${RUSTC_WRAPPER:-}" ]] && command -v sccache >/dev/null 2>&1; then
  export RUSTC_WRAPPER="$(command -v sccache)"
fi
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

cleanup() {
  local status=$?
  trap - EXIT
  set +e
  bash scripts/ci-run-resources.sh test-cleanup
  local cleaned=$?
  if (( status == 0 && cleaned != 0 )); then status=$cleaned; fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ "$level" != basic ]]; then
  cargo nextest --version
  # System-function ACL fixtures need an administrator INSIDE a private
  # disposable cluster. Do not connect to any existing database service.
  pg_bin="${ERPFORALL_PG_BIN:-/usr/lib/postgresql/18/bin}"
  if [[ ! -x "$pg_bin/initdb" ]]; then
    if command -v initdb >/dev/null; then pg_bin="$(dirname "$(command -v initdb)")"; fi
  fi
  if [[ ! -x "$pg_bin/initdb" || ! -x "$pg_bin/pg_ctl" || ! -x "$pg_bin/createdb" || ! -x "$pg_bin/postgres" ]]; then
    echo "Install PostgreSQL 18 server binaries on the runner (e.g. postgresql-18 from PGDG), or set ERPFORALL_PG_BIN." >&2
    exit 2
  fi
  pg_bin="$(cd "$pg_bin" && pwd -P)"
  if ! "$pg_bin/postgres" --version | grep -Eq '(^|[[:space:]])18([.]|$)'; then
    echo "PostgreSQL server version 18 is required." >&2; exit 2
  fi
  [[ "$(id -u)" != 0 ]] || { echo "Run initdb as the non-root runner user" >&2; exit 2; }
  [[ ! -e "$run/pgdata" && ! -L "$run/pgdata" ]] || { echo "Refusing to adopt a pre-existing cluster" >&2; exit 2; }
  printf '%s\n' "$pg_bin" > "$run/pg-bin"
  # Do not inherit another database, service file, credentials or pg options.
  unset DATABASE_URL ERP_TEST_DATABASE_URLS PGHOST PGHOSTADDR PGPORT PGUSER PGDATABASE PGPASSWORD PGPASSFILE PGSERVICE PGSERVICEFILE PGOPTIONS PGSSLMODE PGSSLROOTCERT
  export PATH="$pg_bin:$PATH" ERP_PG_BIN="$pg_bin"
  export ERP_TESTKIT_RUN_ID="ci-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT"
  password="$(python3 -I -c 'import secrets; print(secrets.token_hex(24))')"
  echo "::add-mask::$password"
  umask 077
  printf '%s\n' "$password" > "$run/pg-password"
  # C order, Unicode character classes: with LC_CTYPE=C too, lower() and ILIKE fold ASCII only,
  # and every test database copies its LC_CTYPE from this cluster's template0.
  "$pg_bin/initdb" -D "$run/pgdata" --username=postgres \
    --auth-local=reject --auth-host=scram-sha-256 --pwfile="$run/pg-password" \
    --encoding=UTF8 --locale=C --lc-ctype=C.UTF-8 --no-sync >/dev/null
  rm -f -- "$run/pg-password"
  port="$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
  [[ "$port" =~ ^[0-9]+$ ]] || exit 2
  cat >> "$run/pgdata/postgresql.conf" <<EOF
# Disposable CI cluster only: never apply these durability settings to production.
listen_addresses = '127.0.0.1'
port = $port
unix_socket_directories = ''
max_connections = 300
max_locks_per_transaction = 256
shared_buffers = '1GB'
fsync = off
synchronous_commit = off
full_page_writes = off
jit = off
checkpoint_timeout = '30min'
max_wal_size = '4GB'
EOF
  "$pg_bin/pg_ctl" -D "$run/pgdata" -l "$run/postgres.log" -w -t 60 start
  PGPASSWORD="$password" "$pg_bin/createdb" --host=127.0.0.1 --port="$port" \
    --username=postgres --no-password erpforall_ci
  export DATABASE_URL="postgres://postgres:$password@127.0.0.1:$port/erpforall_ci"
  export ERP_TEST_DATABASE_URLS="$DATABASE_URL"
  echo "::add-mask::$DATABASE_URL"
  actual="$(PGPASSWORD="$password" "$pg_bin/psql" -X -w -h 127.0.0.1 -p "$port" -U postgres -d erpforall_ci -At -v ON_ERROR_STOP=1 -c "SELECT (current_setting('server_version_num')::int / 10000)::text || '|' || current_setting('data_directory') || '|' || rolsuper::text || '|' || EXISTS(SELECT 1 FROM pg_available_extensions WHERE name='pg_trgm')::text FROM pg_roles WHERE rolname=current_user")"
  [[ "$actual" == "18|$run/pgdata|true|true" ]] || {
    echo "Private PostgreSQL server identity or extension preflight failed." >&2; exit 2;
  }
  unset password
  echo "Private native PostgreSQL 18 ready; all test roles and databases will be retired with this cluster."

  # CLI integration binaries include browser tests, even when the diff is Rust-only.
  # Prepare the pinned toolchain and compiler before Agent Kit captures artifacts.
  if [[ "$level" == advanced || " ${packages[*]} " == *" erp-cli "* || ${#packages[@]} == 0 ]]; then
    scripts/web-toolchain.sh install
    eval "$(scripts/web-toolchain.sh env)"
    pnpm --dir web install --frozen-lockfile
    cargo build --locked -p erp-ui-compiler-cli --bin erp-ui-compile
    if [[ -z "${CHROME_BIN:-}" ]]; then
      for candidate in google-chrome chromium chromium-browser; do
        if command -v "$candidate" >/dev/null; then CHROME_BIN="$(command -v "$candidate")"; break; fi
      done
    fi
    if [[ -z "${CHROME_BIN:-}" ]]; then
      pnpm --dir web exec playwright install chromium
      CHROME_BIN="$(cd web && node -e 'console.log(require("playwright").chromium.executablePath())')"
    fi
    export CHROME_BIN
    [[ -x "$CHROME_BIN" ]] || { echo "Browser binary not executable: $CHROME_BIN" >&2; exit 2; }
    (cd web && node --input-type=module -e 'import {chromium} from "playwright"; const browser=await chromium.launch({executablePath:process.env.CHROME_BIN,headless:true}); await browser.close();')
  fi
else
  unset DATABASE_URL ERP_TEST_DATABASE_URLS
fi

python3 -I "$kit/tools/test-levels.py" "$level" --no-deploy --base origin/main \
  --out "$receipts" --min-free-gib "$floor" --threads "$threads" "${args[@]}"
python3 -I "$kit/tools/test-levels.py" status --out "$receipts" --require "$level"
