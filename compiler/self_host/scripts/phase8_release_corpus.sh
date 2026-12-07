#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
TERLC=${TERLC:-$ROOT/target/debug/terlc}
IMAGE=${TERLAN_SELF_HOST_STAGE2_IMAGE:-$ROOT/target/bootstrap/terlc2/bin/terlan-self-host}
INTERFACES=${TERLAN_SELF_HOST_STAGE2_INTERFACES:-$ROOT/target/bootstrap/terlc2/package/interfaces.manifest}
SURFACE_ORACLE=${TERLAN_SELF_HOST_SURFACE_ORACLE:-$ROOT/target/debug/terlan-surface-oracle}
CONCRETE_ORACLE=${TERLAN_SELF_HOST_CONCRETE_ORACLE:-$ROOT/target/debug/terlan-concrete-oracle}
ERROR_ORACLE=${TERLAN_SELF_HOST_ERROR_ORACLE:-$ROOT/target/debug/terlan-parser-error-oracle}
SEMANTIC_ORACLE=${TERLAN_SELF_HOST_SEMANTIC_ORACLE:-$ROOT/target/debug/terlan-semantic-oracle}
PUBLISH=${TERLAN_SELF_HOST_RELEASE_CORPUS_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase8/release-corpus}

for executable in "$TERLC" "$IMAGE" "$SURFACE_ORACLE" "$CONCRETE_ORACLE" "$ERROR_ORACLE" "$SEMANTIC_ORACLE"; do
    test -x "$executable"
done
test -s "$INTERFACES"

work=$(mktemp -d "$ROOT/target/cache/terlan-self-host/release-corpus.XXXXXX")
trap 'rm -rf "$work"' EXIT

release_pids=()
"$ROOT/compiler/self_host/scripts/token_parity.sh" \
    "$TERLC" "$IMAGE" "$ROOT/compiler/self_host/corpus/accepted" "$work/tokens" \
    & release_pids+=("$!")
"$ROOT/compiler/self_host/scripts/image_mode_parity.sh" \
    "$SURFACE_ORACLE" "$IMAGE" parity "$ROOT/compiler/self_host/corpus/accepted" \
    "$work/surface" surface \
    & release_pids+=("$!")
TERLC="$TERLC" "$ROOT/compiler/self_host/scripts/concrete_parity.sh" \
    "$CONCRETE_ORACLE" "$IMAGE" "$ROOT/compiler/self_host/corpus/accepted" "$work/concrete" \
    & release_pids+=("$!")
"$ROOT/compiler/self_host/scripts/image_mode_parity.sh" \
    "$ERROR_ORACLE" "$IMAGE" errors "$ROOT/compiler/self_host/corpus/rejected" \
    "$work/errors" error \
    & release_pids+=("$!")
TERLAN_SELF_HOST_SEMANTIC_IMAGE="$IMAGE" \
TERLAN_SELF_HOST_SEMANTIC_ORACLE="$SEMANTIC_ORACLE" \
TERLAN_SELF_HOST_PHASE3_EVIDENCE="$work" \
    "$ROOT/compiler/self_host/scripts/semantic_parity.sh" \
    & release_pids+=("$!")
"$ROOT/compiler/self_host/scripts/phase5_core_ir_evidence.sh" \
    "$IMAGE" "$INTERFACES" "$work/backend" \
    & release_pids+=("$!")

release_status=0
for pid in "${release_pids[@]}"; do
    wait "$pid" || release_status=1
done
test "$release_status" -eq 0

for summary in \
    "$work/tokens/summary.tsv" \
    "$work/surface/summary.tsv" \
    "$work/concrete/summary.tsv" \
    "$work/errors/summary.tsv" \
    "$work/semantic/summary.tsv" \
    "$work/backend/summary.tsv"; do
    test -s "$summary"
done

mkdir -p "$(dirname "$PUBLISH")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
cp -a "$work/tokens" "$work/surface" "$work/concrete" "$work/errors" \
    "$work/semantic" "$work/backend" "$evidence/"
{
    printf 'schema\tterlan.self-host.release-corpus/v1\n'
    printf 'stage2-image-sha256\t%s\n' "$(sha256sum "$IMAGE" | awk '{print $1}')"
    printf 'tokens\tpass\n'
    printf 'surface\tpass\n'
    printf 'concrete\tpass\n'
    printf 'errors\tpass\n'
    printf 'semantics\tpass\n'
    printf 'backend\tpass\n'
} > "$evidence/summary.tsv"
printf 'pass\n' > "$evidence/complete.marker"
rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"
reference="$ROOT/target/quality/self-host/evidence/phase8/reference/release-corpus.evidence"
candidate="$ROOT/target/quality/self-host/evidence/phase8/candidate/release-corpus.evidence"
reference_tmp="$reference.tmp.$$"
candidate_tmp="$candidate.tmp.$$"
mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
cp "$PUBLISH/summary.tsv" "$reference_tmp"
cp "$PUBLISH/summary.tsv" "$candidate_tmp"
mv "$reference_tmp" "$reference"
mv "$candidate_tmp" "$candidate"
trap - EXIT
rm -rf "$work"
printf 'Phase 8 Stage 2 release corpus: pass\n'
