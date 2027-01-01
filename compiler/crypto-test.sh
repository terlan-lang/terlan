#!/usr/bin/env bash
# Exercise every named crypto operation, including grant denial, from Terlan.
set -euo pipefail
cd "$(dirname "$0")/.."
tools=$PWD/compiler/frontend/_build/native
exec 9<"$tools/../toolchain.lock"
flock -s 9
work=$(mktemp -d "${TMPDIR:-/tmp}/terlan-crypto.XXXXXXXX")
trap 'rm -r -- "$work"' EXIT
export CARGO_TARGET_DIR="$work/target" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --locked --offline -j2 -p terlan-crypto-native --bin terlan-crypto
helper=$CARGO_TARGET_DIR/debug/terlan-crypto
dir=$PWD/std/crypto/native

# A launch admits one helper per namespace. Compose both policies explicitly.
cmp <(head -1 "$dir/aead.catalog") <(head -1 "$dir/password.catalog")
cat "$dir/aead.catalog" > "$work/crypto.catalog"
tail -n +2 "$dir/password.catalog" >> "$work/crypto.catalog"
grant=(--allow-native "$work/crypto.catalog" "$helper")
sources=(std/crypto/{Aead,Password}Test.terl)
args=(--std std --coverage-threshold 100 --coverage-source std/crypto/Aead.terl
    --coverage-source std/crypto/Password.terl)
env -i "$tools/Compile" --build-tests --list "${args[@]}" "$work/tests.bin" "${sources[@]}" > "$work/discovery"
awk '$1 == "test" {print $2}' "$work/discovery" > "$work/expected"
grep -Fxq authenticated_envelopes "$work/expected"
grep -Fxq password_round_trip "$work/expected"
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
    awk '/ = ok$/ {print $(NF-2)}' "$work/$mode.log" | diff -u "$work/expected" -
    grep -Eq '^coverage declarations=5 .*covered=5( |$)' "$work/$mode.log"
    for policy in absent aead password; do
        restricted=()
        if [[ $policy != absent ]]; then
            restricted=(--allow-native "$dir/$policy.catalog" "$helper")
        fi
        status=0
        env -i "${run[@]}" "${restricted[@]}" "${end[@]}" > "$work/denied" 2>&1 || status=$?
        if [[ $status != 80 ]] || ! grep -Fq '[exec.native_access]' "$work/denied"; then
            echo "$mode unexpected outcome for $policy grant, exit $status" >&2
            cat "$work/denied" >&2
            exit 1
        fi
        echo "$mode denied undeclared operations with $policy grant"
    done
done
for mode in direct saved; do
    sed -n '/^executed=/s/ execute_ns=[0-9]*//p' "$work/$mode.log" > "$work/$mode.charges"
    grep -Eq ' failed=0 .*trapped_steps=0 .*unmetered=0$' "$work/$mode.charges"
done
cmp "$work/direct.charges" "$work/saved.charges"
