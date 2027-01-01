#!/usr/bin/env bash
# Only the completed validation job supplies the expected digests.
# Nothing from the download directory is executable during transfer.
set -euo pipefail
[[ $GITHUB_SHA =~ ^[0-9a-f]{40}$ && $(git rev-parse HEAD) == "$GITHUB_SHA" ]]
[[ $TERLAN_CANDIDATE_PLAN_SHA256 =~ ^[0-9a-f]{64}$ && $TERLAN_COMPILER_SHA256 =~ ^[0-9a-f]{64}$ ]]
[[ $TERLAN_BOOTSTRAP_SHA256 =~ ^[0-9a-f]{64}$ ]]
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]]
[[ -z $(git status --porcelain --untracked-files=normal) ]]
build=compiler/frontend/_build
quality=target/quality
input=$quality/incoming
plan=release-candidate-plan.json
[[ ! -L target && ! -L $quality && ! -e $quality/$plan && ! -L $quality/$plan ]]
# Claim an empty checkout exclusively. Roll back only our own outputs.
mkdir "$build"
linked=false
cleanup() {
    if $linked; then rm -f -- "$quality/$plan"; fi
    rm -r -- "$build"
}
trap cleanup EXIT
stage=$(mktemp -d "$build/admission.XXXXXXXX")
for path in tools/compiler.tar.gz tools/compiler.tar.gz.sha256 plan/$plan; do
    [[ -f $input/$path && ! -L $input/$path ]]
    cp -- "$input/$path" "$stage/"
done
(
    cd "$stage"
    printf '%s  compiler.tar.gz\n' "$TERLAN_COMPILER_SHA256" | cmp - compiler.tar.gz.sha256
    sha256sum --check --strict compiler.tar.gz.sha256
    printf '%s  %s\n' "$TERLAN_CANDIDATE_PLAN_SHA256" "$plan" | sha256sum --check --strict
    tools=(Compile RunImage compiler.bin)
    tar -tzf compiler.tar.gz | cmp - <(printf '%s\n' "${tools[@]}" "$plan")
    tar -xOzf compiler.tar.gz -- "$plan" | cmp - "$plan"
    # Stream to fixed filenames. The archive cannot select output paths.
    mkdir native
    for name in "${tools[@]}"; do
        tar -xOzf compiler.tar.gz -- "$name" > "native/$name"
        test -s "native/$name"
    done
    chmod 700 native/Compile native/RunImage
    chmod 600 native/compiler.bin
)
# Reconstruct from the transfer before executing anything. This checkout
# has no seed archive and may not acquire one from another run.
seed=terlan-seed-linux-x86_64.tar.gz
bash compiler/pack_seed.sh "$stage/native" > "$build/$seed"
printf '%s  %s\n' "$TERLAN_BOOTSTRAP_SHA256" "$seed" > "$build/$seed.sha256"
(cd "$build" && sha256sum --check --strict "$seed.sha256")
ln -T -- "$stage/$plan" "$quality/$plan"
linked=true
mv -T -- "$stage/native" "$build/native"
# Recompute the complete plan, including the Git tree, sources and all
# three executable inputs. Never regenerate the transported reference.
bash scripts/ci/candidate_plan.sh verify-plan
bash compiler/test.sh handoff
bash compiler/test.sh release-consumer
sha256sum --check --strict "$build/candidate-plan.sha256"
printf '%s  %s\n' "$TERLAN_CANDIDATE_PLAN_SHA256" "$quality/$plan" | sha256sum --check --strict
printf '%s  %s\n' "$TERLAN_BOOTSTRAP_SHA256" "$seed" | cmp - "$build/$seed.sha256"
(cd "$build" && sha256sum --check --strict "$seed.sha256")
rm -r -- "$stage"
trap - EXIT
