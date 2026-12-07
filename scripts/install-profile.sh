#!/usr/bin/env bash
# Source-only helper. Return a profile or fail rather than guessing ambiguous old state.
select_install_profile() {
  local requested=$1 saved=$2 phase=$3 checkout=$4
  if [[ -n "$requested" ]]; then
    case "$requested" in local|release) printf '%s' "$requested"; return 0;; esac
    return 1
  fi
  if [[ -n "$saved" ]]; then
    case "$saved" in local|release) printf '%s' "$saved"; return 0;; esac
    return 1
  fi
  if [[ -z "$phase" ]]; then printf '%s' local; return 0; fi
  local local_ready=0 release_ready=0
  if [[ -x "$checkout/target/local/erp" && -x "$checkout/target/local/erp-ui-compile" ]]; then local_ready=1; fi
  if [[ -x "$checkout/target/release/erp" && -x "$checkout/target/release/erp-ui-compile" ]]; then release_ready=1; fi
  case "$local_ready:$release_ready" in
    1:0) printf '%s' local;;
    0:1) printf '%s' release;;
    *) return 1;;
  esac
}
