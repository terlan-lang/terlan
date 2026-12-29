#!/usr/bin/env bash
# Each producer supplies its own image. Keep the two checker runs independent.
set -euo pipefail
source compiler/proof/execution.sh
tools=compiler/frontend/_build/native
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cases=compiler/proof/fixtures
rejected=tests/fixtures/proof
suite=${1:-correspondence}
case $suite in
    correspondence) driver=CorrespondenceTest ;;
    fusion) driver=FusionTest ;;
    *) exit 2 ;;
esac
sources=(compiler/frontend/src compiler/vm/src compiler/proof/src "compiler/proof/$driver.terls")
snapshot() {
    find "${sources[@]}" "$cases" "$rejected" std -type f \( -name '*.terl' -o -name '*.terls' \) -print0 |
        LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1
}
inputs=$(snapshot)
echo "$suite inputs=$inputs mode=test target=terlan-vm"
"$tools/Compile" --build --target linux-x86_64-host --std std "$tmp/check" "${sources[@]}"
"$tools/Compile" --build --std std "$tmp/check.bin" "${sources[@]}"
sha256sum "$tools"/{Compile,compiler.bin,RunImage} "$tmp/check" "$tmp/check.bin"

sed 's/let x = 11; x/let renamed = 11; renamed/' "$cases/ScopeTest.terl" >"$tmp/ScopeTest.terl"
sed 's/true ->/false ->/g' "$cases/PriorityTest.terl" >"$tmp/PriorityTest.terl"
sed 's/let x = 1;/let x = 0;/' "$cases/BoundaryTest.terl" >"$tmp/BoundaryTest.terl"
build() {
    local label=$1 file=$2 image=$tmp/$runner-$1.bin
    local -a grant=()
    if [[ $runner == image ]]; then grant=(--allow-create "$image" --); fi
    timeout 90s "${producer[@]}" "${grant[@]}" --build-tests --std std "$image" "$file" | tee "$tmp/producer"
    if [[ $runner == image ]]; then require_execution "$tmp/producer" "$suite/build/$label"; fi
    test -s "$image"
    sha256sum "$file" "$image"
    local status=0
    "$tools/RunImage" "$image" > "$tmp/out" 2>&1 || status=$?
    cat "$tmp/out"
    if [[ $label == failure ]]; then
        [[ $status == 80 ]]
        require_execution "$tmp/out" "$suite/$runner/$label" 1 arithmetic
    else
        [[ $status == 0 ]]
        require_execution "$tmp/out" "$suite/$runner/$label"
    fi
    completed+=("$runner/build/$label")
}

verify() {
    local label=$1 file=$2
    shift 2
    timeout 90s "${checker[@]}" "$label" "$file" "$tmp/$runner-$label.bin" "$@" | tee "$tmp/result"
    [[ $(grep -Fxc "$suite checks passed" "$tmp/result") == 1 ]]
    if [[ $runner == image ]]; then require_execution "$tmp/result" "$suite/check/$label"; fi
    echo "$suite producer=$runner case=$label"
    completed+=("$runner/check/$label")
}

reject() {
    local name=$1 reason=$2 status=0
    local -a separator=()
    if [[ $runner == image ]]; then separator=(--); fi
    timeout 90s "${producer[@]}" "${separator[@]}" --test --std std "$rejected/$name.terl" >"$tmp/error" 2>&1 || status=$?
    cat "$tmp/error"
    [[ $status == 80 ]]
    if [[ $runner == image ]]; then require_execution "$tmp/error" "$suite/$name" 1 rejection; fi
    grep -Fq "$name.terl:$reason" "$tmp/error"
    completed+=("$runner/reject/$name")
}

completed=()
for runner in native image; do
    if [[ $runner == native ]]; then
        producer=("$tools/Compile")
        checker=("$tmp/check")
    else
        producer=("$tools/RunImage" "$tools/compiler.bin")
        checker=("$tools/RunImage" "$tmp/check.bin" --)
    fi
    if [[ $suite == fusion ]]; then
        build shadow "$cases/ScopeTest.terl"
        build boundary "$cases/BoundaryTest.terl"
        build failure "$tmp/BoundaryTest.terl"
        build lazy "$cases/LazyTest.terl"
        verify shadow "$cases/ScopeTest.terl"
        verify boundary "$cases/BoundaryTest.terl"
        verify failure "$tmp/BoundaryTest.terl"
        verify lazy "$cases/LazyTest.terl"
        continue
    fi
    build shadow "$cases/ScopeTest.terl"
    build rename "$tmp/ScopeTest.terl"
    build priority "$cases/PriorityTest.terl"
    build failure "$tmp/PriorityTest.terl"
    build lazy "$cases/LazyTest.terl"
    build unsupported "$cases/OtherTest.terl"
    verify shadow "$cases/ScopeTest.terl" "$tmp/ScopeTest.terl" "$tmp/$runner-rename.bin"
    verify priority "$cases/PriorityTest.terl"
    verify failure "$tmp/PriorityTest.terl"
    verify lazy "$cases/LazyTest.terl"
    verify unsupported "$cases/OtherTest.terl"
    reject DuplicateLocal '6:9 [binding.same_region]'
    reject DuplicateParameter '3:28 [binding.same_region]'
    reject EscapedLocal '6:5 [lower.type]'
    reject WrongOperand '6:5 [lower.type]'
    reject MixedResults '5:34 [lower.type]'
    reject WrongGuard '5:10 [lower.condition]'
    reject MissingFallback '5:5 [lower.condition]'
done
for runner in native image; do
    if [[ $suite == fusion ]]; then
        printf '%s\n' "$runner"/{build,check}/{shadow,boundary,failure,lazy}
        continue
    fi
    printf '%s\n' "$runner"/build/{shadow,rename,priority,failure,lazy,unsupported}
    printf '%s\n' "$runner"/check/{shadow,priority,failure,lazy,unsupported}
    printf '%s\n' "$runner"/reject/{DuplicateLocal,DuplicateParameter,EscapedLocal,WrongOperand,MixedResults,WrongGuard,MissingFallback}
done >"$tmp/required"
printf '%s\n' "${completed[@]}" | diff -u "$tmp/required" -
[[ "$inputs" == "$(snapshot)" ]]
echo "$suite cases=${#completed[@]}"
