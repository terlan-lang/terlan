#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"

test "$(self_host_worker_limit 1)" = 1
test "$(self_host_worker_limit 8)" = 8
test "$(self_host_worker_limit 16)" = 16
test "$(self_host_worker_limit 32)" = 16
if self_host_worker_limit 0 >/dev/null 2>&1; then
    echo "zero self-host worker limit was accepted" >&2
    exit 1
fi
if self_host_worker_limit invalid >/dev/null 2>&1; then
    echo "non-numeric self-host worker limit was accepted" >&2
    exit 1
fi
printf '%s\n' "Self-host worker limit regression passed."
