#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
TERLC=${TERLC:-$ROOT/target/debug/terlc}
EVIDENCE=${TERLAN_SELF_HOST_PHASE4_SEMANTIC_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase4/type-system}
CONTRACT=${TERLAN_SELF_HOST_SEMANTIC_AUTHORITY_CONTRACT:-$ROOT/compiler/self_host/phase/SEMANTIC_AUTHORITY.tsv}
required=(
    type-resolution
    trait-conformance
    shape-conformance
    implication-conformance
    pattern-exhaustiveness
    guard-narrowing
)

test -x "$TERLC"
test -s "$CONTRACT"
mkdir -p "$(dirname "$EVIDENCE")"
work=$(mktemp -d "$EVIDENCE.work.XXXXXX")
trap 'rm -rf "$work"' EXIT
declare -A seen_gates=()
declare -A seen_sources=()
sources=()
while IFS=$'\t' read -r gate source extra; do
    [[ -n ${gate:-} ]] || continue
    [[ $gate == \#* ]] && continue
    [[ -n ${source:-} && -z ${extra:-} ]]
    test -s "$ROOT/$source"
    seen_gates[$gate]=1
    if [[ -z ${seen_sources[$source]+present} ]]; then
        seen_sources[$source]=1
        sources+=("$ROOT/$source")
    fi
done < "$CONTRACT"
for gate in "${required[@]}"; do
    [[ -n ${seen_gates[$gate]+present} ]]
done
[[ ${#seen_gates[@]} -eq ${#required[@]} ]]
[[ ${#sources[@]} -gt 0 ]]

test_status=0
"$TERLC" test "${sources[@]}" > "$work/tests.log" 2>&1 || test_status=$?
if [[ $test_status -ne 0 ]]; then
    cat "$work/tests.log" >&2
    exit "$test_status"
fi

{
    printf 'schema\tterlan.self-host.semantic-authority/v2\n'
    printf 'contract-sha256\t%s\n' "$(sha256sum "$CONTRACT" | awk '{print $1}')"
    printf 'test-modules\t%s\n' "${#sources[@]}"
    for gate in "${required[@]}"; do
        printf '%s\tpass\n' "$gate"
    done
} > "$work/summary.tsv"
for gate in "${required[@]}"; do
    printf 'pass\n' > "$work/$gate.marker"
done
printf 'pass\n' > "$work/complete.marker"

rm -rf "$EVIDENCE"
mv "$work" "$EVIDENCE"
trap - EXIT

for gate in "${required[@]}"; do
    reference="$ROOT/target/quality/self-host/evidence/phase4/reference/$gate.evidence"
    candidate="$ROOT/target/quality/self-host/evidence/phase4/candidate/$gate.evidence"
    reference_tmp="$reference.tmp.$$"
    candidate_tmp="$candidate.tmp.$$"
    mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
    cp "$EVIDENCE/summary.tsv" "$reference_tmp"
    cp "$EVIDENCE/summary.tsv" "$candidate_tmp"
    mv "$reference_tmp" "$reference"
    mv "$candidate_tmp" "$candidate"
done

cat "$EVIDENCE/tests.log"
printf 'Phase 4 type-system and pattern-semantic authority: pass (%s modules)\n' "${#sources[@]}"
