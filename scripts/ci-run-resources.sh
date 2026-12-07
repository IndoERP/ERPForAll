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

cleanup_database() {
  [[ -e "$run/pg-ready" ]] || return 0
  source "$(dirname "${BASH_SOURCE[0]}")/ci-postgres.sh"
  [[ -f "$run/pg-ready" && ! -L "$run/pg-ready" && "$(cat "$run/pg-ready")" == "$(ci_pg_run_id)" ]] || {
    echo "Refusing cleanup without the exact run marker" >&2; return 1;
  }
  ci_pg_connect
  ci_pg_preflight
  ci_pg_cleanup
  rm -f -- "$run/pg-ready"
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
    cleanup_database
    rm -rf -- "$run/target"
    # Only ignored output in the Actions checkout, not tracked source or host caches.
    if [[ "${GITHUB_WORKSPACE:-}" != "" && "$(pwd -P)" == "$(cd "$GITHUB_WORKSPACE" && pwd -P)" ]]; then
      git clean -qdX -f -- web addons logs
    fi
    echo "Retired this run's tagged PostgreSQL databases and test build output; receipts retained for upload."
    ;;
  cleanup)
    if [[ ! -e "$run" && ! -L "$run" ]]; then exit 0; fi
    owned || { echo "Refusing cleanup of an unowned run directory" >&2; exit 1; }
    cleanup_database
    rm -rf -- "$run"
    echo "Retired remaining resources of this Actions attempt."
    ;;
  *) echo "Usage: $0 init|test-cleanup|cleanup" >&2; exit 2;;
esac
