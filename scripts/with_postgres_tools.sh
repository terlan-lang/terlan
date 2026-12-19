#!/usr/bin/env bash
# Run a database validation command with one matching set of local tools.
set -euo pipefail
# The compiler resolves its worker beside the executable. Isolate this
# feature set so concurrent validation retains the ordinary toolchain.
target="${CARGO_TARGET_DIR:-$PWD/target}/postgres-validation"
mkdir -p "$target"
target=$(cd "$target" && pwd -P)
cargo build --locked -p terlan --no-default-features \
  --features native-codegen,postgres-libpq --target-dir "$target" \
  --bin terlc --bin terlan-vm --bin terlan-native-worker
export TERLC="$target/debug/terlc" TERLAN_COMPILER="$target/debug/terlc"
export TERLAN_VM_RUNNER="$target/debug/terlan-vm" TERLAN_NATIVE_WORKER="$target/debug/terlan-native-worker"
cargo build --locked -p terlan-migrations --bin terlan-migrations --target-dir "$target"
export TERLAN_MIGRATIONS="$target/debug/terlan-migrations"
exec "$@"
