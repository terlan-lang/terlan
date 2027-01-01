#!/usr/bin/env bash
# Three separate checkouts exchange the plan and the prepared tools.
# Only the artifact service is simulated.
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -r -- "$work"' EXIT
cd "$repo"
mkdir "$work/producer" "$work/bin"
source scripts/ci/candidate_fixture.sh
commit_candidate_fixture "$repo" "$work/producer"
cd "$work/producer"
GITHUB_SHA=$(git rev-parse HEAD)
export GITHUB_SHA RUN_ID=73 RUN_ATTEMPT=2
git clone -q --local . "$work/consumer"
prepare() {
    cd "$work/$1"
    mkdir -p compiler/frontend/_build
    mkdir compiler/frontend/_build/native
    cp -p "$repo/compiler/frontend/_build/native/"{Compile,RunImage,compiler.bin} compiler/frontend/_build/native/
    ln -s "$repo/std" std
    echo /std >> .git/info/exclude
}
prepare producer
make --no-print-directory -o build ci-plan > "$work/rendered"
plan=target/quality/release-candidate-plan.json
cmp "$work/rendered" "$plan"
sha256sum --check --strict compiler/frontend/_build/candidate-plan.sha256
export FIXTURE_PLAN="$PWD/$plan"
cat > "$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
[[ $# == 7 && $* == "run download 73 --name "*" --dir "* ]]
case $5 in
    release-candidate-plan-73-2) ;;
    verified-compiler-linux-x86_64-73-2)
        mkdir "$7"
        cp "$FIXTURE_BUNDLE/"* "$7/"
        if [[ ${MUTATION:-} == extra ]]; then touch "$7/unknown"; fi
        exit 0 ;;
    verified-candidate-plan-73-2) mkdir "$7" ;;
    *) exit 2 ;;
esac
cp "$FIXTURE_PLAN" "$7/release-candidate-plan.json"
case ${MUTATION:-} in
    extra) touch "$7/another" ;;
    link) ln -sT "$FIXTURE_PLAN" "$7/link"; mv -T "$7/link" "$7/release-candidate-plan.json" ;;
esac
STUB
chmod +x "$work/bin/gh"
export PATH="$work/bin:$PATH"
prepare consumer
download() { bash scripts/ci/download_candidate_plan.sh; }
verify() { make --no-print-directory -o build ci-verify-plan; }
bundle() { bash scripts/ci/candidate_plan.sh prepare-compiler; }
reject() {
    if "$@" > "$work/rejected" 2>&1; then
        echo "Unexpected success for $*" >&2
        exit 1
    fi
}
RUN_ATTEMPT=1 reject download
RUN_ID=74 reject download
MUTATION=extra reject download
MUTATION='link' reject download
test ! -e "$plan"
download
reject download
cmp "$FIXTURE_PLAN" "$plan"
reject bundle
GITHUB_SHA=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa reject verify
test ! -e compiler/frontend/_build/candidate-plan.sha256
GITHUB_SHA='' verify
printf '\nversion = "invalid"\n' > Cargo.toml
reject verify
test ! -e compiler/frontend/_build/candidate-plan.sha256
git restore -- Cargo.toml
git checkout -q --detach
GITHUB_SHA='' reject verify
verify
sha256sum --check --strict compiler/frontend/_build/candidate-plan.sha256
tools=compiler/frontend/_build/native
output=target/quality/prepared-compiler
seed=terlan-seed-linux-x86_64.tar.gz
candidate=compiler/frontend/_build/$seed
reject bundle
bash compiler/pack_seed.sh "$tools" > "$work/seed"
ln -s "$work/seed" "$candidate"
reject bundle
rm -- "$candidate"
cp "$work/seed" "$candidate"
printf x >> "$candidate"
reject bundle
test ! -e "$output"
cp "$work/seed" "$candidate"
for name in Compile RunImage compiler.bin; do
    # ELF versions still agree when a byte is appended.
    printf x >> "$tools/$name"
    reject bundle
    test ! -e "$output"
    reject verify
    test ! -e compiler/frontend/_build/candidate-plan.sha256
    cp -p "$work/producer/$tools/$name" "$tools/$name"
    verify
done
GITHUB_SHA=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa reject bundle
test ! -e "$output"
GITHUB_OUTPUT="$work/outputs" bundle
reject bundle
(cd "$output" && sha256sum --check --strict compiler.tar.gz.sha256)
mkdir "$work/unpacked"
tar -xzf "$output/compiler.tar.gz" -C "$work/unpacked"
test "$(find "$work/unpacked" -mindepth 1 -printf x)" = xxxx
cmp "$work/unpacked/release-candidate-plan.json" "$FIXTURE_PLAN"
for name in Compile RunImage compiler.bin; do
    cmp "$tools/$name" "$work/unpacked/$name"
done
test -x "$work/unpacked/Compile"
test -x "$work/unpacked/RunImage"
test ! -x "$work/unpacked/compiler.bin"
mv "$output" "$work/first"
bundle
cmp "$work/first/compiler.tar.gz" "$output/compiler.tar.gz"
cmp "$work/first/compiler.tar.gz.sha256" "$output/compiler.tar.gz.sha256"
stat -c 'compiler_bundle_bytes=%s' "$output/compiler.tar.gz"
mv "$output" "$work/second"
(
    git clone -q --local "$work/producer" "$work/distribution"
    cd "$work/distribution"
    git checkout -q --detach
    ln -s "$repo/std" std
    echo /std >> .git/info/exclude
    export GITHUB_RUN_ID=$RUN_ID GITHUB_RUN_ATTEMPT=$RUN_ATTEMPT FIXTURE_BUNDLE="$work/first"
    test "$(wc -l < "$work/outputs")" = 3
    TERLAN_CANDIDATE_PLAN_SHA256=$(sed -n 's/^plan_digest=//p' "$work/outputs")
    TERLAN_COMPILER_SHA256=$(sed -n 's/^compiler_digest=//p' "$work/outputs")
    TERLAN_BOOTSTRAP_SHA256=$(sed -n 's/^bootstrap_digest=//p' "$work/outputs")
    export TERLAN_CANDIDATE_PLAN_SHA256 TERLAN_COMPILER_SHA256 TERLAN_BOOTSTRAP_SHA256
    printf '%s  %s\n' "$TERLAN_BOOTSTRAP_SHA256" "$work/seed" | sha256sum --check --strict
    transfer() { bash scripts/ci/download_compiler.sh; }
    admit() { bash scripts/ci/admit_compiler.sh; }
    GITHUB_RUN_ATTEMPT=1 reject transfer
    MUTATION=extra reject transfer
    MUTATION='link' reject transfer
    test ! -e target/quality/incoming
    transfer
    reject transfer
    TERLAN_CANDIDATE_PLAN_SHA256=$TERLAN_COMPILER_SHA256 reject admit
    TERLAN_COMPILER_SHA256=$TERLAN_CANDIDATE_PLAN_SHA256 reject admit
    TERLAN_BOOTSTRAP_SHA256='' reject admit
    TERLAN_BOOTSTRAP_SHA256=$TERLAN_COMPILER_SHA256 reject admit
    test ! -e compiler/frontend/_build
    test ! -e "$plan"
    archive=target/quality/incoming/tools/compiler.tar.gz
    printf x >> "$archive"
    (cd target/quality/incoming/tools && sha256sum compiler.tar.gz > compiler.tar.gz.sha256)
    reject admit
    cp "$FIXTURE_BUNDLE/"* target/quality/incoming/tools/
    test ! -e compiler/frontend/_build
    test ! -e "$plan"
    admit
    reject admit
    cmp "$work/seed" "$candidate"
    (cd compiler/frontend/_build && sha256sum --check --strict "$seed.sha256")
    cmp "$FIXTURE_PLAN" "$plan"
    for name in Compile RunImage compiler.bin; do
        cmp "$tools/$name" "$work/producer/$tools/$name"
    done
    for path in scripts/self_validation/TvmPackageInstallConsumer{.terls,Main.terl}; do
        cp "$path" "$work/pristine"
        printf '\n' >> "$path"
        reject verify
        mv "$work/pristine" "$path"
    done
    verify
)
# Matching plan and receipt alone cannot establish compiler/image parity.
# A trailing byte leaves the executable usable and changes its identity.
printf x >> "$tools/Compile"
make --no-print-directory -o build ci-plan > "$work/changed"
verify
reject bundle
grep -Fq 'staged image did not reproduce the candidate compiler' "$work/rejected"
test ! -e "$output"
cp -p "$work/producer/$tools/Compile" "$tools/Compile"
cp "$FIXTURE_PLAN" "$plan"
verify
printf ' ' >> "$plan"
reject bundle
test ! -e "$output"
reject sha256sum --check --strict compiler/frontend/_build/candidate-plan.sha256
reject verify
test ! -e compiler/frontend/_build/candidate-plan.sha256
cp "$FIXTURE_PLAN" "$plan"
sed -i 's/"publication_rebuilds": false/"publication_rebuilds": true/' "$plan"
reject verify
cp "$FIXTURE_PLAN" "$plan"
GITHUB_SHA=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa reject verify
printf '\n' >> compiler/frontend/tests/SuiteParity.terls
reject verify
git restore -- compiler/frontend/tests/SuiteParity.terls
printf '\n' >> Cargo.lock
reject verify
git -c user.email=fixture@example.invalid -c user.name=fixture commit -qam 'Change input'
GITHUB_SHA=$(git rev-parse HEAD)
reject verify
echo 'Exact candidate transfer and rejection controls passed'
