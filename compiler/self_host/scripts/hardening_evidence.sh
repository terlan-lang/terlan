#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 2 ]]; then
    echo "usage: hardening_evidence.sh SOURCE_CLOSURE_MANIFEST RESOURCE_OBSERVATION" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
REFERENCE_IMAGE=${TERLAN_SELF_HOST_STAGE1_IMAGE:-$ROOT/target/bootstrap/terlc1/bin/terlan-self-host}
CANDIDATE_IMAGE=${TERLAN_SELF_HOST_STAGE2_IMAGE:-$ROOT/target/bootstrap/terlc2/bin/terlan-self-host}
SOURCE_CLOSURE=$1
RESOURCE_OBSERVATION=$2
OUTPUT="$ROOT/target/quality/self-host/evidence/phase9"

test -x "$REFERENCE_IMAGE"
test -x "$CANDIDATE_IMAGE"
test -s "$SOURCE_CLOSURE"
test -s "$RESOURCE_OBSERVATION"
mkdir -p "$OUTPUT"
WORK=$(mktemp -d "$OUTPUT/.hardening.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/reference" "$WORK/candidate"

run_hardening() {
    local image=$1
    local output=$2
    "$image" hardening-evidence \
        "$RESOURCE_OBSERVATION" \
        "$output/self-analysis-resource-bounds.evidence" \
        "$SOURCE_CLOSURE" \
        "$ROOT/compiler/self_host/phase/COMPATIBILITY_BOUNDARIES.tsv" \
        "$output/bootstrap-workarounds-removed.evidence" \
        "$SOURCE_CLOSURE" \
        "$ROOT/compiler/self_host/phase/EXCLUSIONS.tsv" \
        "$output/no-ad-hoc-exclusions.evidence" \
        "$ROOT/compiler/self_host/corpus/REGRESSION_CORPUS.tsv" \
        "$ROOT/compiler/self_host/corpus" \
        "$output/compiler-regression-corpus-complete.evidence" \
        "$ROOT/compiler/self_host/phase/TRUSTED_BASE.tsv" \
        "$output/minimal-trusted-base.evidence" \
        "$ROOT/compiler/self_host/phase/NORMAL_PATHS.tsv" \
        "$output/rust-frontend-removed-from-normal-paths.evidence"
    cp "$output/minimal-trusted-base.evidence" "$output/trusted-base-documented.evidence"
}

run_hardening "$REFERENCE_IMAGE" "$WORK/reference" &
reference_pid=$!
run_hardening "$CANDIDATE_IMAGE" "$WORK/candidate" &
candidate_pid=$!
hardening_status=0
wait "$reference_pid" || hardening_status=1
wait "$candidate_pid" || hardening_status=1
test "$hardening_status" -eq 0

artifacts=(
    self-analysis-resource-bounds.evidence \
    bootstrap-workarounds-removed.evidence \
    no-ad-hoc-exclusions.evidence \
    compiler-regression-corpus-complete.evidence \
    minimal-trusted-base.evidence \
    trusted-base-documented.evidence \
    rust-frontend-removed-from-normal-paths.evidence
)
for artifact in "${artifacts[@]}"; do
    test -s "$WORK/reference/$artifact"
    test -s "$WORK/candidate/$artifact"
    cmp "$WORK/reference/$artifact" "$WORK/candidate/$artifact"
done

for artifact in "${artifacts[@]}"; do
    reference="$OUTPUT/reference/$artifact"
    candidate="$OUTPUT/candidate/$artifact"
    current="$OUTPUT/$artifact"
    reference_tmp="$reference.tmp.$$"
    candidate_tmp="$candidate.tmp.$$"
    current_tmp="$current.tmp.$$"
    mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
    cp "$WORK/reference/$artifact" "$reference_tmp"
    cp "$WORK/candidate/$artifact" "$candidate_tmp"
    cp "$WORK/candidate/$artifact" "$current_tmp"
    mv "$reference_tmp" "$reference"
    mv "$candidate_tmp" "$candidate"
    mv "$current_tmp" "$current"
done
