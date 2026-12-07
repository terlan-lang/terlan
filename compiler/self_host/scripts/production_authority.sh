#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
    echo "usage: production_authority.sh SOURCE_CLOSURE" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
IMAGE="${TERLAN_SELF_HOST_IMAGE:?set TERLAN_SELF_HOST_IMAGE to the retained self-hosted compiler image}"
SOURCE_CLOSURE=$1
STAGE2_ROOT="$ROOT/target/bootstrap/terlc2"
STAGE2="$STAGE2_ROOT/image/terlan-self-host.tvm"
WORK=$(mktemp -d "$ROOT/target/cache/terlan-self-host/production-authority.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
"$ROOT/compiler/self_host/scripts/self_host_stage_image.sh" \
    "$STAGE2_ROOT/bin/terlan-self-host" "$SOURCE_CLOSURE" "$WORK/stage3" > /dev/null
STAGE3="$WORK/stage3/image/terlan-self-host.tvm"
RESOURCE_OBSERVATION="$WORK/analysis-resources-observation.tsv"
"$ROOT/compiler/self_host/scripts/analysis_resource_observation.sh" \
    "$SOURCE_CLOSURE" \
    "$ROOT/target/quality/self-host/evidence" \
    "$ROOT/target/quality/self-host/evidence/phase8/actor-bootstrap/stage2" \
    "$STAGE2_ROOT" \
    "$RESOURCE_OBSERVATION"
PHASE9="$ROOT/target/quality/self-host/evidence/phase9"
CANDIDATE="$PHASE9/candidate"
CATALOG="$PHASE9/production-authority-sources.tsv"
DECISION="$PHASE9/production-authority-decision.tsv"
COMPLETION="$PHASE9/production-authority.complete"
AUTHORITY_KEY="$PHASE9/production-authority.key"

test -x "$IMAGE"
regression_corpus_identity=$(
    cd "$ROOT"
    find compiler/self_host/corpus -type f -print0 \
        | sort -z \
        | xargs -0 sha256sum \
        | sha256sum \
        | awk '{print $1}'
)
phase_contract_identity=$(
    cd "$ROOT"
    find compiler/self_host/phase -maxdepth 1 -type f \
        \( -name '*.tsv' -o -name 'PERFORMANCE_BUDGET.toml' \) -print0 \
        | sort -z \
        | xargs -0 sha256sum \
        | sha256sum \
        | awk '{print $1}'
)
self_host_script_identity=$(
    cd "$ROOT"
    find compiler/self_host/scripts -type f -print0 \
        | sort -z \
        | xargs -0 sha256sum \
        | sha256sum \
        | awk '{print $1}'
)
trusted_base_source_identity=$(
    cd "$ROOT"
    {
        find crates/terlan crates/terlan-runtime-abi -type f -print0
        printf 'Cargo.lock\0rust-toolchain.toml\0'
    } \
        | sort -z \
        | xargs -0 sha256sum \
        | sha256sum \
        | awk '{print $1}'
)
authority_input_key=$(
    {
    for input in \
        "$IMAGE" \
        "$SOURCE_CLOSURE" \
        "$RESOURCE_OBSERVATION" \
        "$STAGE2" \
        "$STAGE3" \
        "$ROOT/compiler/self_host/phase/PRODUCTION_EVIDENCE_PLAN.tsv" \
        "$ROOT/compiler/self_host/phase/PRODUCTION_AUTHORITY_SOURCES.tsv" \
        "$ROOT/compiler/self_host/phase/COMPATIBILITY_BOUNDARIES.tsv" \
        "$ROOT/compiler/self_host/phase/EXCLUSIONS.tsv" \
        "$ROOT/compiler/self_host/phase/TRUSTED_BASE.tsv" \
        "$ROOT/compiler/self_host/phase/NORMAL_PATHS.tsv" \
        "$ROOT/compiler/self_host/corpus/REGRESSION_CORPUS.tsv" \
        "${BASH_SOURCE[0]}" \
        "$ROOT/compiler/self_host/scripts/analysis_resource_observation.sh" \
        "$ROOT/compiler/self_host/scripts/hardening_evidence.sh" \
        "$ROOT/compiler/self_host/scripts/post_cleanup_convergence.sh"; do
        sha256sum "$input" | awk '{print $1}'
    done
    printf 'regression-corpus-tree\t%s\n' "$regression_corpus_identity"
    printf 'phase-contracts\t%s\n' "$phase_contract_identity"
    printf 'self-host-scripts\t%s\n' "$self_host_script_identity"
    printf 'trusted-base-sources\t%s\n' "$trusted_base_source_identity"
    } \
        | sha256sum | awk '{print $1}'
)

authority_evidence_identity() {
    local kind key path expected
    local -a artifacts=()
    while IFS=$'\t' read -r kind key path expected; do
        case $kind in
            schema) continue ;;
            gate|identity) ;;
            *) return 1 ;;
        esac
        [[ -n $path && -s $ROOT/$path ]] || return 1
        artifacts+=("$ROOT/$path")
    done < "$ROOT/compiler/self_host/phase/PRODUCTION_AUTHORITY_SOURCES.tsv"
    sha256sum "${artifacts[@]}" | sha256sum | awk '{print $1}'
}

authority_key_for() {
    printf '%s\n%s\n' "$authority_input_key" "$1" | sha256sum | awk '{print $1}'
}

current_evidence_identity=$(authority_evidence_identity 2>/dev/null || true)
authority_key=""
if [[ -n $current_evidence_identity ]]; then
    authority_key=$(authority_key_for "$current_evidence_identity")
fi
if [[ -n $authority_key && -s $AUTHORITY_KEY ]] \
    && grep -qxF "$authority_key" "$AUTHORITY_KEY" \
    && [[ -s $CATALOG ]] \
    && [[ -s $DECISION ]] \
    && grep -qx 'complete' "$COMPLETION"; then
    printf 'Production authority already established: %s\n' "$authority_key"
    exit 0
fi

rm -rf "$CANDIDATE"
rm -f "$CATALOG" "$DECISION" "$COMPLETION" "$AUTHORITY_KEY"

"$ROOT/compiler/self_host/scripts/hardening_evidence.sh" \
    "$SOURCE_CLOSURE" \
    "$RESOURCE_OBSERVATION"

mkdir -p "$CANDIDATE"
TERLAN_SELF_HOST_IMAGE="$IMAGE" \
    "$ROOT/compiler/self_host/scripts/post_cleanup_convergence.sh" \
    "$STAGE2" \
    "$STAGE3" \
    "$CANDIDATE/post-cleanup-converged.evidence"

"$IMAGE" production-evidence \
    "$ROOT/compiler/self_host/phase/PRODUCTION_EVIDENCE_PLAN.tsv" \
    "$ROOT/compiler/self_host/phase/PRODUCTION_AUTHORITY_SOURCES.tsv" \
    "$CATALOG" \
    "$DECISION" \
    "$COMPLETION"

test -s "$CATALOG"
test -s "$DECISION"
grep -qx 'complete' "$COMPLETION"
current_evidence_identity=$(authority_evidence_identity)
authority_key=$(authority_key_for "$current_evidence_identity")
authority_key_tmp=$AUTHORITY_KEY.tmp.$$
printf '%s\n' "$authority_key" > "$authority_key_tmp"
mv "$authority_key_tmp" "$AUTHORITY_KEY"
