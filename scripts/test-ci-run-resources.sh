#!/usr/bin/env bash
# Regression: only owned run resources are removed, including failure cleanup.
# SPDX-License-Identifier: MIT OR Apache-2.0
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
export GITHUB_ACTIONS=true GITHUB_RUN_ID=123456 GITHUB_RUN_ATTEMPT=2
export RUNNER_TEMP="$tmp" GITHUB_ENV="$tmp/env"
unset GITHUB_WORKSPACE
mkdir "$tmp/other-service"
touch "$tmp/other-service/keep"
bash scripts/ci-run-resources.sh init
run="$tmp/erpforall-ci-123456-2"
mkdir -p "$run/target" "$run/pgdata" "$run/receipts" "$run/release"
touch "$run/target/build" "$run/pgdata/test-data" "$run/receipts/receipt.json"
if bash scripts/ci-run-resources.sh init 2>/dev/null; then
  echo "Existing directory was adopted" >&2; exit 1
fi
bash scripts/ci-run-resources.sh test-cleanup
[[ ! -e "$run/target" && ! -e "$run/pgdata" && -f "$run/receipts/receipt.json" ]]
[[ -f "$tmp/other-service/keep" ]]
printf 'wrong-owner\n' > "$run/.erpforall-owner"
if bash scripts/ci-run-resources.sh cleanup 2>/dev/null; then
  echo "Unowned directory was removed" >&2; exit 1
fi
[[ -f "$run/receipts/receipt.json" ]]
printf '123456:2\n' > "$run/.erpforall-owner"
bash scripts/ci-run-resources.sh cleanup
bash scripts/ci-run-resources.sh cleanup
[[ ! -e "$run" && -f "$tmp/other-service/keep" ]]
echo "CI resource cleanup regressions passed"
