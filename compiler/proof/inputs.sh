#!/usr/bin/env bash
# Sourced by the two certificate gates. Keep their compiler, input
# measurements and producer invocation identical throughout each run.
source compiler/proof/execution.sh
tools=compiler/frontend/_build/native
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
fixture=tests/language/opaque_admission/src
modules=(compiler/frontend/src compiler/vm/src compiler/proof/src compiler/proof/support)
digest() { sha256sum "$1" | cut -d' ' -f1; }
snapshot() {
    (cd "$1" && find . -type f \( -name '*.terl' -o -name '*.terls' \) -print0 |
        LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1)
}
checker_inputs() {
    (snapshot compiler/frontend/src; snapshot compiler/vm/src; snapshot compiler/proof) |
        sha256sum | cut -d' ' -f1
}
inputs=$(checker_inputs)
source_id=$(snapshot "$fixture")
import_id=$(snapshot std)
echo "checker-inputs=$inputs sources=$source_id imports=$import_id"

build_image() {
    local root=$1 platform=$2 output=$3
    if [[ $runner == native ]]; then
        "$tools/Compile" --build-tests --std "$platform" "$output" "$root"
    else
        timeout 90s "$tools/RunImage" "$tools/compiler.bin" --allow-create "$output" -- \
            --build-tests --std "$platform" "$output" "$root" | tee "$tmp/producer"
        require_execution "$tmp/producer" "build/$(basename "$output")"
    fi
    test -s "$output"
}
