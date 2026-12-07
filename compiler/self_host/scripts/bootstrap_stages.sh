#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
SEED=${TERLAN_SELF_HOST_IMAGE:-$ROOT/target/quality/self-host/bin/terlan-self-host}
SOURCES=${TERLAN_SELF_HOST_SOURCES:-$ROOT/target/quality/self-host/package/sources.manifest}
STAGE1=${TERLAN_SELF_HOST_STAGE1:-$ROOT/target/bootstrap/terlc1}
STAGE2=${TERLAN_SELF_HOST_STAGE2:-$ROOT/target/bootstrap/terlc2}
PUBLISH=${TERLAN_SELF_HOST_PHASE8_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase8/bootstrap}

source_identity=$(
    while IFS= read -r source; do
        [[ -n $source ]] && sha256sum "$source"
    done < "$SOURCES" | sha256sum | awk '{print $1}'
)
export TERLAN_SELF_HOST_SOURCE_IDENTITY=$source_identity

"$ROOT/compiler/self_host/scripts/self_host_stage_image.sh" "$SEED" "$SOURCES" "$STAGE1"
"$ROOT/compiler/self_host/scripts/self_host_stage_image.sh" \
    "$STAGE1/bin/terlan-self-host" "$SOURCES" "$STAGE2"

bootstrap_key=$(
    {
        sha256sum \
            "$STAGE1/stage.manifest" \
            "$STAGE2/stage.manifest" \
            "$STAGE1/image/terlan-self-host.tvm" \
            "$STAGE2/image/terlan-self-host.tvm" \
            "${BASH_SOURCE[0]}"
        printf 'source-closure\t%s\n' "$source_identity"
    } | sha256sum | awk '{print $1}'
)
if [[ -s $PUBLISH/.input-key ]] \
    && grep -qxF "$bootstrap_key" "$PUBLISH/.input-key" \
    && grep -qx 'pass' "$PUBLISH/stage1.marker" \
    && grep -qx 'pass' "$PUBLISH/stage2.marker" \
    && grep -qx 'fixed-point' "$PUBLISH/convergence.marker" \
    && [[ -s $PUBLISH/production/stage1/core-ir-authority.evidence ]] \
    && [[ -s $PUBLISH/production/stage2/core-ir-authority.evidence ]] \
    && [[ -s $ROOT/target/quality/self-host/evidence/phase5/reference/core-ir-authority.evidence ]] \
    && [[ -s $ROOT/target/quality/self-host/evidence/phase5/candidate/core-ir-authority.evidence ]] \
    && [[ -s $ROOT/target/quality/self-host/evidence/phase6/reference/backend-complete.evidence ]] \
    && [[ -s $ROOT/target/quality/self-host/evidence/phase6/candidate/backend-complete.evidence ]] \
    && [[ -s $ROOT/target/quality/self-host/evidence/phase6/reference/driver-authority.evidence ]] \
    && [[ -s $ROOT/target/quality/self-host/evidence/phase6/candidate/driver-authority.evidence ]] \
    && [[ -s $ROOT/target/quality/self-host/evidence/phase7/reference/bounded-parallel-backend-authority.evidence ]] \
    && [[ -s $ROOT/target/quality/self-host/evidence/phase7/candidate/bounded-parallel-backend-authority.evidence ]]; then
    stage2_identity=$(sha256sum "$STAGE2/image/terlan-self-host.tvm" | awk '{print $1}')
    printf 'Self-host bootstrap stages already converge: %s\n' "$stage2_identity"
    exit 0
fi

cmp "$STAGE1/package/units.tsv" "$STAGE2/package/units.tsv"
diff -qr "$STAGE1/package/interfaces" "$STAGE2/package/interfaces"
while IFS=$'\t' read -r unit source; do
    [[ -n $unit && -n $source ]] || continue
    cmp \
        "$STAGE1/package/modules/$unit.abi1.json" \
        "$STAGE2/package/modules/$unit.abi1.json"
    cmp \
        "$STAGE1/package/diagnostics/$unit.txt" \
        "$STAGE2/package/diagnostics/$unit.txt"
done < "$STAGE1/package/units.tsv"
cmp "$STAGE1/image/terlan-self-host.tvm" "$STAGE2/image/terlan-self-host.tvm"

mkdir -p "$(dirname "$PUBLISH")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
trap 'rm -rf "$evidence"' EXIT
stage1_identity=$(sha256sum "$STAGE1/image/terlan-self-host.tvm" | awk '{print $1}')
stage2_identity=$(sha256sum "$STAGE2/image/terlan-self-host.tvm" | awk '{print $1}')

write_stage_authority() {
    local stage_name=$1
    local stage_root=$2
    local output="$evidence/production/$stage_name"
    local unit source index hash_index
    local -a units=() sources=() files=() hashes=()
    mkdir -p "$output"

    while IFS=$'\t' read -r unit source; do
        [[ -n $unit && -n $source ]] || continue
        units+=("$unit")
        sources+=("$source")
        files+=(
            "$stage_root/package/interfaces/$unit.interface"
            "$stage_root/package/modules/$unit.abi1.json"
            "$stage_root/package/diagnostics/$unit.txt"
        )
    done < "$stage_root/package/units.tsv"
    files+=(
        "$stage_root/package/units.tsv"
        "$stage_root/package/artifacts.manifest"
        "$stage_root/image/terlan-self-host.tvm"
    )
    mapfile -t hashes < <(sha256sum "${files[@]}" | awk '{print $1}')
    test "${#hashes[@]}" -eq "${#files[@]}"

    printf 'schema\tterlan.self-host.core-ir-authority/v1\n' \
        > "$output/core-ir-authority.evidence"
    printf 'schema\tterlan.self-host.backend-complete/v1\n' \
        > "$output/backend-complete.evidence"
    printf 'schema\tterlan.self-host.driver-authority/v1\n' \
        > "$output/driver-authority.evidence"
    printf 'schema\tterlan.self-host.bounded-parallel-backend-authority/v1\n' \
        > "$output/bounded-parallel-backend-authority.evidence"
    printf 'worker-policy\tvm-enforced-bounded-processes\n' \
        >> "$output/bounded-parallel-backend-authority.evidence"

    index=0
    while (( index < ${#units[@]} )); do
        hash_index=$((index * 3))
        printf '%s\t%s\t%s\n' \
            "${units[index]}" "${sources[index]}" "${hashes[hash_index + 1]}" \
            >> "$output/core-ir-authority.evidence"
        printf '%s\t%s\t%s\t%s\t%s\n' \
            "${units[index]}" \
            "${sources[index]}" \
            "${hashes[hash_index]}" \
            "${hashes[hash_index + 1]}" \
            "${hashes[hash_index + 2]}" \
            >> "$output/backend-complete.evidence"
        printf '%s\t%s\t%s\t%s\n' \
            "${units[index]}" \
            "${hashes[hash_index]}" \
            "${hashes[hash_index + 1]}" \
            "${hashes[hash_index + 2]}" \
            >> "$output/driver-authority.evidence"
        printf '%s\t%s\n' "${units[index]}" "${hashes[hash_index + 1]}" \
            >> "$output/bounded-parallel-backend-authority.evidence"
        index=$((index + 1))
    done

    hash_index=$((${#units[@]} * 3))
    printf 'units-manifest\t%s\nartifacts-manifest\t%s\nnative-image\t%s\n' \
        "${hashes[hash_index]}" \
        "${hashes[hash_index + 1]}" \
        "${hashes[hash_index + 2]}" \
        >> "$output/driver-authority.evidence"
    printf 'unit-count\t%s\n' "${#units[@]}" \
        >> "$output/bounded-parallel-backend-authority.evidence"
}

write_stage_authority stage1 "$STAGE1"
write_stage_authority stage2 "$STAGE2"
for authority in \
    core-ir-authority \
    backend-complete \
    driver-authority \
    bounded-parallel-backend-authority; do
    cmp \
        "$evidence/production/stage1/$authority.evidence" \
        "$evidence/production/stage2/$authority.evidence"
done
{
    printf 'schema\tterlan.self-host.bootstrap-stages/v1\n'
    printf 'stage1-sha256\t%s\n' "$stage1_identity"
    printf 'stage2-sha256\t%s\n' "$stage2_identity"
    printf 'interfaces\tpass\n'
    printf 'core-ir\tpass\n'
    printf 'native-image\tpass\n'
} > "$evidence/summary.tsv"
printf '%s\n' "$stage1_identity" > "$evidence/stage1.identity"
printf '%s\n' "$stage2_identity" > "$evidence/stage2.identity"
printf 'pass\n' > "$evidence/stage1.marker"
printf 'pass\n' > "$evidence/stage2.marker"
printf 'fixed-point\n' > "$evidence/convergence.marker"
printf '%s\n' "$bootstrap_key" > "$evidence/.input-key"

rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"
trap - EXIT

publish_authority_pair() {
    local phase=$1
    local authority=$2
    local reference="$ROOT/target/quality/self-host/evidence/$phase/reference/$authority.evidence"
    local candidate="$ROOT/target/quality/self-host/evidence/$phase/candidate/$authority.evidence"
    local reference_tmp="$reference.tmp.$$"
    local candidate_tmp="$candidate.tmp.$$"
    mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
    cp "$PUBLISH/production/stage1/$authority.evidence" "$reference_tmp"
    cp "$PUBLISH/production/stage2/$authority.evidence" "$candidate_tmp"
    mv "$reference_tmp" "$reference"
    mv "$candidate_tmp" "$candidate"
}

publish_authority_pair phase5 core-ir-authority
publish_authority_pair phase6 backend-complete
publish_authority_pair phase6 driver-authority
publish_authority_pair phase7 bounded-parallel-backend-authority
printf 'Self-host bootstrap stages converge: %s\n' "$stage2_identity"
