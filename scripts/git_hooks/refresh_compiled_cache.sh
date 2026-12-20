#!/usr/bin/env bash
set -euo pipefail

# Only the action's exact cache hit may refresh artifacts. Cargo compares
# generated files and dependencies to fingerprints at nanosecond precision.
# One reference time keeps a later find batch from invalidating earlier ones.
stamp=$(mktemp)
trap 'rm -f "$stamp"' EXIT
for path in \
  target/debug/.fingerprint target/debug/build target/debug/deps \
  target/release/.fingerprint target/release/build target/release/deps \
  target/*/release/.fingerprint target/*/release/build target/*/release/deps; do
  if [[ -e "$path" ]]; then
    find "$path" -type f -exec touch -m -r "$stamp" {} +
  fi
done
for executable in \
  target/debug/terlc target/debug/terlan-vm \
  target/debug/terlan-native-worker target/debug/terlan-test-orchestrator \
  target/validation-tools/terlan-test-orchestrator; do
  if [[ -f "$executable" && ! -L "$executable" ]]; then
    touch -m -r "$stamp" "$executable"
  fi
done
