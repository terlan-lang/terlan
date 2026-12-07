#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
STAGE1=${TERLAN_SELF_HOST_STAGE1:-$ROOT/target/bootstrap/terlc1}
STAGE2=${TERLAN_SELF_HOST_STAGE2:-$ROOT/target/bootstrap/terlc2}
BUDGET=${TERLAN_SELF_HOST_PERFORMANCE_BUDGET:-$ROOT/compiler/self_host/phase/PERFORMANCE_BUDGET.toml}
PUBLISH=${TERLAN_SELF_HOST_PERFORMANCE_AUTHORITY:-$ROOT/target/quality/self-host/evidence/phase4/performance-authority}
REFERENCE=${TERLAN_SELF_HOST_PERFORMANCE_REFERENCE:-$ROOT/target/quality/self-host/evidence/phase4/reference/performance-within-budget.evidence}
CANDIDATE=${TERLAN_SELF_HOST_PERFORMANCE_CANDIDATE:-$ROOT/target/quality/self-host/evidence/phase4/candidate/performance-within-budget.evidence}

test -x "$STAGE1/bin/terlan-self-host"
test -x "$STAGE2/bin/terlan-self-host"
test -s "$BUDGET"

work=$(mktemp -d "$ROOT/target/cache/terlan-self-host/performance-authority.XXXXXX")
trap 'rm -rf "$work"' EXIT

measure_stage() {
    local stage_name=$1
    local stage_root=$2
    local output="$work/$stage_name"
    mkdir -p "$output"
    TERLAN_SELF_HOST_IMAGE="$stage_root/bin/terlan-self-host" \
    TERLAN_SELF_HOST_PERFORMANCE_ROOT="$output" \
        "$ROOT/compiler/self_host/scripts/phase4_performance.sh"
    TERLAN_SELF_HOST_IMAGE="$stage_root/bin/terlan-self-host" \
    TERLAN_SELF_HOST_PERFORMANCE_ROOT="$output" \
        "$ROOT/compiler/self_host/scripts/phase4_full_performance.sh"
    TERLAN_SELF_HOST_IMAGE="$stage_root/bin/terlan-self-host" \
    TERLAN_SELF_HOST_PERFORMANCE_ROOT="$output" \
        "$ROOT/compiler/self_host/scripts/phase4_incremental_performance.sh"
    test -s "$output/quick.tsv"
    test -s "$output/full.tsv"
    test -s "$output/incremental.tsv"
}

canonical_stage() {
    local stage_name=$1
    local output=$2
    local root="$work/$stage_name"
    {
        printf 'schema\tterlan.self-host.performance-within-budget/v2\n'
        printf 'budget-sha256\t%s\n' "$(sha256sum "$BUDGET" | awk '{print $1}')"
        awk -F '\t' 'NR > 1 { print "quick\t" $1 "\tcommands=" $4 "\tartifacts=" $5 "\tpass" }' \
            "$root/quick.tsv"
        awk -F '\t' 'NR > 1 { print "full\t" $1 "\tcommands=" $4 "\tartifacts=" $5 "\tworkers=" $6 "\tpass" }' \
            "$root/full.tsv"
        awk -F '\t' 'NR > 1 { print "incremental\t" $1 "\tcommands=" $4 "\tartifacts=" $5 "\tpass" }' \
            "$root/incremental.tsv"
    } > "$output"
}

measure_stage stage1 "$STAGE1"
measure_stage stage2 "$STAGE2"
canonical_stage stage1 "$work/stage1.evidence"
canonical_stage stage2 "$work/stage2.evidence"
cmp "$work/stage1.evidence" "$work/stage2.evidence"

mkdir -p "$(dirname "$PUBLISH")" "$(dirname "$REFERENCE")" "$(dirname "$CANDIDATE")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
cp "$work/stage1/quick.tsv" "$evidence/stage1-quick.tsv"
cp "$work/stage1/full.tsv" "$evidence/stage1-full.tsv"
cp "$work/stage1/incremental.tsv" "$evidence/stage1-incremental.tsv"
cp "$work/stage2/quick.tsv" "$evidence/stage2-quick.tsv"
cp "$work/stage2/full.tsv" "$evidence/stage2-full.tsv"
cp "$work/stage2/incremental.tsv" "$evidence/stage2-incremental.tsv"
cp "$work/stage1.evidence" "$evidence/reference.evidence"
cp "$work/stage2.evidence" "$evidence/candidate.evidence"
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
printf 'Self-host performance authority: pass\n'
