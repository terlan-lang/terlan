#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 3 ]]; then
    echo "usage: bounded_package_stage.sh SELF_HOST_IMAGE SOURCES_MANIFEST OUTPUT_DIRECTORY" >&2
    exit 2
fi

IMAGE=$1
SOURCES=$2
OUTPUT=$3
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"
source "$ROOT/compiler/self_host/scripts/bounded_package_stage_support.sh"
JOBS=$(self_host_worker_limit "${TERLAN_SELF_HOST_JOBS:-8}")
BATCH_UNITS=${TERLAN_SELF_HOST_BATCH_UNITS:-4}
HEAVY_JOBS=${TERLAN_SELF_HOST_HEAVY_JOBS:-1}
HEAVY_BATCH_UNITS=${TERLAN_SELF_HOST_HEAVY_BATCH_UNITS:-2}
HEAVY_BYTES=${TERLAN_SELF_HOST_HEAVY_BYTES:-65536}
CACHE=${TERLAN_SELF_HOST_PACKAGE_CACHE:-$ROOT/target/cache/terlan-self-host/package}
CACHE_AUTHORITY=${TERLAN_SELF_HOST_CACHE_AUTHORITY:-current}
ADOPT_CURRENT_ARTIFACTS=${TERLAN_SELF_HOST_ADOPT_CURRENT_ARTIFACTS:-0}
INTERFACE_CACHE_EPOCH=${TERLAN_SELF_HOST_INTERFACE_CACHE_EPOCH:-current-v7}
REFRESH_INTERFACES=${TERLAN_SELF_HOST_REFRESH_INTERFACES:-0}
INTERFACE_ONLY=${TERLAN_SELF_HOST_INTERFACE_ONLY:-0}
TERLAN_VM_MAX_NATIVE_RESUMES=${TERLAN_SELF_HOST_NATIVE_RESUMES:-16777216}
TERLAN_VM_MANAGED_SOFT_HEAP_BYTES=${TERLAN_SELF_HOST_MANAGED_SOFT_HEAP_BYTES:-16777216}
TERLAN_VM_MANAGED_HARD_HEAP_BYTES=${TERLAN_SELF_HOST_MANAGED_HARD_HEAP_BYTES:-536870912}
export TERLAN_VM_MAX_NATIVE_RESUMES
export TERLAN_VM_MANAGED_SOFT_HEAP_BYTES
export TERLAN_VM_MANAGED_HARD_HEAP_BYTES

if [[ ! -x "$IMAGE" ]]; then
    echo "self-host image is not executable: $IMAGE" >&2
    exit 2
fi
if [[ ! -s "$SOURCES" ]]; then
    echo "source manifest is missing or empty: $SOURCES" >&2
    exit 2
fi
if [[ ! "$BATCH_UNITS" =~ ^[1-9][0-9]*$ ]]; then
    echo "TERLAN_SELF_HOST_BATCH_UNITS must be a positive integer" >&2
    exit 2
fi
if [[ ! "$HEAVY_JOBS" =~ ^[1-9][0-9]*$ ]] || (( HEAVY_JOBS > JOBS )); then
    echo "TERLAN_SELF_HOST_HEAVY_JOBS must be positive and no greater than TERLAN_SELF_HOST_JOBS" >&2
    exit 2
fi
if [[ ! "$HEAVY_BATCH_UNITS" =~ ^[1-9][0-9]*$ ]]; then
    echo "TERLAN_SELF_HOST_HEAVY_BATCH_UNITS must be a positive integer" >&2
    exit 2
fi
if [[ ! "$HEAVY_BYTES" =~ ^[1-9][0-9]*$ ]]; then
    echo "TERLAN_SELF_HOST_HEAVY_BYTES must be a positive integer" >&2
    exit 2
fi
if [[ ! "$TERLAN_VM_MAX_NATIVE_RESUMES" =~ ^[1-9][0-9]*$ ]] \
    || (( TERLAN_VM_MAX_NATIVE_RESUMES > 16777216 )); then
    echo "TERLAN_SELF_HOST_NATIVE_RESUMES must be between 1 and 16777216" >&2
    exit 2
fi
if [[ ! "$TERLAN_VM_MANAGED_SOFT_HEAP_BYTES" =~ ^[1-9][0-9]*$ ]] \
    || [[ ! "$TERLAN_VM_MANAGED_HARD_HEAP_BYTES" =~ ^[1-9][0-9]*$ ]] \
    || (( TERLAN_VM_MANAGED_SOFT_HEAP_BYTES > TERLAN_VM_MANAGED_HARD_HEAP_BYTES )); then
    echo "self-host managed heap limits must be positive and soft must not exceed hard" >&2
    exit 2
fi
if [[ "$ADOPT_CURRENT_ARTIFACTS" != 0 && "$ADOPT_CURRENT_ARTIFACTS" != 1 ]]; then
    echo "TERLAN_SELF_HOST_ADOPT_CURRENT_ARTIFACTS must be 0 or 1" >&2
    exit 2
fi

mkdir -p "$OUTPUT"
mkdir -p "$OUTPUT/interfaces" "$OUTPUT/modules" "$OUTPUT/diagnostics"
mkdir -p "$CACHE/interfaces" "$CACHE/modules"
rm -f "$OUTPUT/complete.marker"

UNITS_TEMP="$OUTPUT/units.tsv.tmp.$$"
INTERFACES_TEMP="$OUTPUT/interfaces.manifest.tmp.$$"
ARTIFACTS_TEMP="$OUTPUT/artifacts.manifest.tmp.$$"
trap 'rm -f "$UNITS_TEMP" "$INTERFACES_TEMP" "$ARTIFACTS_TEMP"' EXIT

prepare_stage_manifests

INTERFACE_ARGUMENTS="$OUTPUT/interface.arguments"
: > "$INTERFACE_ARGUMENTS"
INTERFACES_CHANGED=0
declare -A PREVIOUS_INTERFACE_DIGEST=()
declare -A PREVIOUS_INTERFACE_MTIME=()
while IFS=$'\t' read -r unit source; do
    interface="$OUTPUT/interfaces/$unit.interface"
    key=$(cache_key "interface:$INTERFACE_CACHE_EPOCH:$(source_digest "$source")")
    cache_interface="$CACHE/interfaces/$key.interface"
    key_file="$interface.cache-key"
    if [[ -s "$interface" ]] \
        && grep -q $'^interface\tterlan.self-host.interface-catalog/v7\t' "$interface"; then
        PREVIOUS_INTERFACE_DIGEST["$unit"]=$(semantic_interface_digest "$interface")
        PREVIOUS_INTERFACE_MTIME["$unit"]=$(stat -c %Y "$interface")
    fi
    if [[ "$ADOPT_CURRENT_ARTIFACTS" == 1 ]] \
        && [[ -s "$interface" ]] \
        && (( $(stat -c %Y "$source") <= $(stat -c %Y "$interface") )) \
        && grep -q $'^interface\tterlan.self-host.interface-catalog/v7\t' "$interface"; then
        printf '%s\n' "$key" > "$key_file"
    fi
    if [[ "$REFRESH_INTERFACES" == 1 ]]; then
        rm -f "$interface" "$key_file" "$cache_interface"
    fi
    if [[ -s "$interface" ]] \
        && { [[ ! -s "$key_file" ]] || ! grep -qxF "$key" "$key_file"; }; then
        rm -f "$interface" "$key_file"
    fi
    if [[ ! -s "$interface" && -s "$cache_interface" ]]; then
        cp --reflink=auto "$cache_interface" "$interface"
        printf '%s\n' "$key" > "$key_file"
    fi
    if [[ -s "$interface" ]] \
        && [[ -s "$key_file" ]] && grep -qxF "$key" "$key_file" \
        && grep -q $'^interface\tterlan.self-host.interface-catalog/v7\t' "$interface"; then
        [[ -s "$cache_interface" ]] || publish_cache_file "$interface" "$cache_interface"
        continue
    fi
    INTERFACES_CHANGED=1
    rm -f "$interface" "$key_file"
    printf '%s\n%s\n%s\n' "$unit" "$source" "$interface" >> "$INTERFACE_ARGUMENTS"
done < "$OUTPUT/units.tsv"

if [[ -s "$INTERFACE_ARGUMENTS" ]]; then
    interface_command=(xargs -r -P "$JOBS" -d '\n' -n "$((BATCH_UNITS * 3))" bash -c '
        image=$1
        shift
        arguments=("$@")
        command=()
        for ((index = 0; index < ${#arguments[@]}; index += 3)); do
            command+=("${arguments[index + 1]}" "${arguments[index + 2]}")
        done
        "$image" interface-units "${command[@]}" || exit 255
        for ((index = 0; index < ${#arguments[@]}; index += 3)); do
            [[ -s ${arguments[index + 2]} ]] || exit 255
        done
    ' _ "$IMAGE")
    if ! "${interface_command[@]}" < "$INTERFACE_ARGUMENTS"; then
        echo "parallel interface compilation failed" >&2
        exit 1
    fi
fi

while IFS=$'\t' read -r unit _source; do
    interface="$OUTPUT/interfaces/$unit.interface"
    if [[ -n ${PREVIOUS_INTERFACE_DIGEST[$unit]+present} ]] \
        && [[ -s "$interface" ]] \
        && [[ $(semantic_interface_digest "$interface") == "${PREVIOUS_INTERFACE_DIGEST[$unit]}" ]]; then
        touch -d "@${PREVIOUS_INTERFACE_MTIME[$unit]}" "$interface"
    fi
done < "$OUTPUT/units.tsv"

while IFS=$'\t' read -r unit source; do
    interface="$OUTPUT/interfaces/$unit.interface"
    key=$(cache_key "interface:$INTERFACE_CACHE_EPOCH:$(source_digest "$source")")
    key_file="$interface.cache-key"
    if [[ -s "$interface" ]]; then
        printf '%s\n' "$key" > "$key_file"
        cache_interface="$CACHE/interfaces/$key.interface"
        [[ -s "$cache_interface" ]] || publish_cache_file "$interface" "$cache_interface"
    fi
done < "$OUTPUT/units.tsv"

while IFS=$'\t' read -r unit _source; do
    test -s "$OUTPUT/interfaces/$unit.interface"
done < "$OUTPUT/units.tsv"

declare -A INTERFACE_DIGEST_BY_MODULE=()
declare -A INTERFACE_MTIME_BY_MODULE=()
while IFS= read -r interface; do
    IFS=$'\t' read -r kind schema module _ < "$interface"
    if [[ "$kind" == interface && -n "$module" ]]; then
        INTERFACE_DIGEST_BY_MODULE["$module"]=$(semantic_interface_digest "$interface")
        INTERFACE_MTIME_BY_MODULE["$module"]=$(stat -c %Y "$interface")
    fi
done < "$OUTPUT/interfaces.manifest"

if [[ "$INTERFACE_ONLY" == 1 ]]; then
    expected=$(awk 'END { print NR + 0 }' "$OUTPUT/units.tsv")
    interfaces=$(find "$OUTPUT/interfaces" -maxdepth 1 -type f -name '*.interface' -size +0c | wc -l)
    printf 'expected=%s interfaces=%s\n' "$expected" "$interfaces"
    exit 0
fi

BACKEND_ARGUMENTS="$OUTPUT/backend.arguments"
: > "$BACKEND_ARGUMENTS.light"
: > "$BACKEND_ARGUMENTS.heavy"
while IFS=$'\t' read -r unit source; do
    artifact="$OUTPUT/modules/$unit.abi1.json"
    diagnostics="$OUTPUT/diagnostics/$unit.txt"
    key=$(backend_key "$source")
    cache_artifact="$CACHE/modules/$key.abi1.json"
    key_file="$artifact.cache-key"
    if [[ "$ADOPT_CURRENT_ARTIFACTS" == 1 ]] \
        && [[ -s "$artifact" && ! -s "$diagnostics" ]] \
        && artifact_is_current "$artifact" "$source"; then
        printf '%s\n' "$key" > "$key_file"
    fi
    if [[ ! -s "$artifact" && -s "$cache_artifact" ]]; then
        cp --reflink=auto "$cache_artifact" "$artifact"
        : > "$diagnostics"
        printf '%s\n' "$key" > "$key_file"
    fi
    if [[ -s "$artifact" && ! -s "$diagnostics" ]] \
        && [[ -s "$key_file" ]] && grep -qxF "$key" "$key_file"; then
        continue
    fi
    rm -f "$artifact" "$key_file"
    : > "$diagnostics"
    arguments="$BACKEND_ARGUMENTS.light"
    if (( $(wc -c < "$source") >= HEAVY_BYTES )) \
        || [[ $(basename "$source") =~ ^(CanonicalLexer|Delimited|Evidence|ProjectedExpressionParser|ProjectedLocalSemantic|ProjectedParser)[.]terl$ ]]; then
        arguments="$BACKEND_ARGUMENTS.heavy"
    fi
    printf '%s\n%s\n%s\n%s\n' "$unit" "$source" "$artifact" "$diagnostics" >> "$arguments"
done < "$OUTPUT/units.tsv"

backend_pids=()
if [[ -s "$BACKEND_ARGUMENTS.light" ]]; then
    light_jobs=$((JOBS - HEAVY_JOBS))
    (( light_jobs > 0 )) || light_jobs=1
    run_backend_arguments \
        "$BACKEND_ARGUMENTS.light" \
        "$light_jobs" \
        "$BATCH_UNITS" \
        "$light_jobs" \
        process &
    backend_pids+=("$!")
fi
if [[ -s "$BACKEND_ARGUMENTS.heavy" ]]; then
    # Each OS process shares one parsed interface catalog across a small actor
    # batch. Outer parallelism supplies real multicore execution; the batch
    # still amortizes catalog construction without serializing every unit.
    run_backend_arguments \
        "$BACKEND_ARGUMENTS.heavy" \
        1 \
        "$HEAVY_BATCH_UNITS" \
        "$HEAVY_JOBS" \
        actor &
    backend_pids+=("$!")
fi
monitor_backend_cache &
cache_monitor_pid=$!
backend_failed=0
for pid in "${backend_pids[@]}"; do
    wait "$pid" || backend_failed=1
done
wait "$cache_monitor_pid"
publish_ready_artifacts

if [[ "$backend_failed" -ne 0 ]]; then
    echo "parallel backend compilation failed" >&2
    exit 1
fi

while IFS=$'\t' read -r unit _source; do
    test -s "$OUTPUT/modules/$unit.abi1.json"
    test ! -s "$OUTPUT/diagnostics/$unit.txt"
done < "$OUTPUT/units.tsv"

expected=$(awk 'END { print NR + 0 }' "$OUTPUT/units.tsv")
interfaces=$(find "$OUTPUT/interfaces" -maxdepth 1 -type f -name '*.interface' -size +0c | wc -l)
artifacts=$(find "$OUTPUT/modules" -maxdepth 1 -type f -name '*.abi1.json' -size +0c | wc -l)
if [[ "$interfaces" -ne "$expected" || "$artifacts" -ne "$expected" ]]; then
    echo "bounded package count mismatch: expected=$expected interfaces=$interfaces artifacts=$artifacts" >&2
    exit 1
fi

mapfile -t ABI1_ARTIFACTS < "$OUTPUT/artifacts.manifest"
if [[ -n "${TERLAN_SELF_HOST_ABI_VALIDATOR:-}" ]]; then
    "$TERLAN_SELF_HOST_ABI_VALIDATOR" "${ABI1_ARTIFACTS[@]}"
else
    cargo run --quiet --manifest-path "$ROOT/Cargo.toml" -p terlan \
        --bin terlan-self-host-abi1 -- "${ABI1_ARTIFACTS[@]}"
fi

printf 'complete\n' > "$OUTPUT/complete.marker"
printf 'expected=%s interfaces=%s artifacts=%s\n' "$expected" "$interfaces" "$artifacts"
