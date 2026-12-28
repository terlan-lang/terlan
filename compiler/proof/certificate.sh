#!/usr/bin/env bash
# Host-supplied build identities are measured before certificate creation.
# The Terlan checker separately compares the actual linked text and image.
set -euo pipefail
source compiler/proof/inputs.sh
modules+=(compiler/proof/CertificateTest.terl)
forge=tests/fixtures/proof/ForgeJudgment.terl
rc=0
"$tools/Compile" --test --std std compiler/frontend/src compiler/vm/src compiler/proof/src "$forge" \
    >"$tmp/forge" 2>&1 || rc=$?
cat "$tmp/forge"
[[ $rc == 80 ]]
grep -Fq 'ForgeJudgment.terl:6:26 [lower.call]' "$tmp/forge"

"$tools/Compile" --build --target linux-x86_64-host --std std "$tmp/check" "${modules[@]}"
"$tools/Compile" --build-tests --std std "$tmp/check.bin" "${modules[@]}"
vm=$(digest "$tools/RunImage")
sha256sum "$tools/Compile" "$tools/compiler.bin" "$tools/RunImage" "$tmp/check" "$tmp/check.bin"

cp -R "$fixture" "$tmp/source"
cp -R "$fixture" "$tmp/guard"
cp -R std "$tmp/platform"
printf '\n// Provenance control.\n' >> "$tmp/source/admission/Positive.terl"
printf '\n// Dependency control.\n' >> "$tmp/platform/core/Result.terl"
sed -i 's/value <= 0/value < 0/' "$tmp/guard/admission/Positive.terl"
completed=()
check_record() {
    local mode=$1
    shift
    local binary=$tmp/check
    local -a command=("$binary")
    local expected="certificate checks passed"
    if [[ $runner == image ]]; then
        binary=$tmp/check.bin
        command=("$tools/RunImage" "$binary" --)
        expected="certificate_replay = ok"
    fi
    if ! timeout 90s "${command[@]}" "$mode" "$fixture" std "$original" "$producer" \
        "$(digest "$binary")" "$vm" "$source_id" "$import_id" "$before" "$@" >"$tmp/output" 2>&1 ||
        [[ $(grep -Fxc "$expected" "$tmp/output") != 1 ]]; then
        echo "certificate failure producer=$runner mode=$mode" >&2
        cat "$tmp/output" >&2
        exit 1
    fi
    cat "$tmp/output"
    if [[ $runner == image ]]; then
        grep -Eq '^setup_stages=1 setup_steps=[1-9][0-9]* ' "$tmp/output"
        grep -Eq '^executed=1 failed=0 completed_steps=[1-9][0-9]* .* trapped_steps=0 .* unmetered=0$' "$tmp/output"
    fi
    echo "certificate producer=$runner mode=$mode"
    completed+=("$runner/$mode")
}
for runner in native image; do
    if [[ $runner == native ]]; then producer=$(digest "$tools/Compile")
    else producer=$(digest "$tools/compiler.bin"); fi
    original=$tmp/$runner-original.bin
    build_image "$fixture" std "$original"
    before=$(digest "$original")
    echo "certificate producer=$runner original=$before"
    check_record admit
    check_record refresh
    check_record fresh
    for mode in source import guard; do
        root=$fixture
        platform=std
        if [[ $mode == import ]]; then platform=$tmp/platform; else root=$tmp/$mode; fi
        artifact=$tmp/$runner-$mode.bin
        build_image "$root" "$platform" "$artifact"
        if [[ $mode == guard ]]; then
            if cmp -s "$original" "$artifact"; then exit 1; fi
        else
            cmp "$original" "$artifact"
        fi
        sources=$(snapshot "$root")
        imports=$(snapshot "$platform")
        if [[ $mode == import ]]; then
            [[ $sources == "$source_id" && $imports != "$import_id" ]]
        else
            [[ $sources != "$source_id" && $imports == "$import_id" ]]
        fi
        after=$(digest "$artifact")
        echo "transition=$mode sources=$sources imports=$imports image=$after"
        check_record "$mode" "$root" "$platform" "$artifact" "$sources" "$imports" "$after"
        [[ $(digest "$artifact") == "$after" ]]
    done
    [[ $(digest "$original") == "$before" ]]
done
[[ "$source_id" == "$(snapshot "$fixture")" && "$import_id" == "$(snapshot std)" ]]
[[ "$inputs" == "$(checker_inputs)" ]]
printf '%s\n' {native,image}/{admit,refresh,fresh,source,import,guard} >"$tmp/required"
printf '%s\n' "${completed[@]}" | diff -u "$tmp/required" -
echo "certificate runs=${#completed[@]}"
