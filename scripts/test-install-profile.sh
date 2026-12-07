#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/install-profile.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
[[ $(select_install_profile '' '' '' "$tmp") == local ]]
[[ $(select_install_profile '' release done "$tmp") == release ]]
[[ $(select_install_profile local release done "$tmp") == local ]]
! select_install_profile '' '' done "$tmp"
for profile in local release; do
  mkdir -p "$tmp/target/$profile"
  touch "$tmp/target/$profile/erp" "$tmp/target/$profile/erp-ui-compile"
  chmod +x "$tmp/target/$profile/erp" "$tmp/target/$profile/erp-ui-compile"
  if [[ "$profile" == local ]]; then [[ $(select_install_profile '' '' done "$tmp") == local ]]; fi
done
! select_install_profile '' '' done "$tmp"
rm "$tmp/target/local/erp"
[[ $(select_install_profile '' '' done "$tmp") == release ]]
! select_install_profile '' corrupt done "$tmp"
echo 'Install profile cases passed'
