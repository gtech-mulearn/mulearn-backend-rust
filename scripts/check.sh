#!/usr/bin/env bash
# The gate every change passes before it is committed. It runs every check, prints a summary, and exits non-zero
# when any check failed, so a script or an agent can trust the exit code.
#
#   scripts/check.sh            rustfmt, clippy (warnings are errors), the 400-line rule, Python tool tests,
#                               every Rust test (unit, property, integration) and the doc tests
#   scripts/check.sh --quick    the same without the Rust tests (for a change to docs or scripts only)
#
# The API tests need a local test database. They skip themselves when MULEARN_RS_TEST_ENV_FILE is not set, so this
# script counts that as a failure: a run without them does not prove a change. See docs/operations/running-tests.md.
# Set CARGO_TARGET_DIR to a disk with room first: a full debug build with its tests takes about 11 GB.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

quick=0
(( $# <= 1 )) || { echo "usage: scripts/check.sh [--quick]" >&2; exit 2; }
case "${1:-}" in
  "") ;;
  --quick) quick=1 ;;
  *) echo "usage: scripts/check.sh [--quick]" >&2; exit 2 ;;
esac

failed=()
gate() {
  local name=$1; shift
  echo "== $name"
  if "$@"; then echo "   ok: $name"; else echo "   FAILED: $name"; failed+=("$name"); fi
}

# Every Rust file, sources and tests, has at most 400 lines.
within_400_lines() {
  local over
  over=$(find crates -name '*.rs' -exec wc -l {} + | awk '$2 != "total" && $1 > 400 {print "   " $1 " " $2}') ||
    { echo "   could not count the lines of the Rust files"; return 1; }
  [[ -z "$over" ]] || { echo "   files over 400 lines:"; echo "$over"; return 1; }
}

api_tests_configured() {
  [[ -n "${MULEARN_RS_TEST_ENV_FILE:-}" ]] && return 0
  echo "   MULEARN_RS_TEST_ENV_FILE is not set: the API tests would skip themselves."
  return 1
}

gate "rustfmt" cargo fmt --all -- --check
gate "clippy" cargo clippy --workspace --all-targets -q -- -D warnings
gate "400-line rule" within_400_lines
gate "python tool tests" python3 -m unittest discover -s tools -p 'test_*.py' -q
if (( ! quick )); then
  gate "API tests configured" api_tests_configured
  gate "rust tests" cargo test --workspace --all-targets -q
  gate "doc tests" cargo test --workspace --doc -q
fi

echo
if (( ${#failed[@]} )); then
  printf 'CHECK FAILED: %s\n' "${failed[*]}"
  exit 1
fi
echo "CHECK PASSED$( (( quick )) && echo ' (quick: no Rust tests)')"
