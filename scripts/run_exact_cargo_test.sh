#!/usr/bin/env bash
# Fail a focused Cargo test gate unless a selected test actually passed.
#
# Inputs:
# - All command-line arguments after `cargo test`.
#
# Outputs:
# - The original Cargo test output on stdout/stderr.
# - Exact selections also require every matching test to run.
#
# Transformation:
# - Read completed libtest summaries. The initial count includes ignored tests.
set -uo pipefail

test_profile=${TERLAN_CARGO_TEST_PROFILE:-dev}
case "$test_profile" in
  ''|*[!A-Za-z0-9_-]*) echo "invalid Cargo test profile: $test_profile" >&2; exit 2 ;;
esac

output=$(mktemp)
trap 'rm -f "$output"' EXIT HUP INT TERM
set +e
cargo test --profile "$test_profile" "$@" 2>&1 | tee "$output"
status=("${PIPESTATUS[@]}")
set -e

if (( status[0] != 0 )); then exit "${status[0]}"; fi
if (( status[1] != 0 )); then exit "${status[1]}"; fi

read -r passed ignored < <(awk '
  /^test result: ok\. [0-9]+ passed; [0-9]+ failed; [0-9]+ ignored;/ {
    passed += $4
    ignored += $8
  }
  END { print passed + 0, ignored + 0 }
' "$output")
# Broad module filters include tests owned by separate opt-in gates.
if (( ignored > 0 )) && { (( passed == 0 )) || [[ " $* " == *" --exact "* ]]; }; then
  echo "exact cargo test skipped $ignored ignored test(s): cargo test --profile $test_profile $*" >&2
  exit 1
fi
if (( passed == 0 )); then
  echo "exact cargo test matched zero tests with a passing result: cargo test --profile $test_profile $*" >&2
  exit 1
fi
