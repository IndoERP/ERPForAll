#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Opt-in integration smoke with a real release image, PostgreSQL and browser login.
set -euo pipefail
installer="$(cd "$(dirname "$0")/.." && pwd)/install-docker.sh"
root=$(mktemp -d)
state=$root/instance
port=${ERP_DOCKER_TEST_PORT:-39869}
clean() {
  if [[ -f $state/compose.yaml && -f $state/.env ]]; then
    (cd "$state" && docker compose down --volumes --remove-orphans)
  fi
  rm -rf "$root"
}
trap clean EXIT
"$installer" --help | grep -q -- '--image'
if "$installer" --port 0 >/dev/null 2>&1; then exit 1; fi
if [[ -n ${ERP_DOCKER_TEST_IMAGE:-} ]]; then
  select_image=(--image "$ERP_DOCKER_TEST_IMAGE")
else
  select_image=(--tag "${ERP_DOCKER_TEST_TAG:-1.0.0-rc.1}")
fi
"$installer" --state-dir "$state" --port "$port" "${select_image[@]}"
cd "$state"
[[ -e login-verified && -s image && -s private/admin-password ]]
[[ $(docker compose exec -T app id -u < /dev/null) != 0 ]]
[[ $(docker compose port app 8080) == "127.0.0.1:$port" ]]
db=$(docker compose ps -q db)
[[ $(docker inspect -f '{{len .HostConfig.PortBindings}}' "$db") == 0 ]]
sql() { docker compose exec -T db psql -XqAt -U postgres -d erpforall -v ON_ERROR_STOP=1 -c "$1" < /dev/null; }
[[ $(sql 'SHOW server_version_num') == 18* ]]
[[ $(sql "SELECT count(*) FROM pg_roles WHERE rolname IN ('erp_owner','erp_request','erp_node','erp_maint') AND NOT rolsuper") == 4 ]]
[[ $(sql "SELECT count(*) FROM ir_module_module WHERE name IN ('web','contacts') AND state='installed'") == 2 ]]
sql 'CREATE SCHEMA installer_test; CREATE TABLE installer_test.marker (n integer); INSERT INTO installer_test.marker VALUES (1);'
before=$(cksum private/admin-password)
docker compose down
"$installer" --state-dir "$state"
[[ $(cksum private/admin-password) == "$before" ]]
[[ $(sql 'SELECT n FROM installer_test.marker') == 1 ]]
[[ $(curl --noproxy '*' -sS -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/erp/health/ready") == 200 ]]
if "$installer" --state-dir "$state" --image example.invalid/other:1 >/dev/null 2>&1; then exit 1; fi
printf 'Docker install, readiness, authenticated bootstrap and persistent restart passed.\n'
