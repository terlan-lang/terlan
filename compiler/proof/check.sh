#!/usr/bin/env bash
# Each process links and lowers the selected sources itself. The checker
# also calls the original VM function to reproduce each reported witness.
set -euo pipefail
source compiler/proof/execution.sh
tools=compiler/frontend/_build/native
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
fixture=tests/language/opaque_admission/src
guest=("$tools/RunImage" "$tools/compiler.bin")
modules=(compiler/frontend/src compiler/vm/src compiler/proof/src)
sources=("${modules[@]}" compiler/proof/Verify.terls)
audit=("${modules[@]}" compiler/proof/AuditTest.terls)
tracked=("${sources[@]}" compiler/proof/{AuditTest,EvidenceTest}.terls "$fixture" std)
snapshot() {
    find "$@" -type f \( -name '*.terl' -o -name '*.terls' \) -print0 |
        LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1
}
inputs=$(snapshot "${tracked[@]}")
echo "contract=signed-positive/v1 mode=test source-set=$inputs"
"$tools/Compile" --build --target linux-x86_64-host --std std "$tmp/verify" "${sources[@]}"
"$tools/Compile" --build --std std "$tmp/verify.bin" "${sources[@]}"
"$tools/Compile" --build --target linux-x86_64-host --std std "$tmp/audit" "${audit[@]}"
"$tools/Compile" --build --std std "$tmp/audit.bin" "${audit[@]}"
sha256sum "$tools/Compile" "$tools/RunImage" "$tools/compiler.bin" "$tmp/verify" "$tmp/verify.bin" "$tmp/audit" "$tmp/audit.bin"
"$tools/Compile" --run --std std compiler/frontend/src compiler/vm/src compiler/proof/src \
    compiler/proof/EvidenceTest.terls -- "$fixture" | tee "$tmp/controls"
grep -Fxq 'rejected=8 intact=1 invalid_ranges=4' "$tmp/controls"
require_execution "$tmp/controls" 'evidence controls'

required=(original wrong_declaration stale guard threshold threshold_payload splits_positive payload
    negative_input second_guard negative constant minimum maximum only_errors arithmetic unsupported_call
    priority reversed unconditional_constant unconditional_input guard_limit last_guard over_limit
    shadowed_limit shadowed_last shadowed_over_limit rename swapped pruned lookalike)
completed=()
audits=()

# Re-open the exact image used for the verdict. The test driver freezes
# the decoded subject and changes only the proposed reasoning about it.
audit_case() {
    local runner=$1 variant=$2 root=$3 artifact=$4 expected
    local -a command
    case $variant in
        original) expected='original subject edges range operand proof' ;;
        guard) expected='guard kernel-accepted zero-premise unsafe-premise' ;;
        threshold) expected='threshold operands minimum zero one maximum' ;;
        payload) expected='payload literal-zero unsafe-premise' ;;
        priority) expected='priority first-match' ;;
        *) return 0 ;;
    esac
    if [[ $runner == native ]]; then
        command=("$tmp/audit")
    else
        command=("$tools/RunImage" "$tmp/audit.bin" --)
    fi
    if ! timeout 90s "${command[@]}" "$root" "$artifact" "$variant" >"$tmp/review" 2>&1 ||
        [[ $(grep -Fxc "$expected" "$tmp/review") != 1 ]]; then
        echo "$runner $variant failed the translation audit" >&2
        cat "$tmp/review" >&2
        exit 1
    fi
    if [[ $runner == image ]]; then require_execution "$tmp/review" "audit/$variant"; fi
    echo "audit $runner $expected"
    audits+=("$runner/$variant")
}

run_case() {
    local variant=$1 root=$2 expected=$3 status=$4 symbol=${5:-Positive} runner rc before artifact digest trace
    local -a command
    before=$(cd "$root" && snapshot .)
    for runner in native image; do
        if [[ $runner == native ]]; then
            command=("$tmp/verify")
        else
            command=("$tools/RunImage" "$tmp/verify.bin" --)
        fi
        artifact=$tmp/$runner-$variant.bin
        if [[ $variant == stale ]]; then
            artifact=$tmp/$runner-original.bin
        elif [[ $runner == native ]]; then
            "$tools/Compile" --build-tests --std std "$artifact" "$root"
        else
            timeout 90s "${guest[@]}" --allow-create "$artifact" -- --build-tests --std std "$artifact" "$root" |
                tee "$tmp/producer"
            require_execution "$tmp/producer" "build/$variant"
        fi
        test -s "$artifact"
        digest=$(sha256sum "$artifact" | cut -d' ' -f1)
        rc=0
        timeout 90s "${command[@]}" "$root" admission Positive "$symbol" "$artifact" >"$tmp/output" 2>&1 || rc=$?
        if [[ $rc != "$status" ]] || ! grep -Fxq "$expected" "$tmp/output" ||
            [[ $(grep -Ec '^(verified|refuted|unverified|vacuous) ' "$tmp/output") != 1 ]]; then
            echo "$runner $variant expected $status $expected, got $rc" >&2
            cat "$tmp/output" >&2
            exit 1
        fi
        # On every negative verdict Verify.terls deliberately fails its final assertion.
        if [[ $runner == image ]]; then
            if [[ $status == 80 ]]; then
                require_execution "$tmp/output" "verify/$variant" 1 assertion
            else
                require_execution "$tmp/output" "verify/$variant"
            fi
        fi
        trace=""
        if [[ $expected != unverified* ]]; then
            trace=$(grep -E '^subject=[0-9]+/[0-9]+ contract=signed-positive/v1 arms=[0-9]+ N=\S+ Z=\S+ P=\S+$' "$tmp/output")
            case $variant in
                original|threshold) [[ $trace == *' arms=2 N=0/Err/x Z=0/Err/x P=1/Ok/x' ]] ;;
                guard) [[ $trace == *' arms=2 N=0/Err/x Z=1/Ok/x P=1/Ok/x' ]] ;;
                payload|threshold_payload) [[ $trace == *' arms=2 N=0/Err/x Z=0/Err/x P=1/Ok/0' ]] ;;
                negative_input) [[ $trace == *' arms=3 N=0/Ok/x Z=1/Err/x P=2/Ok/x' ]] ;;
                second_guard) [[ $trace == *' arms=3 N=0/Err/x Z=1/Ok/0 P=2/Ok/x' ]] ;;
                priority) [[ $trace == *' arms=3 N=0/Err/x Z=0/Err/x P=2/Ok/x' ]] ;;
                unconditional_constant) [[ $trace == *' arms=1 N=0/Ok/1 Z=0/Ok/1 P=0/Ok/1' ]] ;;
                unconditional_input) [[ $trace == *' arms=1 N=0/Ok/x Z=0/Ok/x P=0/Ok/x' ]] ;;
                guard_limit|shadowed_limit) [[ $trace == *' arms=17 N=0/Err/x Z=15/Err/x P=16/Ok/x' ]] ;;
                last_guard|shadowed_last) [[ $trace == *' arms=17 N=0/Err/x Z=15/Ok/0 P=16/Ok/x' ]] ;;
            esac
        fi
        audit_case "$runner" "$variant" "$root" "$artifact"
        [[ $(sha256sum "$artifact" | cut -d' ' -f1) == "$digest" ]]
        echo "$runner $variant source=$before image=$digest $trace $expected"
        completed+=("$runner/$variant")
    done
    [[ $(cd "$root" && snapshot .) == "$before" ]]
}
run_case original "$fixture" 'verified input=1 payload=1' 0
run_case wrong_declaration "$fixture" 'unverified extraction' 80 Missing
# Mutate one working path repeatedly so a path-only cache cannot pass.
root=$tmp/src
cp -R "$fixture" "$root"
owner=$root/admission/Positive.terl
mutate() {
    local from=$1 to=$2
    [[ $(grep -Fc "$from" "$fixture/admission/Positive.terl") == 1 ]]
    sed "s|$from|$to|" "$fixture/admission/Positive.terl" >"$owner"
    if cmp -s "$owner" "$fixture/admission/Positive.terl"; then exit 1; fi
}
mutate 'value <= 0' 'value < 0'
run_case stale "$root" 'unverified extraction' 80
run_case guard "$root" 'refuted input=0 payload=0' 80
mutate 'value <= 0' 'value < 1'
run_case threshold "$root" 'verified input=1 payload=1' 0
sed -i 's/Ok(Positive(value))/Ok(Positive(0))/' "$owner"
run_case threshold_payload "$root" 'refuted input=1 payload=0' 80
mutate 'value <= 0' 'value <= 1'
run_case splits_positive "$root" 'unverified extraction' 80
mutate 'Ok(Positive(value))' 'Ok(Positive(0))'
run_case payload "$root" 'refuted input=1 payload=0' 80
mutate 'value <= 0 -> Err(value);' 'value < 0 -> Ok(Positive(value)); value <= 0 -> Err(value);'
run_case negative_input "$root" 'refuted input=-1 payload=-1' 80
mutate 'value <= 0 -> Err(value);' 'value < 0 -> Err(value); value <= 0 -> Ok(Positive(0));'
run_case second_guard "$root" 'refuted input=0 payload=0' 80
mutate 'Ok(Positive(value))' 'Ok(Positive(-1))'
run_case negative "$root" 'refuted input=1 payload=-1' 80
mutate 'Ok(Positive(value))' 'Ok(Positive(1))'
run_case constant "$root" 'verified input=1 payload=1' 0
mutate 'Ok(Positive(value))' 'Ok(Positive(-9223372036854775808))'
run_case minimum "$root" 'refuted input=1 payload=-9223372036854775808' 80
mutate 'Ok(Positive(value))' 'Ok(Positive(9223372036854775807))'
run_case maximum "$root" 'verified input=1 payload=9223372036854775807' 0
mutate 'Ok(Positive(value))' 'Err(value)'
run_case only_errors "$root" 'vacuous no-success' 80
mutate 'Ok(Positive(value))' 'Ok(Positive(value + 1))'
run_case arithmetic "$root" 'unverified extraction' 80
mutate 'Ok(Positive(value))' 'Ok(Positive(identity(value)))'
printf '\nidentity(n: Int): Int -> n.\n' >>"$owner"
run_case unsupported_call "$root" 'unverified extraction' 80
mutate 'value <= 0 -> Err(value);' 'value <= 0 -> Err(value); value <= 0 -> Ok(Positive(0));'
run_case priority "$root" 'verified input=1 payload=1' 0
mutate 'value <= 0 -> Err(value);' 'value <= 0 -> Ok(Positive(0)); value <= 0 -> Err(value);'
run_case reversed "$root" 'refuted input=0 payload=0' 80
# The contract constrains the actual payload even when the body has no guard.
sed '/^        if {$/,/^        }$/c\        Ok(Positive(1))' "$fixture/admission/Positive.terl" >"$owner"
run_case unconditional_constant "$root" 'verified input=1 payload=1' 0
sed -i 's/Ok(Positive(1))/Ok(Positive(value))/' "$owner"
run_case unconditional_input "$root" 'refuted input=0 payload=0' 80

# Only the sixteenth guard can select zero. The first selects every
# negative input. A seventeenth guard exceeds the extraction bound.
prefix=$(printf 'value < 0 -> Err(value); %.0s' {1..15})
mutate 'value <= 0 -> Err(value);' "${prefix}value <= 0 -> Err(value);"
run_case guard_limit "$root" 'verified input=1 payload=1' 0
mutate 'value <= 0 -> Err(value);' "${prefix}value <= 0 -> Ok(Positive(0));"
run_case last_guard "$root" 'refuted input=0 payload=0' 80
mutate 'value <= 0 -> Err(value);' "${prefix}value <= 0 -> Err(value); value <= 0 -> Err(value);"
run_case over_limit "$root" 'unverified extraction' 80

# Keep both client tests. The first guard shadows every wrapped zero in
# the middle, but the verifier must still extract each arm in one run.
prefix="value < 0 -> Err(value); $(printf 'value < 0 -> Ok(Positive(0)); %.0s' {1..14})"
mutate 'value <= 0 -> Err(value);' "${prefix}value <= 0 -> Err(value);"
run_case shadowed_limit "$root" 'verified input=1 payload=1' 0
mutate 'value <= 0 -> Err(value);' "${prefix}value <= 0 -> Ok(Positive(0));"
run_case shadowed_last "$root" 'refuted input=0 payload=0' 80
mutate 'value <= 0 -> Err(value);' "${prefix}value < 0 -> Ok(Positive(0)); value <= 0 -> Err(value);"
run_case shadowed_over_limit "$root" 'unverified extraction' 80

sed 's/value/amount/g' "$fixture/admission/Positive.terl" >"$owner"
run_case rename "$root" 'verified input=1 payload=1' 0
mutate 'value <= 0' '0 >= value'
run_case swapped "$root" 'unverified extraction' 80
cp -R "$fixture" "$tmp/pruned"
cat > "$tmp/pruned/admission/PositiveTest.terl" <<'TERLAN'
module admission.PositiveTest.
@test pub independent(): Bool -> true.
TERLAN
run_case pruned "$tmp/pruned" 'unverified extraction' 80
cp -R "$fixture" "$tmp/lookalike"
sed -i 's/import std.core.Result/import admission.Result/' "$tmp"/lookalike/admission/*.terl
cat > "$tmp/lookalike/admission/Result.terl" <<'TERLAN'
module admission.Result.
pub type Ok[T](value: T).
pub type Err[E](reason: E).
pub type Result[T, E] = Ok[T] | Err[E].
TERLAN
run_case lookalike "$tmp/lookalike" 'unverified extraction' 80
for variant in "${required[@]}"; do
    printf '%s\n' "native/$variant" "image/$variant"
done > "$tmp/required"
printf '%s\n' "${completed[@]}" | diff -u "$tmp/required" -
for variant in original guard threshold payload priority; do
    printf '%s\n' "native/$variant" "image/$variant"
done > "$tmp/required-audits"
printf '%s\n' "${audits[@]}" | diff -u "$tmp/required-audits" -
echo "translation audits=${#audits[@]}"
echo "constructor checks=${#completed[@]}"
[[ $(snapshot "${tracked[@]}") == "$inputs" ]]
