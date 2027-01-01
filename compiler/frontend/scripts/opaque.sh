#!/usr/bin/env bash
# Compare unused and reachable calls. Exercise return conversions through live entries.
set -euo pipefail
source compiler/proof/execution.sh
tools=compiler/frontend/_build/native
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
check_suite() {
    local log=$1 label=$2
    require_execution "$log" "opaque/$label" "${#tests[@]}"
    awk '/ = ok$/ {print $(NF-2)}' "$log" | LC_ALL=C sort |
        diff -u <(printf '%s\n' "${tests[@]}" | LC_ALL=C sort) -
}
# Give the compiler image its own output. A successful compiler entry
# counts once. The saved suite must separately execute every named test.
checked=()
check_image() {
    local label=$1 root=$2 diagnostic=${3:-} image=$tmp/$1.bin status=0
    local log=$tmp/$1-compiler
    timeout 90s "$tools/RunImage" --compiler-host "$tools/compiler.bin" --allow-create "$image" -- \
        --build-tests --std std "$image" "$root" >"$log" 2>&1 || status=$?
    if [[ -n $diagnostic ]]; then
        [[ $status == 80 && ! -e $image ]] || { cat "$log" >&2; exit 1; }
        require_execution "$log" "opaque/$label" 1 rejection
        # Compare the complete diagnostic, including the offending source range.
        grep -E ':[0-9]+:[0-9]+ \[[^]]+\]' "$log" | diff -u "$diagnostic" -
    else
        [[ $status == 0 && -s $image ]] || { cat "$log" >&2; exit 1; }
        require_execution "$log" "opaque/build/$label"
        "$tools/RunImage" "$image" >"$tmp/saved" 2>&1 || { cat "$tmp/saved" >&2; exit 1; }
        check_suite "$tmp/saved" "saved/$label"
    fi
    checked+=("$label")
}
require_pass() {
    if ! "$tools/Compile" --test --std std "$2" >"$tmp/output" 2>&1; then
        cat "$tmp/output" >&2
        exit 1
    fi
    check_suite "$tmp/output" "direct/$1"
    check_image "$1" "$2"
}
fixture=tests/language/opaque_admission/src
tests=(public_constructor_preserves_success only_constructor_body_can_wrap_the_representation)
require_pass original "$fixture"
# Arity belongs to linking. Even an unreferenced helper must fail before
# publishing an image. Reachability must leave the exact diagnostic intact.
cp -R "$fixture" "$tmp/signature"
owner=$tmp/signature/admission/Positive.terl
client=$tmp/signature/admission/PositiveTest.terl
printf '\npub bad(value: Int): Positive -> Positive(value, value).\n' >> "$owner"
line=$(wc -l < "$owner")
for state in unused used; do
    if [[ $state == used ]]; then
        sed -i 's/{Positive, admit}/{Positive, admit, bad}/' "$client"
        printf '\n@test pub check_bad(): Bool -> bad(0) == bad(0).\n' >> "$client"
    fi
    for mode in test build-tests; do
        args=("--$mode" --std std)
        if [[ $mode == build-tests ]]; then args+=("$tmp/rejected.bin"); fi
        rc=0
        "$tools/Compile" "${args[@]}" "$tmp/signature" > "$tmp/$state-$mode" 2>&1 || rc=$?
        test "$rc" = 80
        test ! -e "$tmp/rejected.bin"
        grep -F "$owner:$line:" "$tmp/$state-$mode" | grep -Fq '[call.arity] Expected 1 explicit argument, found 2'
        cmp "$tmp/unused-test" "$tmp/$state-$mode"
    done
    check_image "$state" "$tmp/signature" "$tmp/$state-test"
    echo "$state arity ok"
done
for probe in owner_read owner_return client_read client_return arity no_fallback; do
    cp -R "$fixture" "$tmp/$probe"
    owner=$tmp/$probe/admission/Positive.terl
    client=$tmp/$probe/admission/PositiveTest.terl
    file=$owner
    if [[ $probe == client_* ]]; then
        file=$client
    else
        sed -i 's/{Positive, admit}/{Positive, admit, attempt}/' "$client"
    fi
    expected='[lower.type]'
    case $probe in
        *_read)
            method='pub attempt(value: Positive): Int -> value.'
            test='case admit(1) { Ok(x) -> attempt(x) == 1; Err(_) -> false }.' ;;
        *_return)
            method='pub attempt(value: Int): Positive -> value.'
            test='Ok(attempt(0)) != admit(0).' ;;
        arity)
            method='pub attempt(value: Int): Positive -> Positive(value, value).'
            test='Ok(attempt(0)) != admit(0).'
            expected='[call.arity] Expected 1 explicit argument, found 2' ;;
        no_fallback)
            # A unary representation exists, but only a binary constructor is public.
            sed -i 's/(value: Int): Result/(value: Int, limit: Int): Result/; /pub admit/,$d' "$owner"
            sed -i '/^@test/,$d; s/{Positive, admit, attempt}/{Positive, attempt}/' "$client"
            method='pub attempt(value: Int): Positive -> Positive(value).'
            test='attempt(1) == attempt(1).'
            expected='[call.arity] Expected 2 explicit arguments, found 1' ;;
    esac
    printf '\n%s\n' "$method" >>"$file"
    line=$(wc -l <"$file")
    printf '\n@test\npub probe(): Bool -> %s\n' "$test" >>"$client"
    if [[ $probe == owner_read ]]; then
        tests+=(probe)
        require_pass "$probe" "$tmp/$probe"
    else
        rc=0
        "$tools/Compile" --test --std std "$tmp/$probe" >"$tmp/output" 2>&1 || rc=$?
        if [[ $rc != 80 ]] || ! grep -F "$file:$line:" "$tmp/output" | grep -Fq "$expected"; then
            cat "$tmp/output" >&2
            exit 1
        fi
        check_image "$probe" "$tmp/$probe" "$tmp/output"
    fi
    echo "$probe ok"
done
printf '%s\n' original unused used owner_read owner_return client_read client_return arity no_fallback >"$tmp/required"
printf '%s\n' "${checked[@]}" | diff -u "$tmp/required" -
echo "opaque cases=${#checked[@]} paths=2"
