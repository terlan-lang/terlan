#!/usr/bin/env bash
# Keep this gate on the same pair as the rest of the calculus checks.
set -euo pipefail
source compiler/proof/execution.sh
tools=compiler/frontend/_build/native
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
tmp=$(mktemp -d)
cleanup() {
    local file
    for file in "$tmp"/*; do
        if [[ -f $file ]]; then unlink "$file"; fi
    done
    rmdir "$tmp"
}
trap cleanup EXIT
sources=(compiler/frontend/src compiler/vm/src compiler/calculus/spec/TypingSpec.terl)
"$tools/Compile" --build-tests --std std "$tmp/tests.bin" "${sources[@]}" compiler/calculus/spec/TypingSpecTest.terl
"$tools/RunImage" "$tmp/tests.bin" | tee "$tmp/results"
require_execution "$tmp/results" typing-spec 10
"$tools/Compile" --build --target linux-x86_64-host --std std "$tmp/check" "${sources[@]}" compiler/calculus/Spec.terls
"$tmp/check"
