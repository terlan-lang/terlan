#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
    echo "usage: package_stage.sh OUTPUT_DIRECTORY [SEED_DIRECTORY]" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
OUTPUT=$1
SEED=${2:-}
TERLC=${TERLC:-$ROOT/target/bootstrap/terlc1/terlc}
# Bootstrap stages prove compiler parity, not release-code optimization. The
# development policy emits bounded, reusable module objects; release remains
# available explicitly for final distribution validation.
PROFILE=${TERLAN_SELF_HOST_PROFILE:-development}
CACHE=${TERLAN_SELF_HOST_CACHE:-$ROOT/target/quality/self-host-build-cache}
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"
JOBS=$(self_host_worker_limit "${TERLAN_SELF_HOST_JOBS:-8}")

case "$TERLC" in
    */target/debug/terlc|*/target/bootstrap/terlc0/terlc|target/debug/terlc|target/bootstrap/terlc0/terlc)
        echo "recovery compiler is not admitted on the normal package path: $TERLC" >&2
        exit 2
        ;;
esac


case "$PROFILE" in
    development)
        PROFILE_ARGS=()
        ;;
    release)
        PROFILE_ARGS=(--release)
        ;;
    *)
        echo "unsupported self-host package profile: $PROFILE" >&2
        exit 2
        ;;
esac

if [[ -n "$SEED" ]]; then
    if [[ ! -d "$SEED" ]]; then
        echo "seed directory does not exist: $SEED" >&2
        exit 2
    fi
    if [[ -d "$OUTPUT" ]] && find "$OUTPUT" -mindepth 1 -print -quit | grep -q .; then
        echo "seeded output directory must be empty: $OUTPUT" >&2
        exit 2
    fi
    mkdir -p "$OUTPUT"
    cp -a --reflink=auto "$SEED"/. "$OUTPUT"/
fi

TERLAN_BUILD_JOBS="$JOBS" "$TERLC" --incremental build \
    --cache-dir "$CACHE" \
    "$ROOT/compiler/self_host" \
    --target terlan-vm \
    "${PROFILE_ARGS[@]}" \
    --out-dir "$OUTPUT"
