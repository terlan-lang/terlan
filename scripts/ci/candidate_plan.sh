#!/usr/bin/env bash
# Run the repository's Terlan plan owner using this job's verified toolchain.
set -euo pipefail
case ${1:-} in
    plan|verify-plan|prepare-compiler) ;;
    *) exit 2 ;;
esac
[[ $# == 1 && ! -L target && ! -L target/quality ]]
build=compiler/frontend/_build
exec 8>> "$build/toolchain.lock"
flock -s 8
exec 7>> "$build/plan.lock"
flock 7
receipt=$build/candidate-plan.sha256
tools=$build/native
plan=target/quality/release-candidate-plan.json
output=target/quality/prepared-compiler
if [[ $1 != prepare-compiler ]]; then rm -f -- "$receipt"; fi
mkdir -p target/quality
work=$(mktemp -d target/quality/plan.XXXXXXXX)
trap 'rm -r -- "$work"' EXIT
sha256sum "$tools"/{Compile,RunImage,compiler.bin} > "$work/tools.sha256"
args=("$1")
if [[ $1 == prepare-compiler ]]; then
    # Check every byte against the pre-test receipt before invoking the tools.
    [[ -f $receipt && ! -L $receipt && -f $plan && ! -L $plan && ! -e $output && ! -L $output ]]
    { sha256sum "$plan"; cat "$work/tools.sha256"; } | cmp - "$receipt"
    # The seed that passed clean recovery must contain these exact tools.
    seed=$build/terlan-seed-linux-x86_64.tar.gz
    [[ -f $seed && ! -L $seed ]]
    bash compiler/pack_seed.sh "$tools" > "$work/seed.tar.gz"
    cmp "$seed" "$work/seed.tar.gz"
fi
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
test "$("$tools/Compile" --version)" = "terlc $version"
test "$("$tools/RunImage" --version)" = "terlan-vm $version"
env -i "$tools/Compile" --build --std std "$work/control.bin" \
    scripts/release_control/scripts/Release.terls scripts/release_control/src \
    scripts/self_validation/release_reports/src
env -i "$tools/RunImage" --emit-host "$work/control.bin" "$work/control"
args+=("$version")
if [[ $1 == prepare-compiler ]]; then args+=("$work"); fi
env -i PATH="$PATH" GITHUB_SHA="${GITHUB_SHA:-}" "$work/control" "${args[@]}" > "$work/canonical"
# Bind the receipt to the controller's rendering of the checked document.
cmp "$work/canonical" "$plan"
digest=$(sha256sum < "$work/canonical")
printf '%s  %s\n' "${digest%% *}" "$plan" > "$work/receipt"
cat "$work/tools.sha256" >> "$work/receipt"
sha256sum --check --strict --status "$work/receipt"
if [[ $1 == prepare-compiler ]]; then
    cmp "$work/receipt" "$receipt"
    mkdir "$work/result"
    mv "$work/compiler.tar.gz" "$work/result/"
    (cd "$work/result" && sha256sum compiler.tar.gz > compiler.tar.gz.sha256)
    mv -T -- "$work/result" "$output"
    if [[ -n ${GITHUB_OUTPUT:-} ]]; then
        read -r archive _ < "$output/compiler.tar.gz.sha256"
        bootstrap=$(sha256sum < "$work/seed.tar.gz")
        printf 'compiler_digest=%s\nplan_digest=%s\nbootstrap_digest=%s\n' \
            "$archive" "${digest%% *}" "${bootstrap%% *}" >> "$GITHUB_OUTPUT"
    fi
    exit 0
fi
mv -T -- "$work/receipt" "$receipt"
if [[ $1 == plan ]]; then cat "$work/canonical"; fi
