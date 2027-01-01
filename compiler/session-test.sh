#!/usr/bin/env bash
# Test the application-scoped HTTP provider through every execution path.
set -euo pipefail
cd "$(dirname "$0")/.."
tools=$PWD/compiler/frontend/_build/native
exec 9<"$tools/../toolchain.lock"
flock -s 9
work=$(mktemp -d "${TMPDIR:-/tmp}/terlan-session.XXXXXXXX")
trap 'rm -r -- "$work"' EXIT
service=std/http/native
grant=(--allow-native "$service/session.catalog" "$work/session")
env -i "$tools/Compile" --build --target linux-x86_64-host --std std "$work/session" \
    compiler/vm/src "$service/session/Store.terl" "$service/Session.terls"

args=(--std std --coverage-threshold 100 --coverage-source std/http/Session.terl
    --coverage-source "$service/session/Store.terl")
sources=(std/http/SessionTest.terl "$service/session" compiler/programs/inputs/web/SessionActors.terl)
env -i "$tools/Compile" --build-tests --list "${args[@]}" "$work/tests.bin" "${sources[@]}" > "$work/discovery"
awk '$1 == "test" {print $2}' "$work/discovery" | sort > "$work/expected"
test "$(wc -l < "$work/expected")" = 9
env -i "$tools/Compile" --build-tests --target linux-x86_64-tests "${args[@]}" \
    --native-runtime "$PWD/compiler/vm/src" "${grant[@]}" "$work/tests" "${sources[@]}"
for mode in direct saved native; do
    case "$mode" in
        direct) run=("$tools/Compile" --test "${args[@]}"); end=("${sources[@]}") ;;
        saved) run=("$tools/RunImage" "$work/tests.bin"); end=(--) ;;
        native) run=("$work/tests"); end=(--) ;;
    esac
    echo "$mode"
    env -i "${run[@]}" "${grant[@]}" "${end[@]}" 2>&1 | tee "$work/$mode.log"
    awk '/ = ok$/ {print $(NF-2)}' "$work/$mode.log" | sort | diff -u "$work/expected" -
    grep -Eq '^coverage declarations=[1-9][0-9]* .*threshold=100' "$work/$mode.log"
    status=0
    env -i "${run[@]}" "${end[@]}" > "$work/denied" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[exec.native_access]' "$work/denied"
done
# Polling charges and the generated identities vary with the live provider.
# All nine entries must finish within the ordinary metered allowance.
for mode in direct saved; do
    grep -Eq '^executed=9 failed=0 .*trapped_steps=0 .*unmetered=0$' "$work/$mode.log"
done
env -i "$tools/RunImage" "$work/tests.bin" --schedulers 3 "${grant[@]}" -- 2>&1 | tee "$work/pool.log"
awk '/ = ok$/ {print $(NF-2)}' "$work/pool.log" | sort | diff -u "$work/expected" -

# Two disjoint grants give a deterministic barrier for cancellation.
binding=compiler/programs/inputs/bindings
mkdir "$work/control"
cat > "$work/control/helper" <<'WORKER'
#!/bin/bash
set -eu
dir=${0%/*}
while read -r verb serial op arg; do
    test "$verb" = call
    case "$op $arg" in
        'ZGVtby5lY2hv i:1')
            echo "$$" >> "$dir/accepted"
            read -r permit < "$dir/release"
            test "$permit" = resume
            result='ok_int 17' ;;
        'ZGVtby5lY2hv i:2')
            test "$(cat "$dir/accepted")" = "$$"
            result='ok_int 42' ;;
        'Y29udHJvbC53YWl0 ')
            until [[ -s "$dir/accepted" ]]; do /bin/sleep 0.01; done
            result='ok_bool true' ;;
        'Y29udHJvbC5yZWxlYXNl ')
            echo resume > "$dir/release"
            result='ok_bool true' ;;
        *) exit 1 ;;
    esac
    printf 'reply %s 1 %s\n' "$serial" "$result"
done
WORKER
chmod +x "$work/control/helper"
mkfifo "$work/control/release"
grant=(--allow-native "$binding/echo/service.catalog" "$work/control/helper"
       --allow-native "$binding/service/control.catalog" "$work/control/helper")
env -i "$tools/Compile" --build-tests --std std "$work/drop.bin" "$binding/service"
env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --std std \
    --native-runtime "$PWD/compiler/vm/src" "${grant[@]}" "$work/drop" "$binding/service"
for mode in direct saved native; do
    : > "$work/control/accepted"
    case "$mode" in
        direct) run=("$tools/Compile" --test --std std "${grant[@]}" "$binding/service") ;;
        saved) run=("$tools/RunImage" "$work/drop.bin" "${grant[@]}" --) ;;
        native) run=("$work/drop" "${grant[@]}" --) ;;
    esac
    timeout 15s env -i "${run[@]}" 2>&1 | tee "$work/$mode.drop"
    grep -Eq '(^| )cancellation_discards_the_reply_and_keeps_the_service = ok$' "$work/$mode.drop"
    test "$(wc -l < "$work/control/accepted")" = 1
done
