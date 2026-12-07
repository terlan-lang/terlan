#!/usr/bin/env bash
set -euo pipefail

if [[ $# -gt 1 ]]; then
    echo "usage: package_stage.sh [OUTPUT_DIRECTORY]" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"
OUTPUT=${1:-$ROOT/target/quality/self-host}
COMPILER=${TERLAN_SELF_HOST_IMAGE:-$ROOT/target/quality/self-host/bin/terlan-self-host}
SOURCES=${TERLAN_SELF_HOST_SOURCES:-$ROOT/target/quality/self-host/package/sources.manifest}
JOBS=$(self_host_worker_limit "${TERLAN_SELF_HOST_JOBS:-8}")

[[ -x $COMPILER ]] || {
    echo "self-hosted compiler image is missing: $COMPILER" >&2
    exit 2
}
[[ -s $SOURCES ]] || {
    echo "self-hosted source manifest is missing: $SOURCES" >&2
    exit 2
}
export TERLAN_SELF_HOST_JOBS=$JOBS
exec "$ROOT/compiler/self_host/scripts/self_host_stage_image.sh" \
    "$COMPILER" "$SOURCES" "$OUTPUT"
