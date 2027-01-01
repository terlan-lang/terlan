#!/usr/bin/env bash
# Compile and measure the same persistent blocks used by the VM. Leave
# only the complete report behind, including on an interrupted invocation.
set -euo pipefail
[[ $# == 0 && ${TERLAN_MANAGED_LIST_PROFILE_OUTPUT:-} == /* ]]
build=compiler/frontend/_build
exec 8< "$build/toolchain.lock"
flock -s 8
output=$TERLAN_MANAGED_LIST_PROFILE_OUTPUT
work=$(mktemp -d "${output%/*}/.list-profile.XXXXXXXX")
trap 'rm -r -- "$work"' EXIT
env -i "$build/native/Compile" --build --target linux-x86_64-host --std std "$work/profile" \
    compiler/vm/scripts/ProfileManagedList.terls \
    compiler/vm/src/vm/runtime/{ListBlock,ListProfile,ManagedList}.terl \
    scripts/self_validation/release_reports/src/release_reports/ManagedProfile.terl
env -i TERLAN_MANAGED_LIST_PROFILE_OUTPUT="$work/report" "$work/profile"
test -s "$work/report"
mv -T -- "$work/report" "$output"
