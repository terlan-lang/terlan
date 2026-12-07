#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
STAGE1=${TERLAN_SELF_HOST_STAGE1:-$ROOT/target/bootstrap/terlc1}
STAGE2=${TERLAN_SELF_HOST_STAGE2:-$ROOT/target/bootstrap/terlc2}
CORE_IMAGE=${TERLAN_SELF_HOST_CORE_IMAGE:-$ROOT/target/debug/terlan-self-host-core-image}
VM=${TERLAN_SELF_HOST_VM:-$ROOT/target/release/terlan-vm}
CONTRACT=${TERLAN_SELF_HOST_OPTIMIZER_CONTRACT:-$ROOT/compiler/self_host/phase/OPTIMIZER_AUTHORITY.tsv}
PUBLISH=${TERLAN_SELF_HOST_OPTIMIZER_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase5/optimizer-authority}
REFERENCE=${TERLAN_SELF_HOST_OPTIMIZER_REFERENCE:-$ROOT/target/quality/self-host/evidence/phase6/reference/target-independent-optimizer-authority.evidence}
CANDIDATE=${TERLAN_SELF_HOST_OPTIMIZER_CANDIDATE:-$ROOT/target/quality/self-host/evidence/phase6/candidate/target-independent-optimizer-authority.evidence}

test -x "$STAGE1/bin/terlan-self-host"
test -x "$STAGE2/bin/terlan-self-host"
test -x "$CORE_IMAGE"
test -x "$VM"
test -s "$CONTRACT"

work=$(mktemp -d "$ROOT/target/cache/terlan-self-host/optimizer-authority.XXXXXX")
trap 'rm -rf "$work"' EXIT
identities=()
sources=()
declare -A seen_identities=()
while IFS=$'\t' read -r identity source extra; do
    [[ -n ${identity:-} ]] || continue
    [[ $identity == \#* ]] && continue
    [[ -n ${source:-} && -z ${extra:-} ]]
    [[ -z ${seen_identities[$identity]+present} ]]
    test -s "$ROOT/$source"
    seen_identities[$identity]=1
    identities+=("$identity")
    sources+=("$ROOT/$source")
done < "$CONTRACT"
test "${#identities[@]}" -gt 0

runtime_record() {
    local image=$1
    local output=$2
    local stdout="$output.stdout"
    local stderr="$output.stderr"
    local status
    set +e
    "$VM" run "$image" --test-eval > "$stdout" 2> "$stderr"
    status=$?
    set -e
    test "$status" -eq 0
    {
        printf 'status\t%s\n' "$status"
        printf 'stdout-sha256\t%s\n' "$(sha256sum "$stdout" | awk '{print $1}')"
        printf 'stderr-sha256\t%s\n' "$(sha256sum "$stderr" | awk '{print $1}')"
    } > "$output"
    rm -f "$stdout" "$stderr"
}

produce_stage() {
    local stage_name=$1
    local stage_root=$2
    local compiler="$stage_root/bin/terlan-self-host"
    local interfaces="$stage_root/package/interfaces.manifest"
    local output="$work/$stage_name"
    local identity source unit index
    mkdir -p "$output"

    for ((index = 0; index < ${#identities[@]}; index += 1)); do
        identity=${identities[index]}
        source=${sources[index]}
        unit="$output/$identity"
        mkdir -p "$unit"

        "$compiler" optimizer-artifacts "$source" "$interfaces" "$unit"
        grep -qx complete "$unit/artifacts.complete"
        "$compiler" optimizer-cross-target \
            "$source" \
            "$interfaces" \
            x86_64-unknown-linux-gnu \
            aarch64-unknown-linux-gnu \
            "$unit"
        grep -qx complete "$unit/cross-target.marker"

        "$CORE_IMAGE" "$unit/unoptimized.tvm" "$unit/unoptimized.json"
        "$CORE_IMAGE" "$unit/optimized.tvm" "$unit/optimized-once.json"
        runtime_record "$unit/unoptimized.tvm" "$unit/runtime-before.tsv"
        runtime_record "$unit/optimized.tvm" "$unit/runtime-after.tsv"

        "$compiler" optimizer-evidence \
            "$unit" \
            "$unit/authority.evidence" \
            "$unit/authority.marker"
        grep -qx complete "$unit/authority.marker"
        rg -q '^target-independent-optimizer-authority\tpass$' "$unit/authority.evidence"

        printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
            "$identity" \
            "${source#"$ROOT/"}" \
            "$(sha256sum "$unit/authority.evidence" | awk '{print $1}')" \
            "$(sha256sum "$unit/unoptimized.json" | awk '{print $1}')" \
            "$(sha256sum "$unit/optimized-once.json" | awk '{print $1}')" \
            "$(sha256sum "$unit/cross-target-a.json" | awk '{print $1}')" \
            "$(sha256sum "$unit/runtime-after.tsv" | awk '{print $1}')" \
            > "$unit/production.tsv"
    done

    {
        printf 'schema\tterlan.self-host.optimizer-authority/v2\n'
        printf 'contract-sha256\t%s\n' "$(sha256sum "$CONTRACT" | awk '{print $1}')"
        printf 'witnesses\t%s\n' "${#identities[@]}"
        for identity in "${identities[@]}"; do
            cat "$output/$identity/production.tsv"
        done
    } > "$output/production.evidence"
}

produce_stage stage1 "$STAGE1" &
stage1_pid=$!
produce_stage stage2 "$STAGE2" &
stage2_pid=$!
stage_status=0
wait "$stage1_pid" || stage_status=1
wait "$stage2_pid" || stage_status=1
test "$stage_status" -eq 0
cmp "$work/stage1/production.evidence" "$work/stage2/production.evidence"

mkdir -p "$(dirname "$PUBLISH")" "$(dirname "$REFERENCE")" "$(dirname "$CANDIDATE")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
cp "$work/stage1/production.evidence" "$evidence/reference.evidence"
cp "$work/stage2/production.evidence" "$evidence/candidate.evidence"
printf 'pass\n' > "$evidence/complete.marker"
rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"

reference_tmp="$REFERENCE.tmp.$$"
candidate_tmp="$CANDIDATE.tmp.$$"
cp "$PUBLISH/reference.evidence" "$reference_tmp"
cp "$PUBLISH/candidate.evidence" "$candidate_tmp"
mv "$reference_tmp" "$REFERENCE"
mv "$candidate_tmp" "$CANDIDATE"
trap - EXIT
rm -rf "$work"
printf 'Self-host target-independent optimizer authority: pass\n'
