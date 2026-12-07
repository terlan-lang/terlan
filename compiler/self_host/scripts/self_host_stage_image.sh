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
cache_compiler_receipt="$UNIT_CACHE/current-compiler.sha256"
if ! grep -qxF "$compiler_identity" "$cache_compiler_receipt" 2>/dev/null; then
    rm -rf "$UNIT_CACHE"
    mkdir -p "$UNIT_CACHE"
    printf '%s\n' "$compiler_identity" > "$cache_compiler_receipt"
fi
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
        sha256sum "$compiler_artifact" "$ADAPTER" "$RUNTIME" "${BASH_SOURCE[0]}"
        find "$ROOT/std/summaries" -maxdepth 1 -type f -name '*.native_boundary.json' -print0 \
            | sort -z | xargs -0 sha256sum
        printf 'source-closure\t%s\ncache-authority\t%s\nprebuilt-package\t%s\nworkers\t%s\nnative-resumes\t%s\nmanaged-soft-heap\t%s\nmanaged-hard-heap\t%s\n' \
            "$source_identity" "$CACHE_AUTHORITY" "$PREBUILT_PACKAGE" "$JOBS" "$NATIVE_RESUMES" \
            "$MANAGED_SOFT_HEAP_BYTES" "$MANAGED_HARD_HEAP_BYTES"
    } | sha256sum | awk '{print $1}'
)
rewrite_interface_manifest() {
    find "$1/package/interfaces" -maxdepth 1 -type f -name '*.interface' -print \
        | sort > "$1/package/interfaces.manifest"
}

if [[ -x $OUTPUT/bin/terlan-self-host ]] \
    && grep -qx $'stage-key\t'"$stage_key" "$OUTPUT/stage.manifest" 2>/dev/null; then
    printf '%s\n' "$OUTPUT/bin/terlan-self-host"
    exit 0
fi
mkdir -p "$(dirname "$OUTPUT")"
transaction=$(mktemp -d "$(dirname "$OUTPUT")/.self-host-stage.XXXXXX")
trap 'rm -rf "$transaction"' EXIT

domain_framed_key() {
    local domain=$1 field length
    shift
    {
        printf '%s\0' "$domain"
        for field in "$@"; do
            length=${#field}
            printf '%016x' "$length" | xxd -r -p
            printf '%s' "$field"
        done
    } | sha256sum | awk '{print $1}'
}

seed_current_interfaces() {
    local units="$OUTPUT/package/units.tsv"
    local interfaces="$OUTPUT/package/interfaces"
    local seeded=0 unit source source_identity expected marker interface key destination
    [[ -s $units && -d $interfaces ]] || return 0
    mkdir -p "$UNIT_CACHE/interfaces"
    while IFS=$'\t' read -r unit source; do
        [[ -n $unit && -s $source ]] || continue
        interface="$interfaces/$unit.interface"
        marker="$interface.cache-key"
        [[ -s $interface && -s $marker ]] || continue
        source_identity=$(sha256sum "$source" | awk '{print $1}')
        expected=$(printf '%s' "interface:current-v7:$source_identity" | sha256sum | awk '{print $1}')
        grep -qxF "$expected" "$marker" || continue
        grep -q $'^interface\tterlan.self-host.interface-catalog/v7\t' "$interface" || continue
        key=$(domain_framed_key \
            'terlan.self-host.interface-cache/v2' \
            "$CACHE_AUTHORITY" \
            "$source_identity")
        destination="$UNIT_CACHE/interfaces/$key.interface"
        if [[ ! -s $destination ]]; then
            cp --reflink=auto "$interface" "$destination"
        fi
        seeded=$((seeded + 1))
    done < "$units"
    printf 'seeded-current-interfaces=%s\n' "$seeded"
}

seed_current_interfaces

run_with_heartbeat() {
    local label=$1 child heartbeat status started
    shift
    started=$SECONDS
    "$@" &
    child=$!
    (
        while sleep "$HEARTBEAT_SECONDS"; do
            kill -0 "$child" 2>/dev/null || exit 0
            printf '%s: elapsed=%ss pid=%s\n' "$label" "$((SECONDS - started))" "$child" >&2
        done
    ) &
    heartbeat=$!
    if wait "$child"; then
        status=0
    else
        status=$?
    fi
    kill "$heartbeat" 2>/dev/null || true
    wait "$heartbeat" 2>/dev/null || true
    printf '%s: completed elapsed=%ss status=%s\n' "$label" "$((SECONDS - started))" "$status" >&2
    return "$status"
}

package="$transaction/package"
if [[ -n $PREBUILT_PACKAGE ]]; then
    grep -qx 'complete' "$PREBUILT_PACKAGE/complete.marker"
    mkdir -p "$package"
    cp -a --reflink=auto "$PREBUILT_PACKAGE/." "$package/"
else
    run_with_heartbeat "self-host package-build" \
        env TERLAN_VM_MAX_NATIVE_RESUMES="$NATIVE_RESUMES" "$COMPILER" package-build \
        "$COMPILER" "$CACHE_AUTHORITY" "$SOURCES" "$package" "$UNIT_CACHE" "$JOBS"
fi
grep -qx 'complete' "$package/complete.marker"

artifacts=()
while IFS=$'\t' read -r unit source; do
    [[ -n $unit && -n $source ]] || continue
    artifact="$package/modules/$unit.abi1.json"
    [[ -s $artifact ]] || {
        echo "stage module artifact is missing: $artifact" >&2
        exit 1
    }
    artifacts+=("$artifact")
done < "$package/units.tsv"
[[ ${#artifacts[@]} -gt 0 ]] || { echo 'stage package contains no modules' >&2; exit 1; }

mkdir -p "$transaction/image" "$transaction/runtime" "$transaction/bin"
"$ADAPTER" --interfaces "$package/interfaces.manifest" \
    --native-summaries "$ROOT/std/summaries" \
    "$transaction/image/terlan-self-host.tvm" "${artifacts[@]}"
install -m 0755 "$RUNTIME" "$transaction/runtime/terlan-vm"

cat > "$transaction/bin/terlan-self-host" <<'WRAPPER'
#!/usr/bin/env sh
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
: "${TERLAN_VM_MANAGED_SOFT_HEAP_BYTES:=16777216}"
: "${TERLAN_VM_MANAGED_HARD_HEAP_BYTES:=536870912}"
export TERLAN_VM_MANAGED_SOFT_HEAP_BYTES
export TERLAN_VM_MANAGED_HARD_HEAP_BYTES
exec "$ROOT/runtime/terlan-vm" run \
    "$ROOT/image/terlan-self-host.tvm" \
    --entry self_host.Main.main \
    -- "$@"
WRAPPER
chmod 0755 "$transaction/bin/terlan-self-host"

{
    printf 'schema\tterlan.self-host.stage-image/v1\n'
    printf 'stage-key\t%s\n' "$stage_key"
    printf 'compiler-sha256\t%s\n' "$compiler_identity"
    printf 'source-closure-sha256\t%s\n' "$source_identity"
    printf 'module-count\t%s\n' "${#artifacts[@]}"
    printf 'image-sha256\t%s\n' "$(sha256sum "$transaction/image/terlan-self-host.tvm" | awk '{print $1}')"
} > "$transaction/stage.manifest"

rm -rf "$OUTPUT"
mv "$transaction" "$OUTPUT"
trap - EXIT
rewrite_interface_manifest "$OUTPUT"
printf '%s\n' "$OUTPUT/bin/terlan-self-host"
