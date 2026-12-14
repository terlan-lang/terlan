#!/usr/bin/env bash
set -euo pipefail

# All worker output belongs to the owner until it reaps the last child.
transaction=$1
UNIT_CACHE=$2
if grep -qxF "$compiler_identity" "$PREVIOUS_CACHE/current-compiler.sha256" 2>/dev/null; then
    cp -a --reflink=auto "$PREVIOUS_CACHE/." "$UNIT_CACHE/"
fi
printf '%s\n' "$compiler_identity" > "$UNIT_CACHE/current-compiler.sha256"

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

package="$transaction/package"
if [[ -n $PREBUILT_PACKAGE ]]; then
    grep -qx 'complete' "$PREBUILT_PACKAGE/complete.marker"
    mkdir -p "$package"
    cp -a --reflink=auto "$PREBUILT_PACKAGE/." "$package/"
else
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

# Record final paths while the image is still private.
find "$package/interfaces" -maxdepth 1 -type f -name '*.interface' -printf '%f\n' \
    | LC_ALL=C sort | while IFS= read -r leaf; do
        printf '%s/package/interfaces/%s\n' "$OUTPUT" "$leaf"
    done > "$package/interfaces.manifest"
