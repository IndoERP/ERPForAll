#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
set -eu
scripts=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# Make the prerequisite check deterministic without contacting a server.
printf '#!/bin/sh\nprintf "18|true\\n"\n' > "$tmp/psql"
chmod +x "$tmp/psql"
export PATH="$tmp:$PATH" PGUSER=installer_test
export ERPFORALL_INSTALL_UNAME_S=Linux ERPFORALL_INSTALL_UNAME_M=x86_64
command=(bash "$scripts/install.sh")
opts=(--dry-run --state-dir "$tmp/state")
"${command[@]}" --binary --tag v1.0.0-rc.1 "${opts[@]}" > "$tmp/binary"
grep -q 'verify SHA-256' "$tmp/binary"
if grep -Eq 'cargo build|pnpm --dir' "$tmp/binary"; then exit 1; fi
"${command[@]}" --source "${opts[@]}" > "$tmp/source"
grep -q 'cargo build' "$tmp/source"
"${command[@]}" "${opts[@]}" > "$tmp/legacy"
cmp "$tmp/source" "$tmp/legacy"
test ! -e "$tmp/state"
if "${command[@]}" --binary --rebuild "${opts[@]}" > "$tmp/error" 2>&1; then exit 1; fi
grep -q 'require --source' "$tmp/error"
mkdir "$tmp/state"
printf 'SAVED_INSTALL_MODE=binary\n' > "$tmp/state/state.env"
if "${command[@]}" --source "${opts[@]}" > "$tmp/error" 2>&1; then exit 1; fi
grep -q 'belongs to a binary installation' "$tmp/error"
echo 'Install mode and legacy state checks passed'
