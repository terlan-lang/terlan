#!/usr/bin/env bash
set -euo pipefail

# Whole-package self-host compilation legitimately crosses the interactive VM
# resume budget. Keep the runtime hard ceiling while making that ceiling the
# stage default; callers can still select a smaller bounded value explicitly.
export TERLAN_VM_MAX_NATIVE_RESUMES="${TERLAN_VM_MAX_NATIVE_RESUMES:-16777216}"

if [[ $# -ne 3 ]]; then
    echo "usage: self_host_stage_image.sh COMPILER_IMAGE SOURCES_MANIFEST OUTPUT" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"
COMPILER=$1
SOURCES=$2
OUTPUT=$3
ADAPTER=${TERLAN_SELF_HOST_CORE_IMAGE_ADAPTER:-$ROOT/target/debug/terlan-self-host-core-image}
RUNTIME=${TERLAN_VM:-$ROOT/target/release/terlan-vm}
UNIT_CACHE=${TERLAN_SELF_HOST_UNIT_CACHE:-$ROOT/target/cache/terlan-self-host/units}
CACHE_AUTHORITY=${TERLAN_SELF_HOST_CACHE_AUTHORITY:-current}
PREBUILT_PACKAGE=${TERLAN_SELF_HOST_PREBUILT_PACKAGE:-}
JOBS=$(self_host_worker_limit "${TERLAN_SELF_HOST_JOBS:-8}")
NATIVE_RESUMES=${TERLAN_SELF_HOST_NATIVE_RESUMES:-16777216}
HEARTBEAT_SECONDS=${TERLAN_SELF_HOST_HEARTBEAT_SECONDS:-30}
MANAGED_SOFT_HEAP_BYTES=${TERLAN_SELF_HOST_MANAGED_SOFT_HEAP_BYTES:-16777216}
MANAGED_HARD_HEAP_BYTES=${TERLAN_SELF_HOST_MANAGED_HARD_HEAP_BYTES:-536870912}
export TERLAN_VM_MANAGED_SOFT_HEAP_BYTES=$MANAGED_SOFT_HEAP_BYTES
export TERLAN_VM_MANAGED_HARD_HEAP_BYTES=$MANAGED_HARD_HEAP_BYTES

[[ -x $COMPILER ]] || { echo "compiler image is not executable: $COMPILER" >&2; exit 2; }
[[ -s $SOURCES ]] || { echo "source manifest is missing: $SOURCES" >&2; exit 2; }
[[ -x $ADAPTER ]] || { echo "Core image adapter is not executable: $ADAPTER" >&2; exit 2; }
[[ -x $RUNTIME ]] || { echo "Terlan VM is not executable: $RUNTIME" >&2; exit 2; }
if [[ ! $NATIVE_RESUMES =~ ^[1-9][0-9]*$ ]] || (( NATIVE_RESUMES > 16777216 )); then
    echo "TERLAN_SELF_HOST_NATIVE_RESUMES must be between 1 and 16777216" >&2
    exit 2
fi
if [[ ! $HEARTBEAT_SECONDS =~ ^[1-9][0-9]*$ ]]; then
    echo "TERLAN_SELF_HOST_HEARTBEAT_SECONDS must be a positive integer" >&2
    exit 2
fi
if [[ ! $MANAGED_SOFT_HEAP_BYTES =~ ^[1-9][0-9]*$ ]] \
    || [[ ! $MANAGED_HARD_HEAP_BYTES =~ ^[1-9][0-9]*$ ]] \
    || (( MANAGED_SOFT_HEAP_BYTES > MANAGED_HARD_HEAP_BYTES )); then
    echo "self-host managed heap limits must be positive and soft must not exceed hard" >&2
    exit 2
fi

compiler_artifact=$COMPILER
compiler_root=$(CDPATH= cd -- "$(dirname -- "$COMPILER")/.." 2>/dev/null && pwd || true)
if [[ -n $compiler_root && -s $compiler_root/image/terlan-self-host.tvm ]]; then
    compiler_artifact="$compiler_root/image/terlan-self-host.tvm"
fi
compiler_identity=$(sha256sum "$compiler_artifact" | awk '{print $1}')
[[ -n $UNIT_CACHE && $UNIT_CACHE != / ]] || {
    echo "self-host unit cache must not be empty or the filesystem root" >&2
    exit 2
}
worker="$ROOT/compiler/self_host/scripts/self_host_stage_worker.sh"
source_identity=${TERLAN_SELF_HOST_SOURCE_IDENTITY:-}
if [[ -z $source_identity ]]; then
    source_identity=$(
        while IFS= read -r source; do
            [[ -n $source ]] && sha256sum "$source"
        done < "$SOURCES" | sha256sum | awk '{print $1}'
    )
fi
stage_key=$(
    {
        sha256sum "$compiler_artifact" "$ADAPTER" "$RUNTIME" "${BASH_SOURCE[0]}" "$worker"
        find "$ROOT/std/summaries" -maxdepth 1 -type f -name '*.native_boundary.json' -print0 \
            | sort -z | xargs -0 sha256sum
        printf 'source-closure\t%s\ncache-authority\t%s\nprebuilt-package\t%s\nworkers\t%s\nnative-resumes\t%s\nmanaged-soft-heap\t%s\nmanaged-hard-heap\t%s\n' \
            "$source_identity" "$CACHE_AUTHORITY" "$PREBUILT_PACKAGE" "$JOBS" "$NATIVE_RESUMES" \
            "$MANAGED_SOFT_HEAP_BYTES" "$MANAGED_HARD_HEAP_BYTES"
    } | sha256sum | awk '{print $1}'
)
if [[ -x $OUTPUT/bin/terlan-self-host ]] \
    && grep -qx $'stage-key\t'"$stage_key" "$OUTPUT/stage.manifest" 2>/dev/null; then
    printf '%s\n' "$OUTPUT/bin/terlan-self-host"
    exit 0
fi
export ROOT COMPILER SOURCES OUTPUT ADAPTER RUNTIME CACHE_AUTHORITY PREBUILT_PACKAGE
export JOBS NATIVE_RESUMES compiler_identity source_identity stage_key
export PREVIOUS_CACHE="$UNIT_CACHE"

if [[ $OSTYPE == linux* ]]; then
    owner=${TERLAN_SELF_HOST_STAGE_OWNER:-}
    if [[ -z $owner ]]; then
        target=${CARGO_TARGET_DIR:-$ROOT/target}
        cargo build --quiet --locked --manifest-path "$ROOT/Cargo.toml" --target-dir "$target" \
            -p terlan-process-owner --bin terlan-stage-owner
        owner="$target/debug/terlan-stage-owner"
    fi
    [[ -x $owner ]] || { echo "missing stage owner: $owner" >&2; exit 2; }

    # The owner runs in a separate session. Closing this pipe asks it to
    # cancel and reap the entire stage before the script returns. The kernel
    # also closes it if this script is killed before its trap can run.
    caller=$PPID
    exec {cancel_fd}> >(exec "$owner" "$caller" "$HEARTBEAT_SECONDS" "$worker" "$OUTPUT" "$UNIT_CACHE")
    owner_pid=$!
    cancelled=0
    trap 'cancelled=143; exec {cancel_fd}>&-' TERM
    trap 'cancelled=130; exec {cancel_fd}>&-' INT
    trap 'cancelled=129; exec {cancel_fd}>&-' HUP
    status=0
    wait "$owner_pid" || status=$?
    if (( cancelled != 0 )); then
        trap '' HUP TERM INT
        wait "$owner_pid" 2>/dev/null || true
        exit "$cancelled"
    fi
    exec {cancel_fd}>&-
    (( status == 0 )) || exit "$status"
else
    # Keep the portable shell build where Linux subreapers are unavailable.
    mkdir -p "$(dirname "$OUTPUT")" "$(dirname "$UNIT_CACHE")"
    transaction=$(mktemp -d "$(dirname "$OUTPUT")/.self-host-stage.XXXXXX")
    trap 'rm -rf "$transaction"' EXIT
    pending=$(mktemp -d "$(dirname "$UNIT_CACHE")/.self-host-units.XXXXXX")
    trap 'rm -rf "$transaction" "$pending"' EXIT
    bash "$worker" "$transaction" "$pending"
    rm -rf "$OUTPUT" "$UNIT_CACHE"
    mv "$pending" "$UNIT_CACHE"
    mv "$transaction" "$OUTPUT"
    trap - EXIT
fi
test -x "$OUTPUT/bin/terlan-self-host"
grep -qx $'stage-key\t'"$stage_key" "$OUTPUT/stage.manifest"
printf '%s\n' "$OUTPUT/bin/terlan-self-host"
