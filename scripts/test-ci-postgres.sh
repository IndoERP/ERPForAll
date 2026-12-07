#!/usr/bin/env bash
# Mock psql: check connection restrictions and exact-run cleanup without a database.
# SPDX-License-Identifier: MIT OR Apache-2.0
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/home" PATH="$tmp/bin:$PATH" MOCK_SQL="$tmp/sql"
mkdir -p "$HOME/.config/erpforall" "$tmp/bin"
cat > "$tmp/bin/psql" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ "$PGHOST" == 127.0.0.1 && "$PGUSER" == erpforall && "$PGDATABASE" == postgres ]]
[[ "$PGPORT" == "${MOCK_PORT:-5436}" && "$PGPASSWORD" == mock-test-only ]]
if [[ "$*" == *server_version_num* ]]; then
  printf '%s\n' "${MOCK_INFO:-18|t|f|t|f|f|t}"
elif [[ "$*" == *"current_setting('createrole_self_grant')"* ]]; then
  printf '%s\n' "${MOCK_SELF_GRANT:-t}"
elif [[ "$*" == *'CREATE ROLE ci_probe_ci_123_2 NOLOGIN; SET LOCAL ROLE ci_probe_ci_123_2; RESET ROLE; ROLLBACK;'* ]]; then
  [[ "${MOCK_ROLE_PROBE_FAIL:-0}" != 1 ]]
elif [[ "$*" == *max_connections* ]]; then
  echo 'max_connections=100, max_locks_per_transaction=64'
else
  [[ "$*" == *'ci_run=ci-123-2'* ]]
  cat > "$MOCK_SQL"
fi
MOCK
chmod +x "$tmp/bin/psql"
export GITHUB_RUN_ID=123 GITHUB_RUN_ATTEMPT=2
unset ERPFORALL_CI_PG_PASSWORD ERPFORALL_CI_PG_PORT
source scripts/ci-postgres.sh
if ci_pg_connect >/dev/null 2>&1; then echo "Accepted missing password" >&2; exit 1; fi
printf 'mock-test-only\n' > "$HOME/.config/erpforall/ci-pg-password"
chmod 644 "$HOME/.config/erpforall/ci-pg-password"
if ci_pg_connect >/dev/null 2>&1; then echo "Accepted exposed password file" >&2; exit 1; fi
chmod 600 "$HOME/.config/erpforall/ci-pg-password"
: > "$HOME/.config/erpforall/ci-pg-password"
if ci_pg_connect >/dev/null 2>&1; then echo "Accepted empty password file" >&2; exit 1; fi
printf 'mock-test-only\n' > "$HOME/.config/erpforall/ci-pg-password"
ci_pg_connect >/dev/null
ci_pg_preflight
export ERPFORALL_CI_PG_PORT=5432 MOCK_PORT=5432
ci_pg_connect >/dev/null
ci_pg_preflight
unset ERPFORALL_CI_PG_PORT MOCK_PORT
ci_pg_connect >/dev/null
export MOCK_INFO='17|t|f|f|f|f|t'
if ci_pg_preflight 2>/dev/null; then echo "Accepted wrong server version" >&2; exit 1; fi
export MOCK_INFO='18|t|t|t|f|f|t'
if ci_pg_preflight 2>/dev/null; then echo "Accepted superuser" >&2; exit 1; fi
export MOCK_INFO='18|t|f|f|f|f|t'
if ci_pg_preflight 2>/dev/null; then echo "Accepted missing CREATEROLE" >&2; exit 1; fi
unset MOCK_INFO
export MOCK_SELF_GRANT=f
if ci_pg_preflight 2>/dev/null; then echo "Accepted missing role membership defaults" >&2; exit 1; fi
unset MOCK_SELF_GRANT
export MOCK_ROLE_PROBE_FAIL=1
if ci_pg_preflight 2>/dev/null; then echo "Accepted failing role probe" >&2; exit 1; fi
unset MOCK_ROLE_PROBE_FAIL
ci_pg_cleanup
grep -Fq 'd.datdba = (SELECT oid FROM pg_roles WHERE rolname=current_user)' "$MOCK_SQL"
grep -Fq "run_id=' || :'ci_run' || '$'" "$MOCK_SQL"
grep -Fq "run_id=' || :'ci_run' || ' created=" "$MOCK_SQL"
grep -Fq 'NOT d.datistemplate' "$MOCK_SQL"
grep -Fq '\gexec' "$MOCK_SQL"
echo "Native PostgreSQL configuration/cleanup regression passed"
