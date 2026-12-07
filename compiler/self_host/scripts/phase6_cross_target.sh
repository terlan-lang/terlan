#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
ADAPTER=${TERLAN_SELF_HOST_CORE_OBJECT_ADAPTER:-$ROOT/target/debug/terlan-self-host-core-object}
ACTOR_ADAPTER=${TERLAN_SELF_HOST_ACTOR_OBJECT_ADAPTER:-$ROOT/target/debug/terlan-self-host-native}
CORE_ROOT=${TERLAN_SELF_HOST_PHASE5_CORE_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase5/core-ir/run1}
ACTOR_ROOT=${TERLAN_SELF_HOST_PHASE5_ACTOR_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase5/actor-lowering/first}
PUBLISH=${TERLAN_SELF_HOST_CROSS_TARGET_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase6/cross-target}

test -x "$ADAPTER"
test -x "$ACTOR_ADAPTER"
test -s "$ACTOR_ROOT/core.json"
test -s "$ACTOR_ROOT/variant.json"
test -s "$ACTOR_ROOT/actor.json"
mapfile -t cores < <(find "$CORE_ROOT" -maxdepth 1 -type f -name '*.core.json' -print | sort)
test "${#cores[@]}" -gt 0

work=$(mktemp -d "$ROOT/target/cache/terlan-self-host/cross-target.XXXXXX")
trap 'rm -rf "$work"' EXIT
x86_64_inputs=()
aarch64_inputs=()
for core in "${cores[@]}"; do
    stem=$(basename "$core" .core.json)
    x86_64_input="$work/$stem.x86_64.json"
    aarch64_input="$work/$stem.aarch64.json"
    jq '.target = "x86_64-unknown-linux-gnu"' "$core" > "$x86_64_input"
    jq '.target = "aarch64-unknown-linux-gnu"' "$core" > "$aarch64_input"
    x86_64_inputs+=("$x86_64_input")
    aarch64_inputs+=("$aarch64_input")
done

for run in 1 2; do
    "$ADAPTER" "$work/x86_64-$run.o" "${x86_64_inputs[@]}"
    "$ADAPTER" "$work/aarch64-$run.o" "${aarch64_inputs[@]}"
done
cmp "$work/x86_64-1.o" "$work/x86_64-2.o"
cmp "$work/aarch64-1.o" "$work/aarch64-2.o"
readelf -h "$work/x86_64-1.o" | rg -q 'Machine:[[:space:]]+Advanced Micro Devices X86-64'
readelf -h "$work/aarch64-1.o" | rg -q 'Machine:[[:space:]]+AArch64'

if "$ADAPTER" "$work/mixed.o" "${x86_64_inputs[0]}" "${aarch64_inputs[0]}" \
    > "$work/mixed.stdout" 2> "$work/mixed.stderr"; then
    echo 'mixed-target self-host application was accepted' >&2
    exit 1
fi
rg -q 'mixed targets' "$work/mixed.stderr"
test ! -e "$work/mixed.o"

jq '.target = "x86_64-unknown-linux-gnu"' "$ACTOR_ROOT/core.json" > "$work/actor-x86_64.json"
jq '.target = "aarch64-unknown-linux-gnu"' "$ACTOR_ROOT/core.json" > "$work/actor-aarch64.json"
for run in 1 2; do
    "$ACTOR_ADAPTER" \
        "$work/actor-x86_64.json" "$ACTOR_ROOT/variant.json" "$ACTOR_ROOT/actor.json" \
        "$work/actor-x86_64-$run.o"
    "$ACTOR_ADAPTER" \
        "$work/actor-aarch64.json" "$ACTOR_ROOT/variant.json" "$ACTOR_ROOT/actor.json" \
        "$work/actor-aarch64-$run.o"
done
cmp "$work/actor-x86_64-1.o" "$work/actor-x86_64-2.o"
cmp "$work/actor-aarch64-1.o" "$work/actor-aarch64-2.o"
readelf -h "$work/actor-x86_64-1.o" | rg -q 'Machine:[[:space:]]+Advanced Micro Devices X86-64'
readelf -h "$work/actor-aarch64-1.o" | rg -q 'Machine:[[:space:]]+AArch64'

mkdir -p "$(dirname "$PUBLISH")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
{
    printf 'schema\tterlan.self-host.cross-target/v2\n'
    printf 'core-modules\t%s\n' "${#cores[@]}"
    printf 'x86_64-target\tx86_64-unknown-linux-gnu\n'
    printf 'x86_64-sha256\t%s\n' "$(sha256sum "$work/x86_64-1.o" | awk '{print $1}')"
    printf 'aarch64-target\taarch64-unknown-linux-gnu\n'
    printf 'aarch64-sha256\t%s\n' "$(sha256sum "$work/aarch64-1.o" | awk '{print $1}')"
    printf 'actor-x86_64-sha256\t%s\n' "$(sha256sum "$work/actor-x86_64-1.o" | awk '{print $1}')"
    printf 'actor-aarch64-sha256\t%s\n' "$(sha256sum "$work/actor-aarch64-1.o" | awk '{print $1}')"
    printf 'typed-actor-sidecars\tpass\n'
    printf 'determinism\tpass\n'
    printf 'mixed-target-admission\tpass\n'
} > "$evidence/summary.tsv"
printf 'pass\n' > "$evidence/complete.marker"
rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"
reference="$ROOT/target/quality/self-host/evidence/phase6/reference/backend-cross-target.evidence"
candidate="$ROOT/target/quality/self-host/evidence/phase6/candidate/backend-cross-target.evidence"
reference_tmp="$reference.tmp.$$"
candidate_tmp="$candidate.tmp.$$"
mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
cp "$PUBLISH/summary.tsv" "$reference_tmp"
cp "$PUBLISH/summary.tsv" "$candidate_tmp"
mv "$reference_tmp" "$reference"
mv "$candidate_tmp" "$candidate"
printf 'Phase 6 cross-target Core and actor object emission: pass\n'
