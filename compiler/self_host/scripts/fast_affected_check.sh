#!/usr/bin/env bash
set -euo pipefail

if [[ $# -eq 0 ]]; then
    echo "usage: fast_affected_check.sh SOURCE.terl [SOURCE.terl ...]" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"
IMAGE=${TERLAN_SELF_HOST_IMAGE:-$ROOT/target/quality/self-host/bin/terlan-self-host}
PACKAGE=${TERLAN_SELF_HOST_PACKAGE:-$ROOT/target/quality/self-host/package}
SOURCES="$PACKAGE/sources.manifest"
INTERFACES="$PACKAGE/interfaces.manifest"
OUTPUT="$ROOT/target/quality/self-host/fast-check/current"
JOBS=$(self_host_worker_limit "${TERLAN_SELF_HOST_JOBS:-8}")
NATIVE_RESUMES=${TERLAN_SELF_HOST_NATIVE_RESUMES:-16777216}

[[ -x $IMAGE ]] || { echo "current self-host image is missing: $IMAGE" >&2; exit 2; }
work=$(mktemp -d "$ROOT/target/quality/self-host/.fast-check.XXXXXX")
trap 'rm -rf "$work"' EXIT
changed="$work/changed.manifest"
affected="$work/affected.manifest"
compile="$work/compile.manifest"
: > "$changed"
for source in "$@"; do
    [[ $source == /* ]] || source="$ROOT/$source"
    [[ -f $source ]] || { echo "changed source is missing: $source" >&2; exit 2; }
    realpath --relative-to="$ROOT" "$source" >> "$changed"
done

image_artifact="$IMAGE"
image_root=$(CDPATH= cd -- "$(dirname "$IMAGE")/.." 2>/dev/null && pwd || true)
if [[ -n $image_root && -s $image_root/image/terlan-self-host.tvm ]]; then
    image_artifact="$image_root/image/terlan-self-host.tvm"
fi
preflight_key=$(
    {
        sha256sum "$image_artifact" "${BASH_SOURCE[0]}"
        while IFS= read -r source; do
            [[ -n $source ]] || continue
            [[ $source == /* ]] || source="$ROOT/$source"
            if [[ -f $source ]]; then sha256sum "$source"; else printf 'missing\t%s\n' "$source"; fi
        done < "$SOURCES"
        while IFS= read -r source; do
            [[ -n $source ]] || continue
            [[ $source == /* ]] || source="$ROOT/$source"
            sha256sum "$source"
        done < "$changed"
    } | sha256sum | awk '{print $1}'
)
if [[ -s $OUTPUT/.preflight-key ]] \
    && grep -qxF "$preflight_key" "$OUTPUT/.preflight-key" \
    && grep -qx 'pass' "$OUTPUT/complete.marker"; then
    affected_count=$(awk 'NF { count += 1 } END { print count + 0 }' "$OUTPUT/affected.manifest")
    printf 'Fast self-host check already passed: changed=%s affected=%s\n' "$#" "$affected_count"
    exit 0
fi

"$ROOT/compiler/self_host/scripts/source_closure.sh" "$SOURCES"

"$IMAGE" affected-closure "$SOURCES" "$changed" "$affected"
cat "$changed" "$affected" | awk 'NF && !seen[$0]++' > "$compile"
[[ -s $compile ]] || { echo "affected source closure is empty" >&2; exit 1; }

TERLAN_SELF_HOST_INTERFACE_ONLY=1 \
TERLAN_SELF_HOST_INTERFACE_CACHE_EPOCH=current-v7 \
TERLAN_SELF_HOST_JOBS="$JOBS" \
    "$ROOT/compiler/self_host/scripts/bounded_package_stage.sh" \
        "$IMAGE" "$SOURCES" "$PACKAGE"

input_key=$(
    {
        sha256sum "$image_artifact" "${BASH_SOURCE[0]}"
        while IFS= read -r source; do
            [[ -n $source ]] || continue
            [[ $source == /* ]] || source="$ROOT/$source"
            sha256sum "$source"
        done < "$compile"
        while IFS= read -r interface; do
            [[ -n $interface ]] && sha256sum "$interface"
        done < "$INTERFACES"
    } | sha256sum | awk '{print $1}'
)
affected_count=$(awk 'NF { count += 1 } END { print count + 0 }' "$compile")
if [[ -s $OUTPUT/.input-key ]] \
    && grep -qxF "$input_key" "$OUTPUT/.input-key" \
    && grep -qx 'pass' "$OUTPUT/complete.marker"; then
    printf 'Fast self-host check already passed: changed=%s affected=%s\n' "$#" "$affected_count"
    exit 0
fi

mkdir -p "$work/artifacts" "$work/diagnostics"
arguments=()
index=0
while IFS= read -r source; do
    [[ -n $source ]] || continue
    [[ $source == /* ]] || source="$ROOT/$source"
    identity=$(printf '%06d' "$index")
    arguments+=(
        "$identity"
        "$source"
        "$work/artifacts/$identity.abi1.json"
        "$work/diagnostics/$identity.txt"
    )
    index=$((index + 1))
done < "$compile"
(( index > 0 )) || { echo "affected source closure contains no units" >&2; exit 1; }

TERLAN_VM_MAX_NATIVE_RESUMES="$NATIVE_RESUMES" \
    "$IMAGE" parallel-backend-units "$IMAGE" "$INTERFACES" "$JOBS" "${arguments[@]}" || true

failed=0
for ((unit = 0; unit < index; unit += 1)); do
    identity=$(printf '%06d' "$unit")
    if [[ ! -s $work/artifacts/$identity.abi1.json || -s $work/diagnostics/$identity.txt ]]; then
        failed=1
        printf 'affected unit failed: %s\n' "$(sed -n "$((unit + 1))p" "$compile")" >&2
        cat "$work/diagnostics/$identity.txt" >&2
    fi
done
(( failed == 0 )) || exit 1

mkdir -p "$(dirname "$OUTPUT")"
rm -rf "$OUTPUT"
mkdir -p "$OUTPUT"
cp "$changed" "$OUTPUT/changed.manifest"
cp "$compile" "$OUTPUT/affected.manifest"
cp -a "$work/artifacts" "$OUTPUT/artifacts"
cp -a "$work/diagnostics" "$OUTPUT/diagnostics"
printf '%s\n' "$input_key" > "$OUTPUT/.input-key"
printf '%s\n' "$preflight_key" > "$OUTPUT/.preflight-key"
printf 'pass\n' > "$OUTPUT/complete.marker"
printf 'Fast self-host check passed: changed=%s affected=%s\n' "$#" "$index"
