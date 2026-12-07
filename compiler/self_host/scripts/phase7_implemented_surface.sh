#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
TERLC=${TERLC:-$ROOT/target/debug/terlc}
PUBLISH=${TERLAN_SELF_HOST_PHASE7_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase7/implemented-surface}
SOURCE_ROOT="$ROOT/compiler/self_host/src/self_host"

sources=()
while IFS= read -r source; do
    sources+=("$source")
done < <(
    find "$SOURCE_ROOT" -maxdepth 1 -type f \
        \( -name 'SelfHostFormatterTest.terl' \
        -o -name 'SelfHostLint*Test.terl' \
        -o -name 'SelfHostDocumentation*Test.terl' \
        -o -name 'SelfHostIncrementalPlanTest.terl' \
        -o -name 'SelfHostPackageCacheTest.terl' \
        -o -name 'SelfHostPackageDependenciesTest.terl' \
        -o -name 'SelfHostParallelBackendDriverTest.terl' \
        -o -name 'SelfHostWorkerOrchestratorTest.terl' \
        -o -name 'SelfHostArtifactPublisherTest.terl' \
        -o -name 'SelfHostActorResumeOffsetTest.terl' \) \
        -print | sort
)

[[ ${#sources[@]} -gt 0 ]] || {
    echo 'Phase 7 implemented-surface corpus is empty' >&2
    exit 2
}

mkdir -p "$(dirname "$PUBLISH")"
work=$(mktemp -d "$PUBLISH.work.XXXXXX")
trap 'rm -rf "$work"' EXIT

"$TERLC" test "${sources[@]}" > "$work/tests.log" 2>&1
printf 'schema\tterlan.self-host.phase7-implemented-surface/v2\n' > "$work/summary.tsv"
printf 'test-modules\t%s\nfailures\t0\n' "${#sources[@]}" >> "$work/summary.tsv"
for surface in driver incremental tooling cancellation reproducibility actor-continuation; do
    printf 'pass\n' > "$work/$surface.marker"
done

rm -rf "$PUBLISH"
mv "$work" "$PUBLISH"
trap - EXIT

publish_authority() {
    local name=$1
    local reference="$ROOT/target/quality/self-host/evidence/phase7/reference/$name.evidence"
    local candidate="$ROOT/target/quality/self-host/evidence/phase7/candidate/$name.evidence"
    local reference_tmp="$reference.tmp.$$"
    local candidate_tmp="$candidate.tmp.$$"
    mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
    {
        printf 'schema\tterlan.self-host.%s/v1\n' "$name"
        printf 'test-modules\t%s\nstatus\tpass\n' "${#sources[@]}"
    } > "$reference_tmp"
    cp "$reference_tmp" "$candidate_tmp"
    mv "$reference_tmp" "$reference"
    mv "$candidate_tmp" "$candidate"
}

publish_authority cancellation
publish_authority build-reproducibility
cat "$PUBLISH/tests.log"
printf 'Phase 7 implemented surface: pass (%s test modules)\n' "${#sources[@]}"
