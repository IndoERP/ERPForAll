#!/usr/bin/env bash
# Connect only to the runner's dedicated native CI PostgreSQL service.
# SPDX-License-Identifier: MIT OR Apache-2.0
# Sourced by ci-self-hosted.sh and ci-run-resources.sh.
ci_pg_connect() {
  local port password password_file
  port="${ERPFORALL_CI_PG_PORT:-5435}"
  [[ "$port" =~ ^[1-9][0-9]{0,4}$ ]] && (( port <= 65535 )) || {
    echo "Invalid ERPFORALL_CI_PG_PORT" >&2; return 2;
  }
  password="${ERPFORALL_CI_PG_PASSWORD:-}"
  if [[ -z "$password" ]]; then
    password_file="$HOME/.config/erpforall/ci-pg-password"
    if [[ ! -f "$password_file" || -L "$password_file" || ! -O "$password_file" ]]; then
      echo "Set ERPFORALL_CI_PG_PASSWORD environment secret or create $password_file (mode 0600)." >&2
      return 2
    fi
    case "$(stat -c '%a' "$password_file")" in
      400|600) ;;
      *) echo "CI PostgreSQL password file must have mode 0400 or 0600." >&2; return 2 ;;
    esac
    if ! IFS= read -r password < "$password_file" && [[ -z "$password" ]]; then
      echo "CI PostgreSQL password file is empty: $password_file" >&2; return 2
    fi
    [[ -n "$password" ]] || { echo "CI PostgreSQL password file is empty: $password_file" >&2; return 2; }
  fi
  [[ -n "$password" && "$password" != *$'\n'* && "$password" != *$'\r'* ]] || {
    echo "Invalid CI PostgreSQL password" >&2; return 2;
  }
  command -v psql >/dev/null || { echo "Install the PostgreSQL client (psql)." >&2; return 2; }
  unset DATABASE_URL ERP_TEST_DATABASE_URLS PGHOST PGHOSTADDR PGPORT PGUSER PGDATABASE PGPASSWORD PGPASSFILE PGSERVICE PGSERVICEFILE PGOPTIONS PGSSLMODE PGSSLROOTCERT
  export PGHOST=127.0.0.1 PGPORT="$port" PGUSER=erpforall PGDATABASE=postgres
  export PGPASSWORD="$password" PGCONNECT_TIMEOUT=5 PGSSLMODE=disable
  echo "::add-mask::$password"
}

ci_pg_psql() {
  psql -X -w -v ON_ERROR_STOP=1 "$@"
}

ci_pg_preflight() {
  local info major
  info="$(ci_pg_psql -At -F '|' -c "SELECT current_setting('server_version_num')::int / 10000, rolcreatedb, rolsuper, rolcreaterole, rolreplication, rolbypassrls, EXISTS(SELECT 1 FROM pg_available_extensions WHERE name='pg_trgm') FROM pg_roles WHERE rolname=current_user")" || {
    echo "Cannot connect to native PostgreSQL as erpforall on loopback:$PGPORT." >&2; return 1;
  }
  major="${info%%|*}"
  [[ "$major" == 18 ]] || {
    echo "PostgreSQL server major version 18 is required; detected $major. Set the port to the PG18 cluster." >&2; return 1;
  }
  [[ "$info" == '18|t|f|f|f|f|t' ]] || {
    echo "Use a dedicated non-superuser erpforall role with CREATEDB, without CREATEROLE/REPLICATION/BYPASSRLS, and install pg_trgm." >&2
    return 1
  }
  echo "Native PostgreSQL 18 connected as erpforall (CREATEDB, non-superuser)."
  ci_pg_psql -At -c "SELECT 'max_connections=' || current_setting('max_connections') || ', max_locks_per_transaction=' || current_setting('max_locks_per_transaction')"
}

ci_pg_run_id() {
  [[ "${GITHUB_RUN_ID:-}" =~ ^[0-9]+$ && "${GITHUB_RUN_ATTEMPT:-}" =~ ^[0-9]+$ ]] || return 2
  printf 'ci-%s-%s\n' "$GITHUB_RUN_ID" "$GITHUB_RUN_ATTEMPT"
}

ci_pg_cleanup() {
  local id
  id="$(ci_pg_run_id)" || return 2
  # Do not run a broad age-based sweep on a shared cluster. Only databases with
  # the testkit's exact name shape, exact run tag and our role's ownership qualify.
  # Other users, other runs, untagged databases, and postgres/template databases
  # are deliberately left alone. Test processes must have exited first.
  ci_pg_psql -v "ci_run=$id" <<'SQL'
SELECT format('DROP DATABASE IF EXISTS %I WITH (FORCE)', d.datname)
FROM pg_database d
WHERE NOT d.datistemplate
  AND d.datname <> current_database()
  AND d.datdba = (SELECT oid FROM pg_roles WHERE rolname=current_user)
  AND (
    (d.datname ~ '^erpforall_test_[0-9]+_[0-9]+_[0-9]+$'
      AND shobj_description(d.oid, 'pg_database') ~
          ('^erpforall-testkit v1 pid=[0-9]+ run_id=' || :'ci_run' || '$'))
    OR
    (d.datname ~ '^erpforall_tpl_[0-9a-f]{32}$'
      AND shobj_description(d.oid, 'pg_database') ~
          ('^erpforall-testkit-tpl v1 pid=[0-9]+ run_id=' || :'ci_run' || ' created=[0-9]+ ready=[01]$'))
  )
ORDER BY d.datname
\gexec
SQL
}
