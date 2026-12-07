#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
    echo "usage: source_closure.sh OUTPUT_MANIFEST" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
SELF_HOST_IMAGE="$ROOT/target/quality/self-host/bin/terlan-self-host"
if [[ ! -x "$SELF_HOST_IMAGE" ]]; then
    echo "current self-host image is unavailable: $SELF_HOST_IMAGE" >&2
    exit 2
fi
"$SELF_HOST_IMAGE" source-closure "$1"
