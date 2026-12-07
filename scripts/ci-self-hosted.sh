#!/usr/bin/env bash
# Run only on an isolated runner, after a maintainer has reviewed the exact revision.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

level="${ERPFORALL_CI_LEVEL:?Set basic, normal or advanced}"
requested="${ERPFORALL_CI_PACKAGES:-}"
if [[ "${ERPFORALL_RC:-false}" == true ]]; then
  [[ "$level" == normal ]] || { echo "RC requires normal tests, not basic or advanced" >&2; exit 2; }
  requested="$(paste -sd ' ' scripts/rc-packages.txt)"
fi
kit="${ERPFORALL_AGENT_KIT_DIR:?Missing Agent Kit checkout}"
receipts="${ERPFORALL_CI_RECEIPTS:?Missing test receipt directory}"
[[ -f "$kit/tools/test-levels.py" ]] || { echo "Agent Kit not found" >&2; exit 2; }
case "$level" in
  basic) floor=30 ;;
  normal) floor=50 ;;
  advanced) floor=100 ;;
  *) echo "Invalid validation level" >&2; exit 2 ;;
esac

packages=()
if [[ -n "$requested" ]]; then
  [[ "$requested" != *$'\n'* && "$requested" != *$'\r'* ]] || { echo "Use one space-separated package list" >&2; exit 2; }
  read -r -a packages <<< "$requested"
fi
args=()
for p in "${packages[@]}"; do
  [[ "$p" =~ ^[A-Za-z0-9_][A-Za-z0-9_-]*$ ]] || { echo "Invalid Cargo package name" >&2; exit 2; }
  args+=(--package "$p")
done
if [[ "$level" == advanced && ${#args[@]} -ne 0 ]]; then
  echo "advanced always checks the full workspace; leave packages empty" >&2
  exit 2
fi
if [[ "$level" != advanced && ${#args[@]} -eq 0 ]]; then
  mode="$(python3 -I scripts/affected-packages.py --base origin/main --committed-only --format json | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["mode"])')"
  if [[ "$mode" != affected ]]; then
    echo "Plan is $mode. Supply explicit packages for a bounded build, or choose advanced." >&2
    exit 2
  fi
fi

# Each run owns its target and database. Keep dependency downloads in CARGO_HOME;
# do not keep a growing shared test target on the runner.
run="${ERPFORALL_CI_RUN_DIR:?Missing run directory}"
[[ "${CARGO_TARGET_DIR:-}" == "$run/target" && -f "$run/.erpforall-owner" ]] || {
  echo "Missing owned CI target" >&2; exit 2;
}
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
threads="${ERPFORALL_TEST_THREADS:-6}"
[[ "$threads" =~ ^[1-9][0-9]*$ ]] && (( threads <= 12 )) || {
  echo "Set ERPFORALL_TEST_THREADS between 1 and 12" >&2; exit 2;
}
# Normal still covers only the fixed RC packages. Collect all failures in one
# compile/test attempt rather than repeatedly rebuilding for each first failure.
# Keep fail-fast available as an explicit runner-side opt-in.
export ERPFORALL_CI_FAIL_FAST="${ERPFORALL_CI_FAIL_FAST:-0}"
# Optional compiler cache is provisioned by the runner owner, never auto-installed.
if [[ -z "${RUSTC_WRAPPER:-}" ]] && command -v sccache >/dev/null 2>&1; then
  export RUSTC_WRAPPER="$(command -v sccache)"
fi
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
mkdir -p "$CARGO_TARGET_DIR" "$receipts"
df -h "$CARGO_TARGET_DIR"
free_kib="$(df -Pk "$CARGO_TARGET_DIR" | awk 'END { print $4 }')"
if (( free_kib < floor * 1024 * 1024 )); then
  echo "Refusing Rust build: need at least $floor GiB free on target volume." >&2
  exit 1
fi
rustup show
cargo --version
cargo clippy --version
git rev-parse HEAD

cleanup() {
  local status=$?
  trap - EXIT
  set +e
  bash scripts/ci-run-resources.sh test-cleanup
  local cleaned=$?
  if (( status == 0 && cleaned != 0 )); then status=$cleaned; fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ "$level" != basic ]]; then
  cargo nextest --version
  # Use the native server already provisioned by the runner owner. No initdb,
  # pg_ctl, Docker database, or change to the server's durability settings.
  source scripts/ci-postgres.sh
  ci_pg_connect
  ci_pg_preflight
  export ERP_TESTKIT_RUN_ID="$(ci_pg_run_id)"
  export DATABASE_URL="$(python3 -I -c 'import os,urllib.parse; p=urllib.parse.quote(os.environ["PGPASSWORD"],safe=""); print("postgresql://erpforall:"+p+"@127.0.0.1:"+os.environ["PGPORT"]+"/postgres")')"
  export ERP_TEST_DATABASE_URLS="$DATABASE_URL"
  echo "::add-mask::$DATABASE_URL"
  printf '%s\n' "$ERP_TESTKIT_RUN_ID" > "$run/pg-ready"

  # CLI integration binaries include browser tests, even when the diff is Rust-only.
  # Prepare the pinned toolchain and compiler before Agent Kit captures artifacts.
  if [[ "$level" == advanced || " ${packages[*]} " == *" erp-cli "* || ${#packages[@]} == 0 ]]; then
    scripts/web-toolchain.sh install
    eval "$(scripts/web-toolchain.sh env)"
    pnpm --dir web install --frozen-lockfile
    cargo build --locked -p erp-ui-compiler-cli --bin erp-ui-compile
    if [[ -z "${CHROME_BIN:-}" ]]; then
      for candidate in google-chrome chromium chromium-browser; do
        if command -v "$candidate" >/dev/null; then CHROME_BIN="$(command -v "$candidate")"; break; fi
      done
    fi
    if [[ -z "${CHROME_BIN:-}" ]]; then
      pnpm --dir web exec playwright install chromium
      CHROME_BIN="$(cd web && node -e 'console.log(require("playwright").chromium.executablePath())')"
    fi
    export CHROME_BIN
    [[ -x "$CHROME_BIN" ]] || { echo "Browser binary not executable: $CHROME_BIN" >&2; exit 2; }
    (cd web && node --input-type=module -e 'import {chromium} from "playwright"; const browser=await chromium.launch({executablePath:process.env.CHROME_BIN,headless:true}); await browser.close();')
  fi
else
  unset DATABASE_URL ERP_TEST_DATABASE_URLS
fi

python3 -I "$kit/tools/test-levels.py" "$level" --no-deploy --base origin/main \
  --out "$receipts" --min-free-gib "$floor" --threads "$threads" "${args[@]}"
python3 -I "$kit/tools/test-levels.py" status --out "$receipts" --require "$level"
