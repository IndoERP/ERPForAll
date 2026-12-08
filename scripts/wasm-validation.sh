#!/usr/bin/env bash
# Focused WASM validation. No Docker, existing database, or shared build target.
# Only execute reviewed revisions on a persistent runner.
set -euo pipefail
umask 077
cd "$(dirname "${BASH_SOURCE[0]}")/.."
case "${1:---integration}" in
    --unit|--integration) mode="${1:---integration}" ;;
    *) echo "Usage: scripts/wasm-validation.sh [--unit|--integration]" >&2; exit 64 ;;
esac
[[ "$#" -le 1 ]] || exit 64
run="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/erpforall-wasm.XXXXXXXX")"
run="$(cd "$run" && pwd -P)"
pg_bin=""
cleanup() {
    local status=$?
    trap - EXIT
    set +e
    if [[ -f "$run/pgdata/postmaster.pid" ]]; then
        if [[ -z "$pg_bin" ]] || ! "$pg_bin/pg_ctl" -D "$run/pgdata" -m immediate -w -t 30 stop; then
            echo "Private database stop failed; retaining only $run for owner inspection." >&2
            exit 1
        fi
    fi
    rm -rf -- "$run" || status=1
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
unset DATABASE_URL ERP_TEST_DATABASE_URLS PGHOST PGHOSTADDR PGPORT PGUSER PGDATABASE PGPASSWORD PGPASSFILE PGSERVICE PGSERVICEFILE PGOPTIONS PGSSLMODE PGSSLROOTCERT
export CARGO_TARGET_DIR="$run/target"
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
export ERP_TESTKIT_RUN_ID="wasm-$(basename "$run")"
mkdir -p "$CARGO_TARGET_DIR"
git rev-parse HEAD
cargo fmt --all --check
# Existing contract goldens and all host unit tests, not just the new happy path.
cargo test --locked -p erp-wasm-host --lib
cargo test --locked -p erp-modules --lib wasm_lifecycle
# Compile the actual unlinked guest. Read Cargo's artifact message rather than
# reusing a previous .wasm or relying on a guessed file name.
CARGO_PROFILE_RELEASE_LTO=fat cargo rustc --locked --release \
    -p erp-addon-test_wasm_life --lib --crate-type cdylib \
    --target wasm32-wasip2 --message-format=json-render-diagnostics \
    > "$run/guest-build.jsonl"
ERP_WASM_LIFE_COMPONENT="$(python3 -I - "$run/guest-build.jsonl" <<'PY'
import json, pathlib, sys
artifacts = set()
for line in pathlib.Path(sys.argv[1]).read_text().splitlines():
    msg = json.loads(line)
    if msg.get("reason") == "compiler-artifact" and msg.get("target", {}).get("name") == "erp_addon_test_wasm_life":
        artifacts.update(p for p in msg.get("filenames", []) if p.endswith(".wasm"))
if len(artifacts) != 1:
    raise SystemExit("Expected exactly one new test_wasm_life component")
print(pathlib.Path(artifacts.pop()).resolve(strict=True))
PY
)"
[[ -f "$ERP_WASM_LIFE_COMPONENT" && "$ERP_WASM_LIFE_COMPONENT" == "$run/target/"* ]]
export ERP_WASM_LIFE_COMPONENT
if [[ "$mode" == --unit ]]; then
    echo "WASM unit and guest compilation gate passed; database integration NOT run."
    exit 0
fi
[[ "$(id -u)" != 0 ]] || { echo "Run as the non-root CI user." >&2; exit 2; }
pg_bin="${ERPFORALL_PG_BIN:-/usr/lib/postgresql/18/bin}"
for bin in initdb postgres pg_ctl createdb psql; do
    [[ -x "$pg_bin/$bin" ]] || { echo "Missing PostgreSQL 18 binary: $pg_bin/$bin" >&2; exit 2; }
done
pg_bin="$(cd "$pg_bin" && pwd -P)"
"$pg_bin/postgres" --version | grep -Eq '(^|[[:space:]])18([.]|$)' || { echo "PostgreSQL 18 required." >&2; exit 2; }
export PATH="$pg_bin:$PATH" ERP_PG_BIN="$pg_bin"
password="$(python3 -I -c 'import secrets; print(secrets.token_hex(24))')"
if [[ "${GITHUB_ACTIONS:-false}" == true ]]; then
    echo "::add-mask::$password"
fi
printf '%s\n' "$password" > "$run/pg-password"
"$pg_bin/initdb" -D "$run/pgdata" --username=postgres --auth-local=reject \
    --auth-host=scram-sha-256 --pwfile="$run/pg-password" --encoding=UTF8 --locale=C --lc-ctype=C.UTF-8 --no-sync >/dev/null
rm -- "$run/pg-password"
port="$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
[[ "$port" =~ ^[0-9]+$ ]]
cat >> "$run/pgdata/postgresql.conf" <<EOF
listen_addresses = '127.0.0.1'
port = $port
unix_socket_directories = ''
max_connections = 120
max_locks_per_transaction = 256
fsync = off
synchronous_commit = off
full_page_writes = off
jit = off
EOF
"$pg_bin/pg_ctl" -D "$run/pgdata" -l "$run/postgres.log" -w -t 60 start
# Check the identity before any operation that changes a database.
actual="$(PGPASSWORD="$password" "$pg_bin/psql" -X -w -h 127.0.0.1 -p "$port" -U postgres -d postgres -At -v ON_ERROR_STOP=1 -c "SELECT current_setting('data_directory')")"
[[ "$actual" == "$run/pgdata" ]] || { echo "Unexpected database identity." >&2; exit 2; }
PGPASSWORD="$password" "$pg_bin/createdb" -h 127.0.0.1 -p "$port" -U postgres -w erpforall_wasm_ci
export DATABASE_URL="postgres://postgres:$password@127.0.0.1:$port/erpforall_wasm_ci"
export ERP_TEST_DATABASE_URLS="$DATABASE_URL"
if [[ "${GITHUB_ACTIONS:-false}" == true ]]; then
    echo "::add-mask::$DATABASE_URL"
fi
unset password
# Explicitly include component-dependent tests that the normal test suite ignores.
cargo test --locked -p erp-modules --test wasm_lifecycle -- --test-threads=1
cargo test --locked -p erp-test-models --test wasm_lifecycle_component \
    --test wasm_native_compute_component -- --ignored --test-threads=1
echo "Focused WASM unit, lifecycle and actual component tests passed."
