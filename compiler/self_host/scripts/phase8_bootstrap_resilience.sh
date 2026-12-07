#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
SEED=${TERLAN_SELF_HOST_IMAGE:-$ROOT/target/quality/self-host/bin/terlan-self-host}
SOURCES=${TERLAN_SELF_HOST_SOURCES:-$ROOT/target/quality/self-host/package/sources.manifest}
PUBLISH=${TERLAN_SELF_HOST_RESILIENCE_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase8/resilience}

test -x "$SEED"
test -s "$SOURCES"

work=$(mktemp -d "$ROOT/target/cache/terlan-self-host/bootstrap-resilience.XXXXXX")
trap 'rm -rf "$work"' EXIT
clean_stage1="$work/clean-stage1"
clean_stage2="$work/clean-stage2"
clean_evidence="$work/clean-evidence"

TERLAN_SELF_HOST_STAGE1="$clean_stage1" \
TERLAN_SELF_HOST_STAGE2="$clean_stage2" \
TERLAN_SELF_HOST_PHASE8_EVIDENCE="$clean_evidence" \
TERLAN_SELF_HOST_STAGE_CACHE="$work/clean-stage-cache" \
TERLAN_SELF_HOST_UNIT_CACHE="$work/clean-unit-cache" \
TERLAN_SELF_HOST_IMAGE="$SEED" \
TERLAN_SELF_HOST_SOURCES="$SOURCES" \
    "$ROOT/compiler/self_host/scripts/bootstrap_stages.sh"
test "$(cat "$clean_evidence/convergence.marker")" = fixed-point
test -x "$clean_stage1/bin/terlan-self-host"
test -x "$clean_stage2/bin/terlan-self-host"

recovered_stage2="$work/recovered-stage2"
mkdir -p "$recovered_stage2/bin" "$recovered_stage2/package/modules"
printf 'stale\n' > "$recovered_stage2/stage.manifest"
printf '#!/usr/bin/env sh\nexit 99\n' > "$recovered_stage2/bin/terlan-self-host"
chmod 0755 "$recovered_stage2/bin/terlan-self-host"
printf 'partial\n' > "$recovered_stage2/package/modules/partial.abi1.json"

TERLAN_SELF_HOST_STAGE_CACHE="$work/recovery-stage-cache" \
TERLAN_SELF_HOST_UNIT_CACHE="$work/clean-unit-cache" \
    "$ROOT/compiler/self_host/scripts/self_host_stage_image.sh" \
    "$clean_stage1/bin/terlan-self-host" "$SOURCES" "$recovered_stage2" > /dev/null

test -x "$recovered_stage2/bin/terlan-self-host"
test ! -e "$recovered_stage2/package/modules/partial.abi1.json"
cmp "$clean_stage2/package/units.tsv" "$recovered_stage2/package/units.tsv"
cmp "$clean_stage2/image/terlan-self-host.tvm" "$recovered_stage2/image/terlan-self-host.tvm"
while IFS=$'\t' read -r unit source; do
    test -n "$unit"
    test -n "$source"
    cmp "$clean_stage2/package/modules/$unit.abi1.json" \
        "$recovered_stage2/package/modules/$unit.abi1.json"
    cmp "$clean_stage2/package/diagnostics/$unit.txt" \
        "$recovered_stage2/package/diagnostics/$unit.txt"
    cmp "$clean_stage2/package/interfaces/$unit.interface" \
        "$recovered_stage2/package/interfaces/$unit.interface"
done < "$clean_stage2/package/units.tsv"

mkdir -p "$(dirname "$PUBLISH")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
clean_identity=$(sha256sum "$clean_stage2/image/terlan-self-host.tvm" | awk '{print $1}')
recovered_identity=$(sha256sum "$recovered_stage2/image/terlan-self-host.tvm" | awk '{print $1}')
{
    printf 'schema\tterlan.self-host.bootstrap-resilience/v1\n'
    printf 'clean-stage2-sha256\t%s\n' "$clean_identity"
    printf 'recovered-stage2-sha256\t%s\n' "$recovered_identity"
    printf 'isolated-stage-cache\tpass\n'
    printf 'isolated-unit-cache\tpass\n'
    printf 'partial-output-replacement\tpass\n'
    printf 'artifact-equivalence\tpass\n'
} > "$evidence/summary.tsv"

write_stage_authority() {
    local stage=$1
    local authority=$2
    local output=$3
    local unit source
    printf 'schema\tterlan.self-host.%s/v1\n' "$authority" > "$output"
    printf 'native-image\t%s\n' \
        "$(sha256sum "$stage/image/terlan-self-host.tvm" | awk '{print $1}')" \
        >> "$output"
    while IFS=$'\t' read -r unit source; do
        [[ -n $unit && -n $source ]] || continue
        printf '%s\t%s\t%s\t%s\n' \
            "$unit" \
            "$(sha256sum "$stage/package/interfaces/$unit.interface" | awk '{print $1}')" \
            "$(sha256sum "$stage/package/modules/$unit.abi1.json" | awk '{print $1}')" \
            "$(sha256sum "$stage/package/diagnostics/$unit.txt" | awk '{print $1}')" \
            >> "$output"
    done < "$stage/package/units.tsv"
}

write_stage_authority "$clean_stage2" recovery-bootstrap "$evidence/recovery.reference"
write_stage_authority "$recovered_stage2" recovery-bootstrap "$evidence/recovery.candidate"
cmp "$evidence/recovery.reference" "$evidence/recovery.candidate"
printf 'pass\n' > "$evidence/clean-machine.marker"
printf 'pass\n' > "$evidence/recovery.marker"
rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"
trap - EXIT

reference="$ROOT/target/quality/self-host/evidence/phase8/reference/recovery-bootstrap.evidence"
candidate="$ROOT/target/quality/self-host/evidence/phase8/candidate/recovery-bootstrap.evidence"
clean_reference="$ROOT/target/quality/self-host/evidence/phase8/reference/clean-machine-bootstrap.evidence"
clean_candidate="$ROOT/target/quality/self-host/evidence/phase8/candidate/clean-machine-bootstrap.evidence"
reference_tmp="$reference.tmp.$$"
candidate_tmp="$candidate.tmp.$$"
clean_reference_tmp="$clean_reference.tmp.$$"
clean_candidate_tmp="$clean_candidate.tmp.$$"
mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")" \
    "$(dirname "$clean_reference")" "$(dirname "$clean_candidate")"
cp "$PUBLISH/recovery.reference" "$reference_tmp"
cp "$PUBLISH/recovery.candidate" "$candidate_tmp"
write_stage_authority "$clean_stage1" clean-machine-bootstrap "$clean_reference_tmp"
write_stage_authority "$clean_stage2" clean-machine-bootstrap "$clean_candidate_tmp"
cmp "$clean_reference_tmp" "$clean_candidate_tmp"
mv "$reference_tmp" "$reference"
mv "$candidate_tmp" "$candidate"
mv "$clean_reference_tmp" "$clean_reference"
mv "$clean_candidate_tmp" "$clean_candidate"
rm -rf "$work"
printf 'Phase 8 clean-machine and recovery bootstrap resilience: pass\n'
