#!/usr/bin/env bash
# Compare unused and reachable calls. Exercise return conversions through live entries.
set -euo pipefail
tools=compiler/frontend/_build/native
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
test_sources() {
    "$tools/Compile" --test --std std "$@" >"$tmp/output" 2>&1
}
require_pass() {
    if ! test_sources "$@" || ! grep -Eq "^executed=$count failed=0 " "$tmp/output"; then
        cat "$tmp/output" >&2
        exit 1
    fi
}
fixture=tests/language/opaque_admission/src
count=2
require_pass "$fixture"
grep -Fq 'public_constructor_preserves_success = ok' "$tmp/output"
grep -Fq 'only_constructor_body_can_wrap_the_representation = ok' "$tmp/output"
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
    code=lower.type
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
            code=call.arity ;;
        no_fallback)
            # A unary representation exists, but only a binary constructor is public.
            sed -i 's/(value: Int): Result/(value: Int, limit: Int): Result/; /pub admit/,$d' "$owner"
            sed -i '/^@test/,$d; s/{Positive, admit, attempt}/{Positive, attempt}/' "$client"
            method='pub attempt(value: Int): Positive -> Positive(value).'
            test='attempt(1) == attempt(1).'
            code=call.arity ;;
    esac
    printf '\n%s\n' "$method" >>"$file"
    line=$(wc -l <"$file")
    printf '\n@test\npub probe(): Bool -> %s\n' "$test" >>"$client"
    if [[ $probe == owner_read ]]; then
        count=3
        require_pass "$tmp/$probe"
        grep -Fq 'probe = ok' "$tmp/output"
    else
        rc=0
        test_sources "$tmp/$probe" || rc=$?
        if [[ $rc != 80 ]] || ! grep -F "$file:$line:" "$tmp/output" | grep -Fq "[$code]"; then
            cat "$tmp/output" >&2
            exit 1
        fi
    fi
    echo "$probe ok"
done
