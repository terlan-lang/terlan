#!/usr/bin/env bash
# Run only after the release gates. The validation job supplies the digest.
# Snapshot executable inputs and check them before running either tool.
set -euo pipefail
[[ $# == 1 && ( $1 == record || $1 == verify ) ]] || exit 2
[[ ${TERLAN_CANDIDATE_PLAN_SHA256:-} =~ ^[0-9a-f]{64}$ ]]
build=compiler/frontend/_build
quality=target/quality
plan=$quality/release-candidate-plan.json
report=$quality/tvm-aot-release-closeout-report.json
[[ ! -L target && ! -L $quality && ! -L $plan && -f $plan ]]
exec 8< "$build/toolchain.lock"
flock -s 8
work=$(mktemp -d "$quality/aot.XXXXXXXX")
trap 'rm -r -- "$work"' EXIT
cp -- "$plan" "$work/plan"
printf '%s  %s\n' "$TERLAN_CANDIDATE_PLAN_SHA256" "$work/plan" | sha256sum --strict --check --status
revision=$(git rev-parse HEAD)
[[ -z $(git status --porcelain --untracked-files=normal) ]]
jq -er --arg revision "$revision" '
    select(.revision == $revision and .compiler_builder == "terlan" and
           .compiler_target == "linux-x86_64-host" and .publication_rebuilds == false and
           [.toolchain[].path] == ["Compile","RunImage","compiler.bin"] and
           all(.toolchain[]; .sha256 | test("^[0-9a-f]{64}$"))) |
    .toolchain[] | "\(.sha256)  \(.path)"
' "$work/plan" > "$work/expected"
for name in Compile RunImage compiler.bin; do
    [[ -f $build/native/$name && ! -L $build/native/$name ]]
    cp -- "$build/native/$name" "$work/$name"
done
(cd "$work" && sha256sum --strict --check --status expected)
base=scripts/self_validation
env -i "$work/Compile" --build --std std "$work/matrix.bin" \
    "$base/tvm_aot_platform_matrix/scripts/TvmAotPlatformMatrix.terls" \
    "$base/tvm_aot_platform_matrix/src" "$base/release_reports/src"
run=(env -i TERLAN_CANDIDATE_PLAN_SHA256="$TERLAN_CANDIDATE_PLAN_SHA256")
vm=("$work/RunImage" "$work/matrix.bin" --allow-git "$PWD" --allow-environment TERLAN_CANDIDATE_PLAN_SHA256)
if [[ $1 == record ]]; then
    staged="$PWD/$work/report"
    "${run[@]}" TERLAN_AOT_RELEASE_OUTPUT="$staged" "${vm[@]}" \
        --allow-create "$PWD/$quality" --allow-write "$staged" \
        --allow-environment TERLAN_AOT_RELEASE_OUTPUT -- release-record
    mv -T -- "$staged" "$report"
fi
"${run[@]}" "${vm[@]}" -- release-verify
