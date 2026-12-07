#!/usr/bin/env bash
set -euo pipefail
image=${1:?image tag required}
config=${2:?absolute path to test configuration directory required}
shift 2
[[ "$config" = /* && -f "$config/server.toml" ]] || { echo 'Test server.toml missing' >&2; exit 2; }
name="erpforall-smoke-$$"
cleanup() { docker rm -f "$name" >/dev/null 2>&1 || true; }
trap cleanup EXIT
docker run --detach --name "$name" --publish 127.0.0.1::8069 \
  --mount "type=bind,source=$config,target=/etc/erp,readonly" "$@" "$image" >/dev/null
port=$(docker port "$name" 8069/tcp | sed -n 's/^127[.]0[.]0[.]1://p' | head -n1)
[[ -n "$port" ]] || { echo 'Cannot resolve published HTTP port' >&2; exit 1; }
[[ $(docker exec "$name" id -u) != 0 ]] || { echo 'Runtime is root' >&2; exit 1; }
for ((i=0;i<60;i++)); do
  if curl --fail --silent --max-time 2 "http://127.0.0.1:$port/erp/health/ready" >/dev/null; then
    echo 'Docker runtime readiness passed'; exit 0
  fi
  [[ $(docker inspect -f '{{.State.Running}}' "$name") == true ]] || break
  sleep 1
done
echo 'Docker runtime readiness failed; inspect the test container locally without sharing credentials.' >&2
exit 1
