#!/usr/bin/env bash
# Run one exact Cargo test gate and fail when the filter matches no tests.
#
# Inputs:
# - All command-line arguments after `cargo test`.
#
# Outputs:
# - The original Cargo test output on stdout/stderr.
# - Exit code 0 only when Cargo succeeds and at least one test group runs a
#   non-zero number of tests.
#
# Transformation:
# - Captures Cargo output, preserves it for the caller, and scans the stable
#   `running N tests` lines emitted by Rust's test harness.
set -uo pipefail

test_profile=${TERLAN_CARGO_TEST_PROFILE:-dev}
case "$test_profile" in
  ''|*[!A-Za-z0-9_-]*) echo "invalid Cargo test profile: $test_profile" >&2; exit 2 ;;
esac

# Artifact-building Rust tests invoke the compiler in-process, so Cargo cannot
# discover the VM by looking beside its test harness in target/debug/deps.
# Bind the exact VM selected by the suite, or the VM paired with TERLC, before
# Cargo starts.  This keeps focused and broad lanes on one compiler/runtime
# generation without requiring every caller to repeat environment plumbing.
if [[ -z ${TERLAN_VM_RUNNER:-} ]]; then
  paired_vm=${TERLAN_RUST_SUITE_VM:-}
  if [[ -n "$paired_vm" ]]; then
    if [[ ! -x "$paired_vm" || -L "$paired_vm" ]]; then
      echo "exact cargo test requires an executable, non-symlink VM: $paired_vm" >&2
      exit 2
    fi
    export TERLAN_VM_RUNNER="$paired_vm"
  elif [[ -n ${TERLC:-} ]]; then
    paired_vm="$(dirname "$TERLC")/terlan-vm"
    if [[ -x "$paired_vm" && ! -L "$paired_vm" ]]; then
      export TERLAN_VM_RUNNER="$paired_vm"
    fi
  fi
fi

output=$(mktemp)
trap 'rm -f "$output"' EXIT HUP INT TERM
set +e
cargo test --profile "$test_profile" "$@" 2>&1 | tee "$output"
status=${PIPESTATUS[0]}
set -e

if [ "$status" -ne 0 ]; then
  exit "$status"
fi

if ! awk '/^running [0-9]+ tests?$/ { if ($2 + 0 > 0) found = 1 } END { exit found ? 0 : 1 }' "$output"; then
  echo "exact cargo test matched zero tests: cargo test --profile $test_profile $*" >&2
  exit 1
fi
