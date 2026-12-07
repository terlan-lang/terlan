#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"
TERLC=${TERLC:-$ROOT/target/debug/terlc}
COMPARATOR=${TERLAN_SELF_HOST_NATIVE_EQUIVALENCE:-$ROOT/target/debug/terlan-self-host-native-equivalence}
CORE_ROOT=${TERLAN_SELF_HOST_PHASE5_CORE_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase5/core-ir/run1}
CORPUS="$ROOT/compiler/self_host/corpus/REGRESSION_CORPUS.tsv"
PUBLISH=${TERLAN_SELF_HOST_CRANELIFT_EQUIVALENCE_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase6/cranelift-equivalence}
JOBS=$(self_host_worker_limit "${TERLAN_SELF_HOST_CRANELIFT_JOBS:-${TERLAN_SELF_HOST_JOBS:-4}}")

test -x "$TERLC"
test -x "$COMPARATOR"
test -d "$CORE_ROOT"
work=$(mktemp -d "$ROOT/target/cache/terlan-self-host/cranelift-equivalence.XXXXXX")
trap 'rm -rf "$work"' EXIT
arguments=()
pids=()
count=0
wait_batch() {
    local pid
    local status=0
    for pid in "${pids[@]}"; do
        wait "$pid" || status=1
    done
    pids=()
    return "$status"
}
while IFS=$'\t' read -r stage expectation relative; do
    [[ "$stage" == backend && "$expectation" == equivalent ]] || continue
    source_path="$ROOT/compiler/self_host/corpus/$relative"
    stem=$(basename "$source_path" .terl)
    rust_core="$work/$stem.rust-core.json"
    self_hosted_core="$CORE_ROOT/$stem.core.json"
    test -s "$self_hosted_core"
    "$TERLC" emit-core "$source_path" > "$rust_core" &
    pids+=("$!")
    arguments+=("$rust_core" "$self_hosted_core")
    count=$((count + 1))
    if [[ "${#pids[@]}" -ge "$JOBS" ]]; then
        wait_batch
    fi
done < "$CORPUS"
wait_batch
test "$count" -gt 0
for ((index = 0; index < ${#arguments[@]}; index += 2)); do
    test -s "${arguments[index]}"
done

"$COMPARATOR" "$work/report.json" "${arguments[@]}"
test -s "$work/report.json"

mkdir -p "$(dirname "$PUBLISH")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
cp "$work/report.json" "$evidence/native-ir-equivalence.json"
{
    printf 'schema\tterlan.self-host.cranelift-equivalence/v1\n'
    printf 'modules\t%s\n' "$count"
    printf 'native-ir-report-sha256\t%s\n' "$(sha256sum "$work/report.json" | awk '{print $1}')"
    printf 'canonical-native-ir\tpass\n'
} > "$evidence/summary.tsv"
printf 'pass\n' > "$evidence/complete.marker"
rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"
reference="$ROOT/target/quality/self-host/evidence/phase6/reference/cranelift-equivalence.evidence"
candidate="$ROOT/target/quality/self-host/evidence/phase6/candidate/cranelift-equivalence.evidence"
reference_tmp="$reference.tmp.$$"
candidate_tmp="$candidate.tmp.$$"
mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
cp "$PUBLISH/summary.tsv" "$reference_tmp"
cp "$PUBLISH/summary.tsv" "$candidate_tmp"
mv "$reference_tmp" "$reference"
mv "$candidate_tmp" "$candidate"
trap - EXIT
rm -rf "$work"
printf 'Phase 6 Rust Core/self-hosted ABI-1 NativeIR equivalence: pass (%s modules)\n' "$count"
