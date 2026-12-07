#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
STAGE1=${TERLAN_SELF_HOST_STAGE1:-$ROOT/target/bootstrap/terlc1}
STAGE2=${TERLAN_SELF_HOST_STAGE2:-$ROOT/target/bootstrap/terlc2}
CONTRACT=${TERLAN_SELF_HOST_BACKEND_LANGUAGE_CONTRACT:-$ROOT/compiler/self_host/phase/BACKEND_LANGUAGE_COMPLETENESS.tsv}
ADMIT=${TERLAN_SELF_HOST_ABI1_ADMIT:-$ROOT/target/debug/terlan-self-host-abi1}
REFERENCE=${TERLAN_SELF_HOST_BACKEND_LANGUAGE_REFERENCE:-$ROOT/target/quality/self-host/evidence/phase6/reference/backend-language-complete.evidence}
CANDIDATE=${TERLAN_SELF_HOST_BACKEND_LANGUAGE_CANDIDATE:-$ROOT/target/quality/self-host/evidence/phase6/candidate/backend-language-complete.evidence}
MARKER=${TERLAN_SELF_HOST_BACKEND_LANGUAGE_MARKER:-$ROOT/target/quality/self-host/evidence/phase6/backend-language-complete.marker}
DETAIL=${TERLAN_SELF_HOST_BACKEND_LANGUAGE_DETAIL:-$ROOT/target/quality/self-host/evidence/phase9/backend-language-completeness}

required=(
    control-flow
    nested-control-flow
    function-clauses
    argument-destructuring
    guards
    structural-fields
    nominal-records
    lists
    maps
    arrays
    binary-values
    closures
    imported-calls
    receiver-methods
    binding-patterns
    try-regions
    native-operations
    pattern-decision-trees
    idiomatic-map-indexes
    idiomatic-type-constraint-indexes
)

test -s "$CONTRACT"
test -s "$STAGE1/package/units.tsv"
test -s "$STAGE2/package/units.tsv"
test -x "$ADMIT"
rm -f "$MARKER"

work=$(mktemp -d "${TMPDIR:-/tmp}/terlan-backend-language.XXXXXX")
trap 'rm -rf "$work"' EXIT
: > "$work/features.stage1.tsv"
: > "$work/features.stage2.tsv"
declare -A seen=()
declare -A admitted=()
declare -A stage1_units=()
declare -A stage2_units=()
declare -A artifact_digests=()
artifacts=()

while IFS=$'\t' read -r unit source; do
    [[ -n $unit && -n $source ]]
    [[ -z ${stage1_units[$source]+present} ]]
    stage1_units[$source]=$unit
done < "$STAGE1/package/units.tsv"
while IFS=$'\t' read -r unit source; do
    [[ -n $unit && -n $source ]]
    [[ -z ${stage2_units[$source]+present} ]]
    stage2_units[$source]=$unit
done < "$STAGE2/package/units.tsv"

while IFS=$'\t' read -r feature source extra; do
    [[ -n ${feature:-} ]] || continue
    [[ $feature == \#* ]] && continue
    [[ -n ${source:-} && -z ${extra:-} ]]
    [[ -z ${seen[$feature]+present} ]]
    seen[$feature]=1

    unit1=${stage1_units[$source]:-}
    unit2=${stage2_units[$source]:-}
    [[ -n $unit1 && $unit1 == "$unit2" ]]

    interface1="$STAGE1/package/interfaces/$unit1.interface"
    interface2="$STAGE2/package/interfaces/$unit2.interface"
    artifact1="$STAGE1/package/modules/$unit1.abi1.json"
    artifact2="$STAGE2/package/modules/$unit2.abi1.json"
    diagnostics1="$STAGE1/package/diagnostics/$unit1.txt"
    diagnostics2="$STAGE2/package/diagnostics/$unit2.txt"
    test -s "$interface1"
    test -s "$interface2"
    test -s "$artifact1"
    test -s "$artifact2"
    test ! -s "$diagnostics1"
    test ! -s "$diagnostics2"
    cmp "$interface1" "$interface2"
    cmp "$artifact1" "$artifact2"
    cmp "$diagnostics1" "$diagnostics2"

    if [[ -z ${admitted[$artifact1]+present} ]]; then
        admitted[$artifact1]=1
        artifacts+=("$artifact1")
    fi
    digest=${artifact_digests[$artifact1]:-}
    if [[ -z $digest ]]; then
        digest=$(sha256sum "$artifact1" | awk '{print $1}')
        artifact_digests[$artifact1]=$digest
    fi
    printf '%s\t%s\t%s\t%s\n' \
        "$feature" "$unit1" "$source" "$digest" \
        >> "$work/features.stage1.tsv"
    printf '%s\t%s\t%s\t%s\n' \
        "$feature" "$unit2" "$source" "$digest" \
        >> "$work/features.stage2.tsv"
done < "$CONTRACT"

for feature in "${required[@]}"; do
    [[ -n ${seen[$feature]+present} ]]
done
[[ ${#seen[@]} -eq ${#required[@]} ]]
[[ ${#artifacts[@]} -gt 0 ]]

"$ADMIT" "${artifacts[@]}"
contract_identity=$(sha256sum "$CONTRACT" | awk '{print $1}')
write_language_evidence() {
    local features=$1
    local output=$2
    {
        printf 'schema\tterlan.self-host.backend-language-completeness/v1\n'
        printf 'contract-sha256\t%s\n' "$contract_identity"
        printf 'feature-count\t%s\n' "${#required[@]}"
        cat "$features"
    } > "$output"
}

write_subset_evidence() {
    local schema=$1
    local features=$2
    local output=$3
    shift 3
    local feature unit source digest count=0
    declare -A included=()
    for feature in "$@"; do included[$feature]=1; done
    printf 'schema\t%s\n' "$schema" > "$output"
    while IFS=$'\t' read -r feature unit source digest; do
        if [[ -n ${included[$feature]+present} ]]; then
            printf '%s\t%s\t%s\t%s\n' "$feature" "$unit" "$source" "$digest" >> "$output"
            count=$((count + 1))
        fi
    done < "$features"
    test "$count" -eq "$#"
}

write_language_evidence "$work/features.stage1.tsv" "$work/evidence.stage1.tsv"
write_language_evidence "$work/features.stage2.tsv" "$work/evidence.stage2.tsv"
cmp "$work/evidence.stage1.tsv" "$work/evidence.stage2.tsv"

for stage in stage1 stage2; do
    features="$work/features.$stage.tsv"
    write_subset_evidence \
        terlan.self-host.nested-control-flow-complete/v1 \
        "$features" "$work/nested-control-flow-complete.$stage.evidence" \
        nested-control-flow
    write_subset_evidence \
        terlan.self-host.complete-pattern-surface/v1 \
        "$features" "$work/complete-pattern-surface.$stage.evidence" \
        function-clauses argument-destructuring guards structural-fields nominal-records lists binding-patterns pattern-decision-trees
    write_subset_evidence \
        terlan.self-host.pattern-decision-tree-complete/v1 \
        "$features" "$work/pattern-decision-tree-complete.$stage.evidence" \
        pattern-decision-trees
    write_subset_evidence \
        terlan.self-host.idiomatic-source-restored/v1 \
        "$features" "$work/idiomatic-source-restored.$stage.evidence" \
        idiomatic-map-indexes idiomatic-type-constraint-indexes
done

for authority in \
    nested-control-flow-complete \
    complete-pattern-surface \
    pattern-decision-tree-complete \
    idiomatic-source-restored; do
    cmp "$work/$authority.stage1.evidence" "$work/$authority.stage2.evidence"
done

mkdir -p "$(dirname "$REFERENCE")" "$(dirname "$CANDIDATE")" "$(dirname "$MARKER")" "$(dirname "$DETAIL")"
reference_tmp="$REFERENCE.tmp.$$"
candidate_tmp="$CANDIDATE.tmp.$$"
cp "$work/evidence.stage1.tsv" "$reference_tmp"
cp "$work/evidence.stage2.tsv" "$candidate_tmp"
mv "$reference_tmp" "$REFERENCE"
mv "$candidate_tmp" "$CANDIDATE"
cmp "$REFERENCE" "$CANDIDATE"

detail_work=$(mktemp -d "$DETAIL.work.XXXXXX")
cp "$work/evidence.stage2.tsv" "$detail_work/summary.tsv"
printf 'pass\n' > "$detail_work/complete.marker"
rm -rf "$DETAIL"
mv "$detail_work" "$DETAIL"
printf 'complete\n' > "$MARKER"

publish_phase9_pair() {
    local authority=$1
    local reference="$ROOT/target/quality/self-host/evidence/phase9/reference/$authority.evidence"
    local candidate="$ROOT/target/quality/self-host/evidence/phase9/candidate/$authority.evidence"
    local reference_tmp="$reference.tmp.$$"
    local candidate_tmp="$candidate.tmp.$$"
    mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
    cp "$work/$authority.stage1.evidence" "$reference_tmp"
    cp "$work/$authority.stage2.evidence" "$candidate_tmp"
    mv "$reference_tmp" "$reference"
    mv "$candidate_tmp" "$candidate"
}

publish_phase9_pair nested-control-flow-complete
publish_phase9_pair complete-pattern-surface
publish_phase9_pair pattern-decision-tree-complete
publish_phase9_pair idiomatic-source-restored
trap - EXIT
rm -rf "$work"
printf 'Self-host backend language completeness: %s constructs\n' "${#required[@]}"
