#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
IMAGE=${TERLAN_SELF_HOST_IMAGE:-$ROOT/target/quality/self-host/bin/terlan-self-host}
STAGE1=${TERLAN_SELF_HOST_STAGE1:-$ROOT/target/bootstrap/terlc1}
STAGE2=${TERLAN_SELF_HOST_STAGE2:-$ROOT/target/bootstrap/terlc2}
JOBS=${TERLAN_SELF_HOST_AUTHORITY_JOBS:-4}
STATE=$ROOT/target/quality/self-host/evidence/.production-materialization-key

[[ $JOBS =~ ^[1-9][0-9]*$ ]] || {
    printf 'TERLAN_SELF_HOST_AUTHORITY_JOBS must be a positive integer\n' >&2
    exit 2
}
test -x "$IMAGE"
test -s "$STAGE1/stage.manifest"
test -s "$STAGE2/stage.manifest"

input_key=$(
    {
        sha256sum \
            "$STAGE1/stage.manifest" \
            "$STAGE2/stage.manifest" \
            "$STAGE1/image/terlan-self-host.tvm" \
            "$STAGE2/image/terlan-self-host.tvm" \
            "$ROOT/target/debug/terlc" \
            "$ROOT/target/debug/terlan-surface-oracle" \
            "$ROOT/target/debug/terlan-concrete-oracle" \
            "$ROOT/target/debug/terlan-parser-error-oracle" \
            "$ROOT/target/debug/terlan-semantic-oracle" \
            "$ROOT/target/debug/terlan-self-host-parity" \
            "$ROOT/target/debug/terlan-self-host-abi1" \
            "$ROOT/target/debug/terlan-self-host-core-image" \
            "$ROOT/target/debug/terlan-self-host-native-app" \
            "$ROOT/target/debug/terlan-self-host-native-equivalence" \
            "$ROOT/target/debug/terlan-self-host-core-object" \
            "$ROOT/target/debug/terlan-self-host-native" \
            "$ROOT/target/release/terlan-vm"
        find "$ROOT/compiler/self_host" -type f \
            \( -name '*.terl' -o -name '*.terli' -o -name '*.sh' \
               -o -name '*.tsv' -o -name '*.toml' \) -print0 \
            | sort -z | xargs -0 sha256sum
    } | sha256sum | awk '{print $1}'
)

evidence_current() {
    [[ -s $STATE ]] && grep -qxF "$input_key" "$STATE" \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/reference/frontend-authority.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/candidate/frontend-authority.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/reference/type-resolution.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/candidate/type-resolution.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/reference/trait-conformance.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/candidate/trait-conformance.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/reference/shape-conformance.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/candidate/shape-conformance.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/reference/implication-conformance.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/candidate/implication-conformance.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/reference/pattern-exhaustiveness.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/candidate/pattern-exhaustiveness.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/reference/guard-narrowing.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase4/candidate/guard-narrowing.evidence ]] \
        && grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase4/performance-authority/complete.marker" \
        && grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase5/optimizer-authority/complete.marker" \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/reference/pattern-lowering.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/candidate/pattern-lowering.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/reference/closure-lowering.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/candidate/closure-lowering.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/reference/actor-lowering.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/candidate/actor-lowering.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/reference/native-operation-lowering.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/candidate/native-operation-lowering.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/reference/core-ir-determinism.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase5/candidate/core-ir-determinism.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/reference/backend-request.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/candidate/backend-request.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/reference/backend-admission.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/candidate/backend-admission.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/reference/cranelift-equivalence.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/candidate/cranelift-equivalence.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/reference/backend-resource-bounds.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/candidate/backend-resource-bounds.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/reference/backend-cross-target.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase6/candidate/backend-cross-target.evidence ]] \
        && grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase7/tooling-parity/complete.marker" \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase7/reference/incremental-equivalence.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase7/candidate/incremental-equivalence.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase7/reference/cancellation.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase7/candidate/cancellation.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase7/reference/build-reproducibility.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase7/candidate/build-reproducibility.evidence ]] \
        && grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase8/actor-bootstrap/complete.marker" \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase8/reference/actor-native-object.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase8/candidate/actor-native-object.evidence ]] \
        && grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase8/release-corpus/complete.marker" \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase8/reference/release-corpus.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase8/candidate/release-corpus.evidence ]] \
        && grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase8/resilience/clean-machine.marker" \
        && grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase8/resilience/recovery.marker" \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase8/reference/clean-machine-bootstrap.evidence ]] \
        && [[ -s $ROOT/target/quality/self-host/evidence/phase8/candidate/clean-machine-bootstrap.evidence ]] \
        && grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase9/backend-language-completeness/complete.marker"
}

if evidence_current; then
    printf 'Production evidence already materialized: %s\n' "$input_key"
    exit 0
fi

phase4_correctness() {
    TERLAN_SELF_HOST_PHASE4_IMAGE="$IMAGE" \
        "$ROOT/compiler/self_host/scripts/phase4_correctness.sh"
}

phase4_semantics() {
    TERLC="$TERLC" \
        "$ROOT/compiler/self_host/scripts/phase4_semantic_authority.sh"
}

phase5_optimizer() {
    "$ROOT/compiler/self_host/scripts/phase5_optimizer_authority.sh"
}

phase6_contract() {
    TERLAN_SELF_HOST_BACKEND_IMAGE="$IMAGE" \
        "$ROOT/compiler/self_host/scripts/backend_contract_parity.sh"
}

phase6_cranelift() {
    TERLC="$TERLC" \
        "$ROOT/compiler/self_host/scripts/phase6_cranelift_equivalence.sh"
}

phase6_cross_target() {
    "$ROOT/compiler/self_host/scripts/phase6_cross_target.sh"
}

phase7_tooling() {
    TERLAN_SELF_HOST_IMAGE="$IMAGE" \
        "$ROOT/compiler/self_host/scripts/phase7_tooling_parity.sh"
}

phase7_surface() {
    TERLC="$TERLC" \
        "$ROOT/compiler/self_host/scripts/phase7_implemented_surface.sh"
}

phase7_incremental() {
    TERLAN_SELF_HOST_IMAGE="$IMAGE" \
        "$ROOT/compiler/self_host/scripts/phase7_incremental_equivalence.sh"
}

phase8_actor() {
    "$ROOT/compiler/self_host/scripts/phase8_actor_convergence.sh"
}

phase8_release() {
    "$ROOT/compiler/self_host/scripts/phase8_release_corpus.sh"
}

phase9_language() {
    "$ROOT/compiler/self_host/scripts/phase9_backend_language_completeness.sh"
}

run_parallel() {
    local failed=0 pid gate
    local -a active=()
    for gate in "$@"; do
        "$gate" &
        active+=("$!")
        if (( ${#active[@]} >= JOBS )); then
            pid=${active[0]}
            if ! wait "$pid"; then
                failed=1
            fi
            active=("${active[@]:1}")
        fi
    done
    for pid in "${active[@]}"; do
        if ! wait "$pid"; then
            failed=1
        fi
    done
    (( failed == 0 ))
}

run_parallel \
    phase4_correctness \
    phase4_semantics \
    phase5_optimizer \
    phase6_contract \
    phase6_cranelift \
    phase6_cross_target \
    phase7_surface \
    phase7_incremental \
    phase7_tooling \
    phase8_actor \
    phase8_release \
    phase9_language

# Timings must not be distorted by concurrent compiler work.
"$ROOT/compiler/self_host/scripts/phase4_performance_authority.sh"

# Recovery deliberately performs an independent clean bootstrap.
TERLAN_SELF_HOST_IMAGE="$IMAGE" \
    "$ROOT/compiler/self_host/scripts/phase8_bootstrap_resilience.sh"

grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase4/performance-authority/complete.marker"
grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase5/optimizer-authority/complete.marker"
grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase7/tooling-parity/complete.marker"
grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase8/actor-bootstrap/complete.marker"
grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase8/release-corpus/complete.marker"
grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase8/resilience/clean-machine.marker"
grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase8/resilience/recovery.marker"
grep -qx 'pass' "$ROOT/target/quality/self-host/evidence/phase9/backend-language-completeness/complete.marker"

mkdir -p "$(dirname "$STATE")"
state_tmp=$STATE.tmp.$$
printf '%s\n' "$input_key" > "$state_tmp"
mv "$state_tmp" "$STATE"
printf 'Production evidence materialized: %s\n' "$input_key"
