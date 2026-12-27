#!/bin/bash
# run-tests.sh — grouped test runner for the full Rust suite.
#
# Why groups: the root package's in-crate tests are feature-gated
# (core-tests, g1-tests..g6-tests in Cargo.toml) so one test compile
# stays small, and the workspace crates are not default members, so a
# plain `cargo test` at the root runs only a small slice of the
# suite. This script runs every group sequentially, each under the
# one-slot -j2 gate (scripts/cargo-slot.sh), with --locked and the
# [profile.test] profile (no fat LTO / strip / panic=abort).
#
# Usage:
#   scripts/run-tests.sh              # all groups, fail fast
#   scripts/run-tests.sh root core    # named groups only
#   scripts/run-tests.sh workspace    # crates/* + sdk, not the root pkg
#
# Extra args after `--` are passed to every cargo test invocation
# (e.g. `scripts/run-tests.sh core -- --nocapture`).
#
# VELORS_TEST_TIMEOUT=<seconds> bounds each group (default 3600;
# 0 disables). A group that hits the bound is reported as a hang,
# not a pass.
set -uo pipefail
cd "$(dirname "$0")/.."

groups=()
extra=()
seen_dd=0
for a in "$@"; do
  if [ "$seen_dd" = 1 ]; then
    extra+=("$a")
  elif [ "$a" = "--" ]; then
    seen_dd=1
  else
    groups+=("$a")
  fi
done
if [ "${#groups[@]}" -eq 0 ]; then
  groups=(root core g1 g2 g3 g4 g5 g6 workspace)
fi

timeout_s="${VELORS_TEST_TIMEOUT:-3600}"

run_group() {
  local name="$1"; shift
  echo "== test group: $name (cargo test $*)"
  local start=$SECONDS
  if [ "$timeout_s" != "0" ] && command -v timeout >/dev/null 2>&1; then
    timeout --signal=TERM --kill-after=30s "${timeout_s}s" \
      bash scripts/cargo-slot.sh test --locked "$@" "${extra[@]}"
  else
    bash scripts/cargo-slot.sh test --locked "$@" "${extra[@]}"
  fi
  local rc=$?
  if [ "$rc" = 124 ] || [ "$rc" = 137 ]; then
    echo "ERROR test group $name timed out after ${timeout_s}s (hang, not a pass)" >&2
  elif [ "$rc" != 0 ]; then
    echo "ERROR test group $name failed (exit $rc, $((SECONDS-start))s)" >&2
  else
    echo "== test group $name ok ($((SECONDS-start))s)"
  fi
  return "$rc"
}

for g in "${groups[@]}"; do
  case "$g" in
    root)      run_group root ;;
    core)      run_group core --lib --features core-tests ;;
    g1|g2|g3|g4|g5|g6)
               run_group "$g" --lib --features "${g}-tests" ;;
    workspace) run_group workspace --workspace --exclude velors ;;
    all)
      # Re-invoke with the explicit list so `all` composes with the
      # same fail-fast and timeout handling.
      bash "$0" root core g1 g2 g3 g4 g5 g6 workspace \
        ${extra:+-- "${extra[@]}"} || exit $?
      ;;
    *)
      echo "usage: scripts/run-tests.sh [root|core|g1|g2|g3|g4|g5|g6|workspace|all ...] [-- <cargo test args>]" >&2
      exit 2
      ;;
  esac
  rc=$?
  if [ "$rc" != 0 ]; then
    exit "$rc"
  fi
done
echo "== all requested test groups ok"
