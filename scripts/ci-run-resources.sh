#!/usr/bin/env bash
# Own and retire only the resources allocated by this Actions attempt.
# SPDX-License-Identifier: MIT OR Apache-2.0
set -euo pipefail

[[ "${GITHUB_ACTIONS:-}" == true ]] || { echo "Actions-only cleanup helper" >&2; exit 2; }
[[ "${GITHUB_RUN_ID:-}" =~ ^[0-9]+$ && "${GITHUB_RUN_ATTEMPT:-}" =~ ^[0-9]+$ ]] || {
  echo "Invalid Actions run identity" >&2; exit 2;
}
temp="$(cd "${RUNNER_TEMP:?Missing RUNNER_TEMP}" && pwd -P)"
[[ "$temp" != / ]] || { echo "Invalid runner temp directory" >&2; exit 2; }
owner="$GITHUB_RUN_ID:$GITHUB_RUN_ATTEMPT"
run="$temp/erpforall-ci-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT"

owned() {
  [[ -d "$run" && ! -L "$run" && -f "$run/.erpforall-owner" && ! -L "$run/.erpforall-owner" ]] \
    && [[ "$(cat "$run/.erpforall-owner")" == "$owner" ]]
}

stop_database() {
  # Never connect to or stop the machine's existing PostgreSQL service.
  if [[ -f "$run/pgdata/postmaster.pid" ]]; then
    local pg_bin
    pg_bin="$(cat "$run/pg-bin")"
    [[ -x "$pg_bin/pg_ctl" && ! -L "$run/pgdata" ]] || {
      echo "Cannot verify the private PostgreSQL cluster for cleanup" >&2; return 1;
    }
    # Never signal a recycled PID belonging to a different host service.
    local pid
    IFS= read -r pid < "$run/pgdata/postmaster.pid"
    [[ "$pid" =~ ^[1-9][0-9]*$ ]] || return 1
    if [[ -d "/proc/$pid" ]]; then
      local -a argv
      mapfile -d '' -t argv < "/proc/$pid/cmdline"
      [[ "$(readlink -f "/proc/$pid/exe")" == "$(readlink -f "$pg_bin/postgres")" && "${argv[1]:-}" == "-D" && "${argv[2]:-}" == "$run/pgdata" ]] || {
        echo "Refusing to stop a process not identified as this private cluster" >&2; return 1;
      }
    else
      rm -f -- "$run/pgdata/postmaster.pid"
      return 0
    fi
    if ! "$pg_bin/pg_ctl" -D "$run/pgdata" -m fast -w -t 45 stop; then
      # Only this run's disposable data directory may use immediate shutdown.
      "$pg_bin/pg_ctl" -D "$run/pgdata" -m immediate -w -t 30 stop || return 1
    fi
  fi
  if [[ -e "$run/pgdata/postmaster.pid" ]]; then
    echo "Refusing to delete a PostgreSQL directory with a live/stale pid file; inspect manually" >&2
    return 1
  fi
}

case "${1:-}" in
  init)
    umask 077
    mkdir "$run" # refuse an existing path instead of adopting it
    printf '%s\n' "$owner" > "$run/.erpforall-owner"
    {
      printf 'ERPFORALL_CI_RUN_DIR=%s\n' "$run"
      printf 'ERPFORALL_AGENT_KIT_DIR=%s/agent-kit\n' "$run"
      printf 'ERPFORALL_CI_RECEIPTS=%s/receipts\n' "$run"
      printf 'ERPFORALL_RELEASE_OUT=%s/release\n' "$run"
      printf 'CARGO_TARGET_DIR=%s/target\n' "$run"
    } >> "${GITHUB_ENV:?Missing GITHUB_ENV}"
    ;;
  test-cleanup)
    owned || { echo "Refusing cleanup of an unowned run directory" >&2; exit 1; }
    stop_database
    rm -rf -- "$run/pgdata" "$run/pg-password" "$run/pg-bin" "$run/postgres.log" "$run/target"
    # Only ignored output in the Actions checkout, not tracked source or host caches.
    if [[ "${GITHUB_WORKSPACE:-}" != "" && "$(pwd -P)" == "$(cd "$GITHUB_WORKSPACE" && pwd -P)" ]]; then
      git clean -qdX -f -- web addons logs
    fi
    echo "Retired this run's PostgreSQL cluster and test build output; receipts retained for upload."
    ;;
  cleanup)
    if [[ ! -e "$run" && ! -L "$run" ]]; then exit 0; fi
    owned || { echo "Refusing cleanup of an unowned run directory" >&2; exit 1; }
    stop_database
    rm -rf -- "$run"
    echo "Retired remaining resources of this Actions attempt."
    ;;
  *) echo "Usage: $0 init|test-cleanup|cleanup" >&2; exit 2;;
esac
