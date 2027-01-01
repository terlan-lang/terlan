#!/usr/bin/env bash
# Compare fresh outputs. The two compiler invocations share the VM and sources.
set -euo pipefail
source compiler/proof/execution.sh
tools=$PWD/compiler/frontend/_build/native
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
cases=compiler/calculus/fixtures
bad=tests/fixtures/calculus
frontend=compiler/frontend/tests/frontend
sources=(compiler/frontend/src compiler/vm/src compiler/proof/src compiler/calculus/src compiler/calculus/Check.terls)
snapshot() {
    find compiler/{frontend/src,vm/src,proof/src,calculus,programs/inputs/platform} "$bad" \
        "$frontend/fixtures" "$frontend/linking/ReceiverDemandTest.terl" \
        "$frontend"/runtime/{ArrayWidth,RefutableBinding}Test.terl std \
        -type f \( -name '*.terl' -o -name '*.terls' \) -print0 |
        LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1
}
inputs=$(snapshot)
echo "calculus inputs=$inputs mode=test target=terlan-vm"
"$tools/Compile" --build --target linux-x86_64-host --std std "$tmp/check" "${sources[@]}"
"$tools/Compile" --build --std std "$tmp/check.bin" "${sources[@]}"
sha256sum "$tools"/{Compile,compiler.bin,RunImage} "$tmp/check" "$tmp/check.bin"

# Every invalid program must fail during compilation, before an image exists.
reject() {
    local name=$1 reason=$2 file=$bad/$1.terl image=$tmp/$runner-$1.bin rc=0
    local -a grant=()
    if [[ $runner == image ]]; then grant=(--allow-create "$image" --); fi
    timeout 90s "${producer[@]}" "${grant[@]}" --build-tests --std std "$image" "$file" >"$tmp/error" 2>&1 || rc=$?
    cat "$tmp/error"
    [[ $rc == 80 && ! -e $image ]]
    if [[ $runner == image ]]; then require_execution "$tmp/error" "$runner/$name" 1 rejection; fi
    grep -Fq "$file:$reason" "$tmp/error"
    rejected+=("$name")
}

build() {
    local label=$1 file=$2 image=$tmp/$runner-$1.bin
    local -a grant=()
    if [[ $runner == image ]]; then grant=(--allow-create "$image" --); fi
    timeout 90s "${producer[@]}" "${grant[@]}" --build-tests --std std "$image" "$file" | tee "$tmp/build"
    if [[ $runner == image ]]; then
        require_execution "$tmp/build" "build/$label"
        cmp "$tmp/native-$label.bin" "$image"
    fi
    test -s "$image"
    sha256sum "$file" "$image"
}

accept() {
    local label=$1 file=$cases/${1}Test.terl image=$tmp/$runner-$1.bin
    shift
    build "$label" "$file"
    "$tools/RunImage" "$image" | tee "$tmp/run"
    require_execution "$tmp/run" "$runner/$label" "$#"
    printf '%s\n' "$@" | diff -u - <(sed -n 's/ = ok$//p' "$tmp/run")
    passed=$((passed + $#))
    if [[ $label == Optional || $label == Residual ]]; then return; fi
    timeout 90s "${checker[@]}" "$label" "$file" "$image" | tee "$tmp/report"
    if [[ $runner == image ]]; then require_execution "$tmp/report" "check/$label"; fi
    [[ $(grep -Fxc 'calculus checks passed' "$tmp/report") == 1 ]]
    grep -Fq "case=$label address=" "$tmp/report"
    checked+=("$label")
}

# Change the argument to a dynamic read. A static rejection or a Boolean
# failure must never count as the specified runtime bounds failure.
bounds() {
    local rc=0
    build Bounds "$tmp/ArrayTest.terl"
    "$tools/RunImage" "$tmp/$runner-Bounds.bin" >"$tmp/run" 2>&1 || rc=$?
    cat "$tmp/run"
    [[ $rc == 80 && $(grep -c '^executed=' "$tmp/run") == 1 ]]
    grep -Fq 'read_index [exec.index]' "$tmp/run"
    grep -Eq '^executed=1 failed=1 completed_steps=0 .* trapped_steps=[1-9][0-9]* .* unmetered=0$' "$tmp/run"
}

sed 's/23], 1)/23], 2)/' "$cases/ArrayTest.terl" >"$tmp/ArrayTest.terl"
for runner in native image; do
    if [[ $runner == native ]]; then
        producer=("$tools/Compile")
        checker=("$tmp/check")
    else
        producer=("$tools/RunImage" "$tools/compiler.bin")
        checker=("$tools/RunImage" "$tmp/check.bin" --)
    fi
    passed=0
    rejected=()
    checked=()
    accept Pattern false_guard_restores_outer_binding
    accept Binding propagate_original_error
    accept Residual restricted_payload_preserves_both_tags first_mismatch_wins mismatch_skips_the_continuation
    accept Closure capture_survives_tail_calls
    accept Polymorphism specialize
    accept Abstract keep_abstract_argument
    accept Array read_index
    accept Size resolve_width
    accept Evidence selects_named_field
    bounds
    reject PartialScalar '5:5 [lower.exhaustive]'
    reject MissingErr '7:5 [lower.exhaustive]'
    reject GuardedOk '7:5 [lower.exhaustive]'
    reject WrongTag '10:9 [lower.pattern]'
    reject WrongArity '10:9 [lower.pattern]'
    reject EscapedCapture '9:23 [lower.binding]'
    reject BadErrorType '6:5 [lower.type]'
    reject BadResidual '6:5 [lower.type]'
    reject BadLet '6:5 [lower.pattern]'
    reject WrongKind '23:5 [lower.call]'
    reject WitnessEscape '10:71 [lower.type]'
    reject WidthAsType '6:23 [lower.form]'
    reject WidthConflict '6:35 [lower.type]'
    reject WidthElement '6:41 [lower.type]'
    reject WidthKind '6:31 [lower.generic]'
    reject WidthMismatch '6:33 [lower.type]'
    reject WidthNegative '3:48 [lower.type]'
    reject WidthNotConst '6:31 [lower.generic]'
    reject WidthTypeArgument '6:27 [lower.generic]'
    reject WidthUnbound '3:4 [lower.form]'
    reject WrongWidth '6:30 [lower.type]'
    reject StaticBound '3:36 [lower.type]'
    reject NegativeBound '3:36 [lower.type]'
    reject MissingField '9:5 [lower.generic]'
    [[ $passed == 11 && ${#rejected[@]} == 24 ]]
    [[ ${checked[*]} == 'Pattern Binding Closure Polymorphism Abstract Array Size Evidence' ]]
    # Keep the cold import and effect checks alongside the staged replay.
    accept Optional option_can_change_its_success_type
    accept Host reads_launch
    reject ImpureRead '7:29 [effect.pure]'
    [[ $passed == 13 && ${#rejected[@]} == 25 && ${checked[8]} == Host ]]
    echo "calculus producer=$runner tests=$passed rejected=${#rejected[@]} mutations=${#checked[@]} index_traps=1"
done

# Exercise the binding and pattern programs as emitted machine code too.
"$tools/Compile" --build-tests --target linux-x86_64-tests --std std "$tmp/bindings" \
    "$cases"/{Binding,Optional,Residual,Pattern}Test.terl
"$tmp/bindings" | tee "$tmp/native"
[[ $(grep -c ' = ok$' "$tmp/native") == 6 ]]

# The staged tests also run on the native and VM-hosted frontend.
# Pass the directory of this run's artifacts to PlatformTest.
(
    cd compiler/frontend
    suite=(src ../vm/src ../proof/src/verification/Artifact.terl
        tests/frontend/fixtures tests/frontend/linking/ReceiverDemandTest.terl
        tests/frontend/runtime/{ArrayWidth,RefutableBinding}Test.terl
        ../calculus/src ../calculus/{DataForms,Mailbox,Platform,Resolution}Test.terl)
    "$tools/Compile" --build-tests --target linux-x86_64-tests --std ../../std "$tmp/frontend" "${suite[@]}"
    "$tools/Compile" --build-tests --list --std ../../std "$tmp/frontend.bin" "${suite[@]}" > "$tmp/discovery"
    sed -n 's/^test //p' "$tmp/discovery" > "$tmp/expected"
    count=$(wc -l < "$tmp/expected")
    [[ $count -ge 19 ]]
    sha256sum "$tmp/frontend" "$tmp/frontend.bin"
    "$tmp/frontend" "$tmp" | tee "$tmp/host"
    "$tools/RunImage" "$tmp/frontend.bin" -- "$tmp" | tee "$tmp/guest"
    require_execution "$tmp/guest" frontend "$count"
    for log in host guest; do
        awk '/ = ok$/ {print $(NF-2)}' "$tmp/$log" | diff -u "$tmp/expected" -
        grep -Fq 'forwarding_on_a_local_sum_keeps_scalar_helpers_deferred = ok' "$tmp/$log"
        grep -Fq 'optional_payload_can_change_after_staged_linking = ok' "$tmp/$log"
        grep -Fq 'argument_count_distinguishes_the_launch_from_a_constant = ok' "$tmp/$log"
        grep -Fq 'pure_declarations_cannot_read_the_launch = ok' "$tmp/$log"
        grep -Fq 'pending_reference_fails_at_its_own_node_after_resume = ok' "$tmp/$log"
        grep -Fq 'literal_order_survives_list_construction_and_tuple_comparison = ok' "$tmp/$log"
        grep -Fq 'a_list_of_strings_rejects_an_integer = ok' "$tmp/$log"
        grep -Fq 'fifo_survives_suspension_but_reordering_changes_the_result = ok' "$tmp/$log"
        grep -Fq 'mailbox_payload_must_match_the_channel = ok' "$tmp/$log"
    done
)
[[ $inputs == "$(snapshot)" ]]
echo "calculus native_bindings=6 staged_tests=$(wc -l < "$tmp/expected") frontend_paths=2"
