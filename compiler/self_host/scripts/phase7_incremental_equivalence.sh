#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"
IMAGE=${TERLAN_SELF_HOST_IMAGE:-$ROOT/target/quality/self-host/bin/terlan-self-host}
COMPILER_ARTIFACT=${TERLAN_SELF_HOST_COMPILER_ARTIFACT:-$ROOT/target/quality/self-host/image/terlan-self-host.tvm}
SOURCES=${TERLAN_SELF_HOST_SOURCES:-$ROOT/target/quality/self-host/package/sources.manifest}
PUBLISH=${TERLAN_SELF_HOST_INCREMENTAL_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase7/incremental}
JOBS=$(self_host_worker_limit "${TERLAN_SELF_HOST_JOBS:-4}")

test -x "$IMAGE"
test -s "$COMPILER_ARTIFACT"
test -s "$SOURCES"

work=$(mktemp -d "$ROOT/target/cache/terlan-self-host/incremental-gate.XXXXXX")
trap 'rm -rf "$work"' EXIT
cache="$work/cache"
compiler_identity=$(sha256sum "$COMPILER_ARTIFACT" | awk '{print $1}')

build() {
    local manifest=$1
    local output=$2
    "$IMAGE" package-build \
        "$IMAGE" "$compiler_identity" "$manifest" "$output" "$cache" "$JOBS"
    grep -qx complete "$output/complete.marker"
}

count() {
    local output=$1
    local key=$2
    awk -F '\t' -v key="$key" '$1 == key { print $2; exit }' "$output/incremental.tsv"
}

build "$SOURCES" "$work/cold"
module_count=$(wc -l < "$SOURCES")
test "$(count "$work/cold" interface-jobs)" -eq "$module_count"
test "$(count "$work/cold" backend-jobs)" -eq "$module_count"

build "$SOURCES" "$work/warm"
test "$(count "$work/warm" interface-jobs)" -eq 0
test "$(count "$work/warm" backend-jobs)" -eq 0
diff -qr "$work/cold/interfaces" "$work/warm/interfaces"
diff -qr "$work/cold/modules" "$work/warm/modules"
diff -qr "$work/cold/diagnostics" "$work/warm/diagnostics"

changed_source=compiler/self_host/src/self_host/SelfHostPackageCache.terl
cp "$ROOT/$changed_source" "$work/changed.terl"
printf '\n' >> "$work/changed.terl"
awk -v source="$changed_source" -v changed="$work/changed.terl" '
    $0 == source { print changed; next }
    { print }
' "$SOURCES" > "$work/changed.manifest"
test "$(wc -l < "$work/changed.manifest")" -eq "$module_count"

build "$work/changed.manifest" "$work/changed"
test "$(count "$work/changed" interface-jobs)" -eq 1
test "$(count "$work/changed" backend-jobs)" -eq 1
diff -qr "$work/cold/interfaces" "$work/changed/interfaces"
diff -qr "$work/cold/modules" "$work/changed/modules"
diff -qr "$work/cold/diagnostics" "$work/changed/diagnostics"

cp "$ROOT/$changed_source" "$work/interface-changed.terl"
cat >> "$work/interface-changed.terl" <<'EOF'

/** Harmless exported declaration used only by incremental authority evidence. */
pub incremental_authority_probe(): Bool -> true.
EOF
awk -v source="$changed_source" -v changed="$work/interface-changed.terl" '
    $0 == source { print changed; next }
    { print }
' "$SOURCES" > "$work/interface-changed.manifest"
build "$work/interface-changed.manifest" "$work/interface-changed"
test "$(count "$work/interface-changed" interface-jobs)" -eq 1
test "$(count "$work/interface-changed" backend-jobs)" -eq 2

changed_unit=$(awk -F '\t' -v source="$changed_source" '$2 == source { print $1; exit }' "$work/cold/units.tsv")
dependent_source=compiler/self_host/src/self_host/SelfHostPackageBuild.terl
dependent_unit=$(awk -F '\t' -v source="$dependent_source" '$2 == source { print $1; exit }' "$work/cold/units.tsv")
test -n "$changed_unit"
test -n "$dependent_unit"
while IFS=$'\t' read -r unit source; do
    if [[ $unit != "$changed_unit" ]]; then
        cmp "$work/cold/interfaces/$unit.interface" "$work/interface-changed/interfaces/$unit.interface"
    fi
    if [[ $unit != "$changed_unit" && $unit != "$dependent_unit" ]]; then
        cmp "$work/cold/modules/$unit.abi1.json" "$work/interface-changed/modules/$unit.abi1.json"
    fi
    cmp "$work/cold/diagnostics/$unit.txt" "$work/interface-changed/diagnostics/$unit.txt"
done < "$work/cold/units.tsv"

mkdir -p "$(dirname "$PUBLISH")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
{
    printf 'schema\tterlan.self-host.incremental-equivalence/v1\n'
    printf 'modules\t%s\n' "$module_count"
    printf 'cold-interface-jobs\t%s\n' "$module_count"
    printf 'cold-backend-jobs\t%s\n' "$module_count"
    printf 'warm-interface-jobs\t0\n'
    printf 'warm-backend-jobs\t0\n'
    printf 'single-edit-interface-jobs\t1\n'
    printf 'single-edit-backend-jobs\t1\n'
    printf 'public-interface-edit-interface-jobs\t1\n'
    printf 'public-interface-edit-backend-jobs\t2\n'
    printf 'artifact-equivalence\tpass\n'
} > "$evidence/summary.tsv"
printf 'pass\n' > "$evidence/complete.marker"
rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"
reference="$ROOT/target/quality/self-host/evidence/phase7/reference/incremental-equivalence.evidence"
candidate="$ROOT/target/quality/self-host/evidence/phase7/candidate/incremental-equivalence.evidence"
reference_tmp="$reference.tmp.$$"
candidate_tmp="$candidate.tmp.$$"
mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
cp "$PUBLISH/summary.tsv" "$reference_tmp"
cp "$PUBLISH/summary.tsv" "$candidate_tmp"
mv "$reference_tmp" "$reference"
mv "$candidate_tmp" "$candidate"
printf 'Phase 7 incremental equivalence: pass (modules=%s)\n' "$module_count"
