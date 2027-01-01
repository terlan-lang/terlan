#!/usr/bin/env bash
# Native test discovery and entry selection belong to the compiler.
set -euo pipefail
cd compiler/frontend
exec 9> _build/toolchain.lock
flock -s 9
scratch="$PWD/_build"
if [[ ${1:-} == distribution && ${TMPDIR:-} == /* ]]; then scratch=$TMPDIR; fi
work=$(mktemp -d "$scratch/tests.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
tools=_build/native
sources=(src ../vm/src tests ../vm/tests)
readonly generic_test_count=183
readonly record_test_count=19
readonly actor_test_count=49
record_suite() {
    if [[ -n ${TERLAN_SUITE_REPORTS:-} ]]; then
        cp -- "$work/results" "$TERLAN_SUITE_REPORTS/$1"
    fi
}

# Keep both streams together. The scheduler prints charges on stderr
# and the setup totals on stdout. Only the complete suite is recorded.
interpret_suite() {
    local mode=$1
    shift
    env -i "$@" 2>&1 | tee "$work/results"
    record_suite "$mode"
}

check_suite() {
    awk '$1 == "test" {print $2}' "$work/discovery" | sort > "$work/expected"
    test -s "$work/expected"
    env -i "$work/suite" "$@" | tee "$work/results"
    awk '/^[0-9]+ [A-Za-z0-9_]+ = ok$/ {print $2}' "$work/results" | sort > "$work/passed"
    diff -u "$work/expected" "$work/passed"
}
# Require the declared test count in both native and saved-image runs.
# Select the implementations through --std. Compiling them as application
# roots would lose platform bindings and measure a different program.
check_std_suite() {
    local expected=$1
    shift
    local coverage=()
    while [[ $1 != -- ]]; do
        coverage+=(--coverage-source "$1")
        shift
    done
    shift
    local roots=("$@")
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --list \
        "${coverage[@]}" --coverage-threshold 100 --std "${standard:-../../std}" \
        "$work/suite" "${roots[@]}" > "$work/discovery"
    check_suite
    test "$(wc -l < "$work/passed")" = "$expected"
    rm -- "$work/suite"
    env -i "$tools/Compile" --build-tests --std "${standard:-../../std}" \
        "${coverage[@]}" --coverage-threshold 100 "$work/std.bin" "${roots[@]}"
    env -i "$tools/RunImage" --emit-tests "$work/std.bin" "$work/suite"
    check_suite
    rm -- "$work/suite" "$work/std.bin"
}
check_discarded_assertions() (
    local tools="$PWD/$tools" standard="$PWD/../../std" mode name status
    local -a command
    mkdir "$work/assertions"
    cd "$work/assertions"
    cat > Cases.terl <<'TERL'
import std.test.Test.
import std.test.Test.{assert_equal as equal, assert_false}.
module app.Cases.
assert_equal(a: Int, b: Int): Bool -> a == b.
ordinary(): Bool -> equal(23, 24); true.
@test pub ignored(): Bool -> equal(1, 2); true.
@test pub qualified(): Bool -> Test.assert_equal(1, 2); true.
@test pub selected(): Bool -> if { true -> assert_false(true); _ -> true }; true.
@test pub consumed(): Bool -> let value = equal(23, 24); not value.
@test pub shadowed(): Bool -> assert_equal(23, 24); ordinary().
@test pub skipped(): Bool -> if { false -> assert_false(true); _ -> true }; true.
TERL
    env -i "$tools/Compile" --build-tests --std "$standard" img Cases.terl
    env -i "$tools/RunImage" --emit-tests img native
    for mode in direct saved native; do
        case "$mode" in
            direct) command=("$tools/Compile" --test --std "$standard" Cases.terl) ;;
            saved) command=("$tools/RunImage" img) ;;
            native) command=(./native) ;;
        esac
        status=0
        env -i "${command[@]}" > "$mode.log" 2>&1 || status=$?
        test "$status" = 80
        for name in ignored qualified selected; do
            if [[ $mode == native ]]; then
                grep -Fq " $name = failed" "$mode.log"
                grep -Fq " $name [test.exit] Native test exited with status 80" "$mode.log"
            else
                grep -Eq "(^| )$name .*\[exec.assertion\] Test assertion failed" "$mode.log"
            fi
        done
        for name in consumed shadowed skipped; do
            grep -Eq "(^| )$name = ok$" "$mode.log"
        done
    done
)

check_scalar_rejections() (
    local tools="$PWD/$tools" standard="$PWD/../../std" expression status
    mkdir "$work/scalars"
    cd "$work/scalars"
    for expression in 'utf16_be_scalar(-1).bit_length()' 'utf32_le_scalar(0x110000).bit_length()' \
        'utf16_le_scalar(0xdc00).bit_length()' 'utf32_be_scalar(0xd800).bit_length()' \
        'from_uint_be(0xd800,16).to_utf16_be_scalar()' 'from_uint_le(0xdc00,16).to_utf16_le_scalar()' \
        'from_uint_be(0xd8000041,32).to_utf16_be_scalar()' 'from_uint_be(0xdc00d800,32).to_utf16_be_scalar()' \
        'from_uint_be(0xc080,16).to_utf8_scalar()' 'from_uint_be(0x6162,16).to_utf8_scalar()' \
        'from_uint_be(0xe2,8).to_utf8_scalar()' 'from_uint_be(1,7).to_utf8_scalar()' \
        'from_uint_le(0xdc00,32).to_utf32_le_scalar()' 'from_uint_be(1,16).to_utf32_be_scalar()'; do
        printf 'import std.vm.BitString. module probe.Invalid. pub main(): Int -> BitString.%s.\n' "$expression" > Invalid.terl
        env -i "$tools/Compile" --build --std "$standard" img Invalid.terl
        env -i "$tools/RunImage" --emit-host img native
        status=0
        env -i "$tools/Compile" --run --std "$standard" Invalid.terl > direct 2>&1 || status=$?
        test "$status" = 80
        grep -Fq '[exec.utf8]' direct
        status=0
        env -i "$tools/RunImage" img > saved 2>&1 || status=$?
        test "$status" = 80
        grep -Fq '[exec.utf8]' saved
        status=0
        env -i ./native > result 2>&1 || status=$?
        test "$status" = 77
        rm -- img native
    done
)

# A constructor in a skipped branch must stay uncovered even when the
# chosen conversion uses the same allocation primitive.
check_folded_coverage() {
    local mode status
    local options=(--std ../../std --coverage-threshold 100
        --coverage-source ../../std/collections/Map.terl
        --coverage-source ../../std/collections/Set.terl)
    cat > "$work/Folded.terl" <<'TERLAN'
import std.collections.Map.{ToMap}.
import std.collections.Set.{ToSet}.
import std.collections.{Map, Set}.
module probe.Folded.

selected(direct: Bool): Bool ->
    let values = if { direct -> Set(1, 2); _ -> [1, 2].to_set() };
    let entries = if { direct -> Map[Int, Int](); _ -> [{1, 2}].to_map() };
    values.size() == 2 and entries.size() == 1.

@test pub converted(): Bool -> selected(false).
TERLAN
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests "${options[@]}" "$work/folded" "$work/Folded.terl"
    env -i "$tools/Compile" --build-tests "${options[@]}" "$work/folded.bin" "$work/Folded.terl"
    for mode in direct saved native; do
        status=0
        if [[ $mode == direct ]]; then
            env -i "$tools/Compile" --test "${options[@]}" "$work/Folded.terl" > "$work/out" 2>&1 || status=$?
        elif [[ $mode == saved ]]; then
            env -i "$tools/RunImage" "$work/folded.bin" > "$work/out" 2>&1 || status=$?
        else
            env -i "$work/folded" > "$work/out" 2>&1 || status=$?
        fi
        test "$status" = 80
        grep -Fq 'converted = ok' "$work/out"
        grep -Fq 'Map.terl name=Map ' "$work/out"
        grep -Fq 'Set.terl name=Set ' "$work/out"
    done
    rm -- "$work/folded" "$work/folded.bin"
}
# The source denominator includes unused bodies. A repeated call marks
# just one declaration. Re-emission must preserve the same native checks.
check_coverage_replay() {
    local threshold status expected mode
    local source="$work/Trial.terl"
    cat > "$source" <<'TERLAN'
module probe.Trial.
shared(): Bool -> true.
unused(): Bool -> false.
@test pub first(): Bool -> shared().
@test pub second(): Bool -> shared().
TERLAN
    for threshold in 75 76; do
        expected=0
        if [[ $threshold == 76 ]]; then expected=80; fi
        local base="$work/trial$threshold"
        local options=(--coverage-threshold "$threshold" --coverage-source "$source")
        env -i "$tools/Compile" --build-tests --target linux-x86_64-tests "${options[@]}" "$base" "$source"
        env -i "$tools/Compile" --build-tests "${options[@]}" "$base.bin" "$source"
        env -i "$tools/RunImage" --emit-tests "$base.bin" "$base.replay"
        cmp "$base" "$base.replay"
        for mode in direct saved native; do
            status=0
            case "$mode" in
                direct) env -i "$tools/Compile" --test "${options[@]}" "$source" > "$work/out" 2> "$work/err" || status=$? ;;
                saved) env -i "$tools/RunImage" "$base.bin" > "$work/out" 2> "$work/err" || status=$? ;;
                native) env -i "$base" > "$work/out" 2> "$work/err" || status=$? ;;
            esac
            test "$status" = "$expected"
            grep -Fq ' name=unused ' "$work/err"
            if [[ $mode == native ]]; then
                grep -Fxq "coverage declarations=4 threshold=$threshold covered=3" "$work/out"
            else
                grep -Fxq "coverage declarations=4 covered=3 percent=75 threshold=$threshold" "$work/err"
            fi
        done
        rm -- "$base" "$base.bin" "$base.replay"
    done
}
# Exercise the actual standard library in a private directory. The saved
# VM receives only the individual paths named by the suite.
check_directory_tree() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$standard/io/DirectoryTest.terl" a=target/terlan-directory path
    local root="$a-boundary"
    local grants=(--allow-temporary invalid/prefix --allow-temporary terlan-directory-remove-test.
        --allow-temporary terlan-directory-test
        --allow-directory-link "$a-symbolic-link/source" "$a-symbolic-link/linked"
        --allow-directory-link "$root/a" "$root/link")
    for path in "$a-"{entries-success,test,exclusion,symbolic-link,named-search,tree-usage,copy-source,copy-destination} \
        "$a-copy-existing-"{source,destination} "$root" "$root-copy"; do
        grants+=(--allow-remove-tree "$path")
    done
    for path in "$a-entries-success" "$a-test/nested" "$a-exclusion"/{kept,cache} "$a-symbolic-link/source" \
        "$a-named-search"/{alpha/target/nested/target,target,cache/target} "$a-tree-usage/nested" \
        "$a-copy-source"/{kept,cache} "$a-copy-destination"{,/kept,/kept/a.txt} "$a-copy-existing-"{source,destination} \
        "$root"/{a,a-z}/target "$root-copy"{,/a,/a/target,/a-z,/a-z/target}; do
        grants+=(--allow-create "$path")
    done
    for path in "$a-entries-success"/{a,b}.txt "$a-test/z.txt" "$a-test/nested/a.txt" \
        "$a-exclusion/kept/a.txt" "$a-exclusion/cache/b.txt" "$a-symbolic-link/source/value.txt" \
        "$a-tree-usage"/{first.txt,nested/second.txt} "$a-copy-source"/{kept/a.txt,cache/b.txt} "$root/ignored"; do
        grants+=(--allow-write "$path" --allow-create "$path")
    done
    mkdir -p "$work/directory"/{target,temp}
    cd "$work/directory"
    env -i "$tools/Compile" --build-tests --std "$standard" suite.bin "$source"
    env -i TMPDIR="$PWD/temp" "$tools/RunImage" suite.bin "${grants[@]}" | tee saved
    grep -q '^executed=15 failed=0 ' saved
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --std "$standard" native "$source"
    env -i "$tools/RunImage" --emit-tests suite.bin replay
    cmp native replay
    env -i TMPDIR="$PWD/temp" ./native | tee results
    awk '/ = ok$/ {print $(NF-2)}' saved | sort > expected
    test "$(wc -l < expected)" = 15
    awk '/ = ok$/ {print $(NF-2)}' results | sort | cmp - expected
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --std "$standard" \
        --coverage-threshold 100 --coverage-source "$standard/io/Directory.terl" \
        --coverage-source "$standard/io/PathOrder.terl" covered "$source"
    env -i TMPDIR="$PWD/temp" ./covered

    # Deny creation, then grant the root but deny a file below it. The
    # latter must fail after acquisition and leave no partial destination.
    mkdir -p source/kept
    printf original > source/kept/value
    cat > Rollback.terl <<'TERLAN'
import std.core.Result.{Err}.
import std.io.{Directory, File}.
module probe.Rollback.

pub main(): Bool ->
    case Directory.copy_tree_excluding("source", "out", []) {
        Err(issue) -> issue.code == File.PermissionDenied and not File.exists("out");
        _ -> false
    }.
TERLAN
    env -i "$tools/Compile" --run --std "$standard" Rollback.terl | grep -F 'main = true'
    env -i "$tools/Compile" --build --std "$standard" rollback.bin Rollback.terl
    env -i "$tools/RunImage" rollback.bin --allow-create out | grep -Fx 'main = true'
    test ! -e out
    env -i "$tools/RunImage" rollback.bin --allow-create out --allow-remove-tree out \
        --allow-create out/kept | grep -Fx 'main = true'
    test ! -e out
    test "$(cat source/kept/value)" = original
)
# Compare the same pruned tree in the interpreter and both native paths.
check_file_tree() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/tests/io/FileTree.terl"
    mkdir -p "$work/listing/tree/"{a,skip} "$work/listing/empty"
    cd "$work/listing"
    printf one > tree/a/b.txt
    printf excluded > tree/a/x.bin
    printf two > tree/b.txt
    printf δ > tree/δ.txt
    printf '\377' > tree/skip/bad.txt
    ln -s a tree/link
    env -i "$tools/Compile" --run --std "$standard" "$source" > direct
    env -i "$tools/Compile" --build --std "$standard" tree.bin "$source"
    env -i "$tools/RunImage" tree.bin > saved
    grep -Eq 'main = true$' direct
    grep -Fx 'main = true' saved
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" files "$source"
    env -i "$tools/RunImage" --emit-host tree.bin replay
    cmp files replay
    env -i ./files | grep -Fx true
)
# Use an isolated directory for reads. The linked installation root
# follows a directory link, while the link inside it must be ignored.
check_file_digests() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/crypto/FileDigestTest.terl"
    local size mode
    mkdir -p "$work/digests/tree/nested"
    cd "$work/digests"
    printf a > tree/a.txt
    printf b > tree/nested/δ
    ln -s tree share
    ln -s ../0 tree/skip
    mkfifo pipe
    for size in 0 1 55 56 63 64 65 16383 16384 16385; do
        truncate -s "$size" "$size"
    done
    truncate -s 33554433 large
    mkdir -p base/nested
    ln -s base linked
    printf a >base/a.txt
    printf b >base/b.txt
    printf bb >base/bb.txt
    printf a > 'base/nested/δ file'
    ln -s 'nested/δ file' base/inner
    ln -s ../tree/a.txt base/exit
    ln -s ../tree base/escape
    ln -s loop base/loop
    local hex
    hex=$(sha256sum tree/a.txt | cut -d' ' -f1)
    printf '\n%s  nested/δ file\r\n%s  inner' "$hex" "$hex" >valid
    sha256sum large >large.manifest
    printf a >base/item
    (cd base && sha256sum item) >changed
    printf b >base/item
    printf '%s  ../tree/a.txt\n' "$hex" >parent
    printf '%s  %s/tree/a.txt\n' "$hex" "$PWD" >absolute
    printf '%s  exit\n' "$hex" >outside
    printf '%s  escape/a.txt\n' "$hex" >intermediate
    printf '%s  loop\n' "$hex" >loop
    printf '%s  nested\n' "$hex" >directory
    printf '%s  absent\n' "$hex" >missing
    tr a-f A-F <missing >uppercase
    printf 'abc\n' >truncated
    printf '%s absent\n' "$hex" >separator
    printf '%s  \n' "$hex" >empty.path
    printf '%.63sδ  absent\n' "$hex" >bad.offset
    # Split UTF-8 scalars across a full chunk and the final short read.
    truncate -s 16380 boundary
    printf 'abaβaba' >>boundary
    truncate -s 32767 boundary
    printf 'βend' >>boundary
    printf '%04095dZ' 0 >needle
    truncate -s 12289 overlap
    cat needle >>overlap
    mkdir -p repo/src/nested
    printf a >repo/src/a.txt
    printf z >repo/src/z.rs
    printf b >repo/src/b.bin
    cp boundary repo/src/nested/δ.txt
    ln -s src/a.txt repo/shortcut
    # Cross the metadata cap with an existing prefix and append a
    # suffix after the handoff. Compare with the exact input bytes.
    cat > Metadata.terl <<'TERLAN'
import std.crypto.Hash.
import std.vm.Bytes.

module probe.Metadata.

grow(text: String): String ->
    if { text.byte_size() == 524288 -> text; _ -> grow(text + text) }.

pub main(): Bool ->
    let chunk = grow("a");
    let repeated = Bytes.from_utf8(chunk);
    let nul = Bytes.from_list([0]);
    let expected = repeated.concat(nul).concat(repeated).concat(nul).concat(Bytes.from_utf8("end"));
    Hash.sha256_nul_separated([chunk, chunk, "end"]) == Hash.sha256_bytes(expected).
TERLAN
    env -i "$tools/Compile" --build --std "$standard" --target linux-x86_64-host metadata Metadata.terl
    env -i ./metadata |grep -Fx true
    check_std_suite 53 "$standard"/crypto/{Sha256,Hash,FileInventory}.terl "$standard/vm/ByteBuilder.terl" -- \
        "$standard"/crypto/{Sha256Test,HashTest}.terl "$source"
    env -i "$tools/Compile" --test --profile --std "$standard" "$source" > direct 2>&1
    env -i "$tools/Compile" --build-tests --std "$standard" saved.bin "$source"
    env -i "$tools/RunImage" saved.bin --profile > saved 2>&1
    for mode in direct saved; do
        grep -q '^executed=21 failed=0 .* trapped_steps=0 .* unmetered=0$' "$mode"
        grep -q 'larger_than_guest_heap .* allocated_bytes=112 ok=true$' "$mode"
        grep -q ' read_bytes=33554433 ' "$mode"
        awk '/ host_steps=.* ok=true$/ {print $(NF-6),$(NF-2),$(NF-1)}' "$mode" > "$mode.charges"
        test "$(wc -l < "$mode.charges")" = 21
    done
    cmp direct.charges saved.charges
    local grants=() prefix
    for prefix in terlan-hash-{,labeled-,labeled-path-,manifest-,tree-,selected-,content-,audit-,pattern-}test.; do
        grants+=(--allow-temporary-publish "$prefix")
    done
    env -i "$tools/Compile" --test "${grants[@]}" --std "$standard" "$standard/crypto/HashTest.terl" >hash.direct
    env -i "$tools/Compile" --build-tests --std "$standard" hash.bin "$standard/crypto/HashTest.terl"
    env -i "$tools/RunImage" hash.bin "${grants[@]}" >hash.saved
    for mode in hash.direct hash.saved; do
        grep -q '^executed=19 failed=0 .* trapped_steps=0 .* unmetered=0$' "$mode"
    done
)
# Neither a plain create grant nor two grants with swapped targets
# authorize a different pair. Check both VM denial and native effects.
check_directory_links() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/io/DirectoryLink.terl"
    local grants=(--allow-directory-link missing out/a --allow-directory-link source/value out/b
        --allow-directory-link source out/sentinel --allow-directory-link source out/δ)
    mkdir -p "$work/links/source" "$work/links/out"
    cd "$work/links"
    printf payload >source/value
    printf original >out/sentinel
    ln -s source alias
    env -i "$tools/Compile" --build --std "$standard" link.bin "$source"
    env -i "$tools/RunImage" link.bin "${grants[@]}" --allow-create out/δ \
        --allow-directory-link alias out/a -- --allow-directory-link alias out/δ | grep -Fx 'main = false'
    test ! -L out/δ
    env -i "$tools/RunImage" link.bin "${grants[@]}" --allow-directory-link alias out/δ | grep -Fx 'main = true'
    test "$(readlink out/δ)" = "$PWD/source"
    rm out/δ
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" link "$source"
    env -i "$tools/RunImage" --emit-host link.bin replay
    cmp link replay
    env -i ./link | grep -Fx true
    test "$(readlink out/δ)" = "$PWD/source"
    test ! -L out/a
    test ! -L out/b
    test "$(cat out/sentinel)" = original
)
# The runtime owns prefix policy. Creation and cleanup use one exact grant.
# Verify side effects under a private host root, including non-ASCII names.
# Exact replacement never changes an earlier inode or follows a link.
check_atomic_files() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local inputs="$PWD/../programs/inputs/io"
    local source="$inputs/Replace.terl" name=δ/state
    mkdir -p "$work/atomic/δ"
    cd "$work/atomic"
    env -i "$tools/Compile" --build --std "$standard" replace.bin "$source"
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" native "$source"
    env -i "$tools/RunImage" --emit-host replace.bin replay
    cmp native replay
    printf old > "$name"
    ln "$name" δ/before
    env -i "$tools/Compile" --run --allow-process --std "$standard" "$source" -- "$name" denied | grep -F 'main = true'
    env -i "$tools/RunImage" replace.bin --allow-write "$name" --allow-create "$name" --allow-replace δ \
        -- "$name" denied | grep -Fx 'main = true'
    test "$(cat "$name")" = old
    env -i "$tools/Compile" --run --allow-replace "$name" --std "$standard" "$source" -- "$name" | grep -F 'main = true'
    test "$(cat δ/before)" = old
    test "$(stat -c %a "$name")" = 600
    printf '\000\012\200\377' | cmp - "$name"
    env -i "$tools/RunImage" replace.bin --allow-replace "$name" -- "$name" empty | grep -Fx 'main = true'
    test ! -s "$name"
    env -i ./native "$PWD/$name" | grep -Fx true
    env -i ./replay .hidden | grep -Fx true
    cmp .hidden "$name"
    ln -s before δ/link
    ln -s δ alias
    mkfifo δ/pipe
    local bad
    for bad in alias/new δ/link δ/pipe δ/ absent/path; do
        env -i "$tools/RunImage" replace.bin --allow-replace "$bad" -- "$bad" error | grep -Fx 'main = true'
    done
    test -L δ/link
    test ! -e δ/new
    test -p δ/pipe
    test "$(cat δ/before)" = old
    test "$(ls -A δ | wc -l)" = 4
    rm -- replace.bin native replay
)
check_temporary_publication() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/io/TemporaryPublish.terl"
    local root="$work/publication" grant=(--allow-temporary-publish grant-)
    mkdir -p "$root"
    env -i TMPDIR="$root" "$tools/Compile" --run --std "$standard" "${grant[@]}" "$source" | grep -F 'main = true'
    test -z "$(ls -A "$root")"
    env -i "$tools/Compile" --build --std "$standard" "$work/publish.bin" "$source"
    env -i TMPDIR="$root" "$tools/RunImage" "$work/publish.bin" "${grant[@]}" | grep -Fx 'main = true'
    test -z "$(ls -A "$root")"
    rm -- "$work/publish.bin"
)
# Create and delete are independent, and only the first matching live
# root owns an explicit deletion grant. Exercise source and image replay.
check_checked_append() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local input="$PWD/../programs/inputs/io/CheckedAppend.terl" bad
    mkdir "$work/checked"
    cd "$work/checked"
    mkdir root other
    ln -s root alias
    printf kept > root/keep
    ln root/keep root/hard
    ln -s keep root/link
    mkfifo root/pipe
    env -i "$tools/Compile" --build --std "$standard" append.bin "$input"
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" native "$input"
    env -i "$tools/RunImage" --emit-host append.bin replay
    cmp native replay
    env -i "$tools/RunImage" append.bin -- root/log refuse | grep -Fx 'main = true'
    test ! -e root/log
    env -i "$tools/RunImage" append.bin --allow-write root/log -- root/log | grep -Fx 'main = true'
    env -i ./native root/direct | grep -Fx true
    env -i ./replay "$PWD/root/replay" | grep -Fx true
    test "$(stat -c %a root/log)" = 600
    for bad in other/file alias/new root/link root/hard root/pipe root/; do
        env -i "$tools/RunImage" append.bin --allow-write "$bad" -- "$bad" refuse | grep -Fx 'main = true'
        env -i ./native "$bad" refuse | grep -Fx true
    done
    test ! -e other/file
    test ! -e root/new
    test -L root/link
    test -p root/pipe
    test "$(cat root/keep)" = kept
    rm -- append.bin native replay
)

check_temporary_append() (
    local root="$work/append" input=../programs/inputs/io/TemporaryAppend.terl scenario mode grants
    mkdir "$root"
    env -i "$tools/Compile" --build --std ../../std "$work/append.bin" "$input"
    for scenario in plain publish wrong append replaced link hard pipe directory; do
        grants=(--allow-temporary append-)
        mode=$scenario
        case "$scenario" in
            plain) mode=denied ;;
            publish) grants=(--allow-temporary-publish append-); mode=denied ;;
            wrong) grants+=(--allow-temporary-append other-/δ); mode=denied ;;
            append) grants+=(--allow-temporary-append append-/δ) ;;
            *) grants+=(--allow-temporary-append append-/δ --allow-process) ;;
        esac
        echo "temporary append $scenario"
        env -i TMPDIR="$root" "$tools/Compile" --run --std ../../std "${grants[@]}" "$input" -- "$mode" | grep -F 'main = true'
        test -z "$(ls -A "$root")"
        env -i TMPDIR="$root" "$tools/RunImage" "$work/append.bin" "${grants[@]}" -- "$mode" | grep -Fx 'main = true'
        test -z "$(ls -A "$root")"
    done
)

check_temporary_deletion() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local inputs="$PWD/../programs/inputs/io" root="$work/rotation"
    local source="$inputs/TemporaryDelete.terl" grants scenario mode
    mkdir -p "$root"
    env -i "$tools/Compile" --build --std "$standard" "$work/rotation.bin" "$source"
    for scenario in publish wrong rotate link; do
        grants=(--allow-temporary-publish rotate- --allow-temporary-publish other-)
        mode=$scenario
        case "$scenario" in
            wrong) grants+=(--allow-temporary-delete other-/old); mode=publish ;;
            rotate) grants+=(--allow-temporary-delete rotate-/old) ;;
            link) grants+=(--allow-temporary-delete rotate-/old --allow-process) ;;
        esac
        env -i TMPDIR="$root" "$tools/Compile" --run --std "$standard" "${grants[@]}" "$source" -- "$mode" | grep -F 'main = true'
        test -z "$(ls -A "$root")"
        env -i TMPDIR="$root" "$tools/RunImage" "$work/rotation.bin" "${grants[@]}" -- "$mode" | grep -Fx 'main = true'
        test -z "$(ls -A "$root")"
    done
    # An explicit file grant can unlink a final link but cannot traverse
    # a parent link. Both link targets must survive.
    cd "$root"
    mkdir δ
    printf kept > δ/state
    ln -s δ alias
    source="$inputs/Delete.terl"
    env -i "$tools/Compile" --build --std "$standard" delete.bin "$source"
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" native "$source"
    env -i "$tools/RunImage" delete.bin --allow-delete alias/state -- alias/state invalid | grep -Fx 'main = true'
    env -i ./native alias/state invalid | grep -Fx true
    ln -s state δ/link
    env -i "$tools/RunImage" delete.bin --allow-delete δ/link -- δ/link remove | grep -Fx 'main = true'
    test ! -L δ/link
    ln -s state δ/link
    env -i ./native δ/link remove | grep -Fx true
    test ! -L δ/link
    test "$(cat δ/state)" = kept
)
check_temporary_directories() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/io/Temporary.terl"
    local root="$work/private/δ"
    mkdir -p "$root"
    cd "$work/private"
    env -i "$tools/Compile" --build --std "$standard" temp.bin "$source"
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" temp "$source"
    env -i "$tools/RunImage" --emit-host temp.bin replay
    cmp temp replay
    env -i TMPDIR="$root/" ./temp | grep -Fx true
    ln -s "$root" alias
    env -i TMPDIR="$PWD/alias" ./temp link | grep -Fx true
    env -i TMPDIR="$PWD/alias" "$tools/RunImage" temp.bin --allow-temporary A.b-2_x \
        -- link | grep -Fx 'main = true'
    env -i TMPDIR="$root/absent" ./temp absent | grep -Fx true
    env -i TMPDIR="$root" "$tools/RunImage" temp.bin --allow-create A.b-2_x --allow-temporary A.b \
        -- denied --allow-temporary A.b-2_x | grep -Fx 'main = true'
    env -i TMPDIR="$root" "$tools/RunImage" temp.bin --allow-temporary A.b-2_x \
        -- restricted | grep -Fx 'main = true'
    local args mode
    for mode in plain child; do
        args=(--allow-temporary A.b-2_x)
        if [[ "$mode" == child ]]; then
            args+=(--allow-temporary-directory A.b-2_x/δ)
        fi
        env -i TMPDIR="$root" "$tools/Compile" --run --std "$standard" "${args[@]}" "$source" -- "$mode" | grep -E ' main = true$'
        env -i TMPDIR="$root" "$tools/RunImage" temp.bin "${args[@]}" -- "$mode" | grep -Fx 'main = true'
    done
    env -i TMPDIR="$root/missing" "$tools/RunImage" temp.bin --allow-temporary A.b-2_x \
        -- absent | grep -Fx 'main = true'
    test -z "$(ls -A "$root")"

    # The marker is outside the guest roots. Verify both creations and
    # keep a sibling with the same prefix to catch prefix-based cleanup.
    local marker budget status paths
    source="${source%/*}/TemporaryTrap.terl"
    env -i "$tools/Compile" --build --std "$standard" trap.bin "$source"
    mkdir "$root/lease-sibling"
    echo keep > "$root/lease-sibling/data"
    for mode in direct saved; do
        for budget in 200 5000; do
            marker="$PWD/$mode-$budget"
            args=(--entry-fuel "$budget" --allow-temporary-publish lease- --allow-create "$marker")
            if [[ $mode == direct ]]; then
                args=("$tools/Compile" --run --std "$standard" "${args[@]}" "$source")
            else
                args=("$tools/RunImage" trap.bin "${args[@]}")
            fi
            status=0
            env -i TMPDIR="$root" "${args[@]}" -- "$marker" > trap.log 2>&1 || status=$?
            test "$status" = 80
            grep -Fq '[exec.fuel]' trap.log
            grep -Fq " trapped_steps=$budget " trap.log
            mapfile -t paths < "$marker"
            [[ ${#paths[@]} == 2 && ${paths[0]} != "${paths[1]}" ]]
            [[ ${paths[0]} == "$root/lease-"* && ${paths[1]} == "$root/lease-"* ]]
            test "$(ls -A "$root")" = lease-sibling
            grep -Fxq keep "$root/lease-sibling/data"
        done
    done
)

# Exhaustion identifies the next instruction. Admitting the recursive
# call moves the failure to its argument, even after operand fusion.
check_recursive_fuel() (
    local src=../programs/tests/recursion/Fuel.terl
    local route status expression start stop budget run options
    env -i "$tools/Compile" --build "$work/recursion.bin" "$src"
    env -i "$tools/Compile" --build --target linux-x86_64 "$work/recursion" "$src"
    for expression in 'again(n - 1)' 'n - 1'; do
        start=$(LC_ALL=C grep -boF "$expression" "$src" | cut -d: -f1)
        [[ $start =~ ^[0-9]+$ ]]
        stop=$((start + ${#expression}))
        budget=1000000
        options=()
        if [[ $expression == 'n - 1' ]]; then
            budget=$((budget + 1))
            options=(--entry-fuel "$budget")
        fi
        for route in direct saved; do
            if [[ $route == direct ]]; then
                run=("$tools/Compile" --run --profile "${options[@]}" "$src")
            else
                run=("$tools/RunImage" "$work/recursion.bin" --profile "${options[@]}")
            fi
            status=0
            env -i "${run[@]}" > "$work/recursion.log" 2>&1 || status=$?
            test "$status" = 80
            grep -Eq "\[exec\.fuel\].*bytes $start\.\.$stop\)?$" "$work/recursion.log"
            grep -Eq "^executed=1 failed=1 .* trapped_steps=$budget .* unmetered=0$" "$work/recursion.log"
        done
    done
    status=0
    env -i "$work/recursion" || status=$?
    test "$status" = 71
)

# Derive the exact main cost from this image. A fuel trap in one test
# must leave a fresh allowance for the next test in the same suite.
check_entry_fuel() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/system/EntryFuelTest.terl"
    local route limit status cost main tests inputs plain
    mkdir "$work/fuel"
    cd "$work/fuel"
    env -i "$tools/Compile" --build --std "$standard" main.bin "$source"
    env -i "$tools/Compile" --build-tests --std "$standard" tests.bin "$source"
    for route in source saved; do
        if [[ $route == source ]]; then
            plain=("$tools/Compile" --run --std "$standard")
            tests=("$tools/Compile" --test --std "$standard" --profile)
            inputs=("$source")
        else
            plain=("$tools/RunImage" main.bin)
            tests=("$tools/RunImage" tests.bin --profile)
            inputs=()
        fi
        main=("${plain[@]}" --profile)
        env -i "${main[@]}" "${inputs[@]}" -- --entry-fuel 0 > main 2>&1
        cost=$(sed -nE 's/^executed=1 failed=0 completed_steps=([0-9]+) .*/\1/p' main)
        test "$cost" -gt 1
        echo "$cost" > "$route.cost"
        cmp source.cost "$route.cost"
        env -i "${main[@]}" --entry-fuel "$cost" "${inputs[@]}" -- --entry-fuel 0 > exact 2>&1
        grep -q ' remaining_fuel=0$' exact
        grep -q "^executed=1 failed=0 completed_steps=$cost " exact
        limit=$((cost - 1))
        status=0
        env -i "${main[@]}" --entry-fuel "$limit" "${inputs[@]}" -- --entry-fuel 0 > short 2>&1 || status=$?
        test "$status" = 80
        grep -Fq '[exec.fuel]' short
        grep -q "^entry_fuel=$limit entry_bytes=16777216 entry_depth=128 used_steps=$limit used_bytes=" short
        grep -q "^executed=1 failed=1 completed_steps=0 .* trapped_steps=$limit " short
        # A normal launch needs the selected budget even without profiling.
        status=0
        env -i "${plain[@]}" --entry-fuel 1 --entry-depth 256 --entry-bytes 1024 "${inputs[@]}" -- --entry-fuel 0 > plain 2>&1 || status=$?
        test "$status" = 80
        grep -Fq '[exec.fuel]' plain
        grep -q '^entry_fuel=1 entry_bytes=1024 entry_depth=256 used_steps=1 used_bytes=' plain
        if grep -q '^entry_fuel=' exact; then exit 1; fi
        for limit in 0 4294967297; do
            status=0
            env -i "${main[@]}" --entry-fuel "$limit" "${inputs[@]}" -- --entry-fuel 0 > invalid 2>&1 || status=$?
            test "$status" = 80
            if grep -q '^executed=' invalid; then exit 1; fi
        done
        status=0
        env -i "${tests[@]}" "${inputs[@]}" > default 2>&1 || status=$?
        test "$status" = 80
        grep -q 'bounded_work .* \[exec\.fuel\]' default
        grep -q '^entry_fuel=1000000 entry_bytes=16777216 entry_depth=128 used_steps=1000000 used_bytes=' default
        grep -q 'next_entry = ok$' default
        grep -q '^executed=2 failed=1 .* trapped_steps=1000000 ' default
        env -i "${tests[@]}" --entry-fuel 2000000 "${inputs[@]}" > raised 2>&1
        grep -q 'bounded_work = ok$' raised
        grep -q 'next_entry = ok$' raised
        grep -q '^executed=2 failed=0 .* trapped_steps=0 ' raised
        sed -nE 's/^executed=2 (.*) execute_ns=[0-9]+ (.*)$/\1 \2/p' raised > "$route.tests"
        test -s "$route.tests"
        cmp source.tests "$route.tests"
    done

    # A test executable gets its counters at emission. The portable
    # image is identical for all budgets and each child starts fresh.
    local compile=("$tools/Compile" --build-tests --target linux-x86_64-tests --std "$standard")
    for limit in 32 4294967296 8589934592; do
        env -i "${compile[@]}" --entry-fuel "$limit" "direct-$limit" "$source"
        env -i "$tools/RunImage" --emit-tests tests.bin "saved-$limit" --entry-fuel "$limit"
        cmp "direct-$limit" "saved-$limit"
        status=0
        env -i "./direct-$limit" > cases 2> reason || status=$?
        grep -q '^0 next_entry = ok$' cases
        if [[ $limit == 32 ]]; then
            test "$status" = 80
            grep -q '^0 bounded_work = failed$' cases
            grep -Eq '^native at 0/[0-9]+ bytes [0-9]+\.\.[0-9]+$' reason
            grep -Fq '0 bounded_work [exec.fuel]' reason
        else
            test "$status" = 0
            grep -q '^0 bounded_work = ok$' cases
            test ! -s reason
        fi
    done
    if cmp -s direct-4294967296 direct-8589934592; then exit 1; fi
    local bad
    for bad in '0' '8589934593' '1 --entry-fuel 2' '1 --entry-depth 1'; do
        read -r -a inputs <<< "$bad"
        status=0
        env -i "$tools/RunImage" --emit-tests tests.bin refused --entry-fuel "${inputs[@]}" > invalid 2>&1 || status=$?
        test "$status" = 80
        test ! -e refused
        grep -Fq 'Pass --emit-host or --emit-tests' invalid
    done
    status=0
    env -i "$tools/RunImage" --emit-host main.bin refused --entry-fuel 1 > invalid 2>&1 || status=$?
    test "$status" = 80
    test ! -e refused
    grep -Fq 'Pass --emit-host or --emit-tests' invalid
)
# Measure the allocation boundary rather than assuming a tuple size.
# Each test gets its own limits, including after a depth or allocation trap.
check_entry_resources() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local route status bytes limit flag main tests inputs
    mkdir "$work/resources"
    cd "$work/resources"
    cat > Resources.terl <<'TERLAN'
module probe.Resources.
sum(n: Int): Int -> if { n == 0 -> 0; _ -> n + sum(n - 1) }.
pair(n: Int): {Int, Int} -> {n, n + 1}.
pub main(): Bool -> pair(4) == {4, 5}.
@test pub deep(): Bool -> sum(100) == 5050.
@test pub allocated(): Bool -> main().
@test pub fresh(): Bool -> main().
TERLAN
    env -i "$tools/Compile" --build --std "$standard" main.bin Resources.terl
    env -i "$tools/Compile" --build-tests --std "$standard" tests.bin Resources.terl
    for route in source saved; do
        if [[ $route == source ]]; then
            main=("$tools/Compile" --run --std "$standard" --profile)
            tests=("$tools/Compile" --test --std "$standard" --profile)
            inputs=(Resources.terl)
        else
            main=("$tools/RunImage" main.bin --profile)
            tests=("$tools/RunImage" tests.bin --profile)
            inputs=()
        fi
        env -i "${main[@]}" "${inputs[@]}" > main 2>&1
        bytes=$(sed -nE 's/^executed=1 failed=0 .* allocated_bytes=([0-9]+) unmetered=0$/\1/p' main)
        test "$bytes" -gt 1
        limit=$((bytes - 1))
        status=0
        env -i "${main[@]}" --entry-bytes "$limit" "${inputs[@]}" > short 2>&1 || status=$?
        test "$status" = 80
        grep -Fq '[exec.limit]' short
        grep -q "^entry_fuel=1000000 entry_bytes=$limit entry_depth=128 used_steps=" short
        grep -q '^executed=1 failed=1 .* unmetered=0$' short
        status=0
        env -i "${tests[@]}" --entry-bytes "$bytes" "${inputs[@]}" > shallow 2>&1 || status=$?
        test "$status" = 80
        grep -q 'deep .* \[exec\.depth\]' shallow
        grep -q "^entry_fuel=1000000 entry_bytes=$bytes entry_depth=128 used_steps=" shallow
        grep -q 'allocated = ok$' shallow
        grep -q 'fresh = ok$' shallow
        grep -q "^executed=3 failed=1 .* allocated_bytes=$((2 * bytes)) unmetered=0$" shallow
        env -i "${tests[@]}" --entry-depth 512 --entry-fuel 2000 --entry-bytes "$bytes" "${inputs[@]}" > raised 2>&1
        grep -q 'deep = ok$' raised
        grep -q "^executed=3 failed=0 .* trapped_steps=0 allocated_bytes=$((2 * bytes)) unmetered=0$" raised
        sed -nE 's/^executed=3 (.*) execute_ns=[0-9]+ (.*)$/\1 \2/p' raised > "$route.tests"
        cmp source.tests "$route.tests"
        # Opting into a wide test counter must preserve exact charging.
        env -i "${tests[@]}" --entry-depth 512 --entry-fuel 8589934592 --entry-bytes 17179869184 "${inputs[@]}" > wide 2>&1
        sed -nE 's/^executed=3 (.*) execute_ns=[0-9]+ (.*)$/\1 \2/p' wide > "$route.wide"
        cmp source.tests "$route.wide"
        for flag in --entry-fuel --entry-bytes; do
            local bound=8589934592
            if [[ $flag == --entry-bytes ]]; then bound=17179869184; fi
            status=0
            env -i "${tests[@]}" "$flag" "$((bound + 1))" "${inputs[@]}" > invalid 2>&1 || status=$?
            test "$status" = 80
            if grep -q '^executed=' invalid; then exit 1; fi
            status=0
            env -i "${main[@]}" "$flag" "$bound" "${inputs[@]}" > invalid 2>&1 || status=$?
            test "$status" = 80
            if grep -q '^executed=' invalid; then exit 1; fi
        done
        for flag in --entry-depth --entry-bytes; do
            local above=4294967297
            if [[ $flag == --entry-depth ]]; then above=1025; fi
            for limit in 0 "$above"; do
                status=0
                env -i "${main[@]}" "$flag" "$limit" "${inputs[@]}" > invalid 2>&1 || status=$?
                test "$status" = 80
                if grep -q '^executed=' invalid; then exit 1; fi
            done
        done
    done
    for flag in --entry-fuel --entry-depth --entry-bytes; do
        status=0
        env -i "$tools/RunImage" --compiler-host absent.bin "$flag" 1 > invalid 2>&1 || status=$?
        test "$status" = 80
        grep -Fq 'Pass an image' invalid
    done
)

# Exercise the same non-tail recurrence with the default depth and an
# explicit limit. The limit belongs to the emitted native entry point.
check_native_entry_limits() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local target status bad
    mkdir "$work/native-entry"
    cd "$work/native-entry"
    cat > Sum.terl <<'TERLAN'
module probe.Sum.
sum(n: Int): Int -> if { n == 0 -> 0; _ -> n + sum(n - 1) }.
pub main(): Int -> sum(300).
TERLAN
    env -i "$tools/Compile" --build --std "$standard" sum.bin Sum.terl
    for target in linux-x86_64 linux-x86_64-host; do
        env -i "$tools/Compile" --build --target "$target" --std "$standard" "$target-default" Sum.terl
        status=0
        env -i "./$target-default" > default 2>&1 || status=$?
        test "$status" = 72
        env -i "$tools/Compile" --build --target "$target" --entry-depth 1024 --std "$standard" "$target-deep" Sum.terl
        env -i "./$target-deep" > deep
        test "$(cat deep)" = 45150
    done
    env -i "$tools/RunImage" --emit-host sum.bin replay --entry-depth 1024
    cmp linux-x86_64-host-deep replay
    env -i "$tools/Compile" --build --target linux-x86_64-host --entry-bytes 268435456 --std "$standard" capped Sum.terl
    env -i "$tools/RunImage" --emit-host sum.bin replay-capped --entry-bytes 268435456
    cmp capped replay-capped
    if cmp -s capped linux-x86_64-host-default; then return 1; fi
    env -i ./replay > replayed
    cmp deep replayed
    env -i "$tools/Compile" --build --target linux-x86_64 --entry-fuel 1 --entry-depth 1024 --std "$standard" short Sum.terl
    status=0
    env -i ./short > exhausted 2>&1 || status=$?
    test "$status" = 71
    # Fallible commands use their own native entry stub.
    cat > Command.terl <<'TERLAN'
import std.core.Result.{Err, Ok, Result}.
import std.core.Unit.
module probe.Command.
sum(n: Int): Int -> if { n == 0 -> 0; _ -> n + sum(n - 1) }.
pub main(): Result[Unit, String] -> if { sum(300) == 45150 -> Ok(Unit); _ -> Err("wrong sum") }.
TERLAN
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" shallow Command.terl
    status=0
    env -i ./shallow > default 2>&1 || status=$?
    test "$status" = 72
    env -i "$tools/Compile" --build --target linux-x86_64-host --entry-depth 1024 --std "$standard" command Command.terl
    env -i ./command > ok 2>&1
    test ! -s ok

    # Allocate more than the ordinary 16 MiB arena at constant call depth.
    cat > Arena.terl <<'TERLAN'
module probe.Arena.
pair(n: Int): {Int, Int} -> {n, n + 1}.
consume(n: Int, acc: Int): Int ->
    if {
        n == 0 -> acc;
        _ ->
            let {a, b} = pair(n);
            consume(n - 1, acc + b - a)
    }.
pub main(): Int -> consume(400000, 0).
TERLAN
    local build=("$tools/Compile" --build --target linux-x86_64 --entry-fuel 64000000 --std "$standard")
    env -i "${build[@]}" small Arena.terl
    status=0
    env -i ./small > exhausted 2>&1 || status=$?
    test "$status" = 75
    env -i "${build[@]}" --entry-bytes 33554432 large Arena.terl
    env -i ./large > result
    test "$(cat result)" = 400000

    # Keep one large string alive through multiple collections. The next
    # doubling exceeds the capped host, but fits the ordinary host.
    cat > Growth.terl <<'TERLAN'
module probe.Growth.
grow(value: String, n: Int): Int ->
    if { n == 0 -> value.byte_size(); _ -> grow(value + value, n - 1) }.
pub main(): Int -> grow("x", 28).
TERLAN
    env -i "$tools/Compile" --build --std "$standard" growth.bin Growth.terl
    env -i "$tools/RunImage" --emit-host growth.bin growth --entry-bytes 268435456
    env -i "$tools/Compile" --build --target linux-x86_64-host --entry-bytes 268435456 --std "$standard" direct-growth Growth.terl
    cmp growth direct-growth
    status=0
    env -i ./growth > result 2> storage || status=$?
    test "$status" = 75
    test ! -s result
    grep -Fxq '[exec.limit] Execution reached a native storage limit' storage
    awk -F '[ =]' '
        /^arena_bytes=/ {
            if ($2 != 268435456 || $3 != "collections" || $4 < 1 ||
                $5 != "reclaimed_bytes" || $6 <= 0 ||
                $7 != "peak_pre_gc_bytes" || $8 > $2 ||
                $9 != "copied_bytes" || $10 < 134217728 ||
                $11 != "last_floor_bytes" || $12 < 0 ||
                $13 != "last_post_gc_bytes" || $14 - $12 < 134217728 ||
                $14 > $8 || NF != 14) exit 1
            seen++
        }
        END { if (seen != 1) exit 1 }
    ' storage
    status=0
    env -i ./growth 2>&- || status=$?
    test "$status" = 75
    env -i "$tools/RunImage" --emit-host growth.bin ordinary
    env -i ./ordinary > result 2> storage
    test ! -s storage
    test "$(cat result)" = 268435456
    for bad in 0 1025; do
        status=0
        env -i "$tools/RunImage" --emit-host sum.bin refused --entry-depth "$bad" > invalid 2>&1 || status=$?
        test "$status" = 80
        test ! -e refused
        grep -Fq 'Pass --emit-host or --emit-tests' invalid
    done
)

# Sampling must preserve arguments, guest charges and trap locations.
check_profile_samples() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/system/Profile.terl"
    local mode route setting status log flags command
    mkdir "$work/samples"
    cd "$work/samples"
    printf δ > first
    printf end > last
    env -i "$tools/Compile" --build --std "$standard" sample.bin "$source"
    for mode in limit over fail; do
        for route in source saved; do
            for setting in plain profile; do
                log="$mode.$route.$setting"
                flags=()
                if [[ $setting == profile ]]; then flags=(--profile); fi
                if [[ $route == source ]]; then
                    command=("$tools/Compile" --run --std "$standard" "${flags[@]}" "$source")
                else
                    command=("$tools/RunImage" sample.bin "${flags[@]}")
                fi
                status=0
                env -i "${command[@]}" -- "$mode" --profile > "$log" 2>&1 || status=$?
                if [[ $mode == fail ]]; then
                    test "$status" = 80
                    sed -nE 's/.*\[exec\.arithmetic\].*bytes ([0-9]+\.\.[0-9]+).*/\1/p' "$log" > "$log.trap"
                    test "$(wc -l < "$log.trap")" = 1
                    cmp "$log.trap" "$mode.source.plain.trap"
                else
                    test "$status" = 0
                    grep -Eq '(^| )main = true$' "$log"
                fi
                sed -nE '/^executed=1 failed=[01] completed_steps=[0-9]+ execute_ns=[0-9]+ trapped_steps=[0-9]+ allocated_bytes=[0-9]+ unmetered=0$/s/ execute_ns=[0-9]+//p' "$log" > "$log.cost"
                test "$(wc -l < "$log.cost")" = 1
                cmp "$log.cost" "$mode.source.plain.cost"
                if [[ $setting == plain ]]; then
                    if grep -Eq '^(sample|dropped_samples)=' "$log"; then exit 1; fi
                    continue
                fi
                grep '^sample=' "$log" > "$log.samples"
                awk '
                    !/^sample=[0-9]+\/[0-9]+@[0-9]+ (clock|read_bytes=[0-9]+) fuel=[0-9]+ bytes=[0-9]+$/ {exit 1}
                    $2 != (NR == 1 ? "read_bytes=2" : NR == 1024 ? "read_bytes=3" : "clock") {exit 1}
                    END {if (NR != 1024) exit 1}
                ' "$log.samples"
                cmp "$log.samples" "$mode.source.profile.samples"
                if [[ $mode == limit ]]; then
                    if grep -q '^dropped_samples=' "$log"; then exit 1; fi
                else
                    test "$(grep '^dropped_samples=' "$log")" = dropped_samples=2
                fi
            done
        done
    done
)
# Build once, vary the launch environment and execute from a Unicode path.
check_process_context() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/system/ProcessContext.terl"
    local keys=(--allow-environment TERLAN_CONTEXT --allow-environment TERLAN_EMPTY --allow-environment λ)
    local vars=(A=x TERLAN_CONTEXT_EXTRA=other TERLAN_CONTEXT=δ=𐀀 TERLAN_EMPTY= λ=π PWD=/incorrect)
    mkdir -p "$work/context/δ"
    cd "$work/context"
    env -i TERLAN_CONTEXT=compile "$tools/Compile" --build --std "$standard" context.bin "$source"
    env -i "$tools/Compile" --build --std "$standard" clean.bin "$source"
    cmp context.bin clean.bin
    env -i "$tools/RunImage" --emit-host context.bin replay
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" native "$source"
    cmp native replay
    env -i "$tools/Compile" --build --target linux-x86_64 --std "$standard" app "$source"
    cd δ
    env -i "${vars[@]}" "$tools/Compile" --run --std "$standard" "$source" -- "$PWD" hidden --allow-environment TERLAN_CONTEXT | grep -Fx "$source main = true"
    env -i "${vars[@]}" "$tools/Compile" --run "${keys[@]}" --std "$standard" "$source" -- "$PWD" read | grep -Fx "$source main = true"
    env -i "${vars[@]}" "$tools/RunImage" ../context.bin -- "$PWD" hidden --allow-environment TERLAN_CONTEXT | grep -Fx 'main = true'
    env -i "${vars[@]}" "$tools/RunImage" ../context.bin "${keys[@]}" -- "$PWD" read | grep -Fx 'main = true'
    env -i "${vars[@]}" ../native "$PWD" read | grep -Fx true
    env -i "${vars[@]}" ../app "$PWD" read | grep -Fx true
    local bad
    for bad in $'\xff' $'prefix\xe2\x82' $'\xed\xa0\x80' $'\xc0\x80'; do
        env -i TERLAN_CONTEXT="$bad" ../app "$PWD" hidden | grep -Fx true
        env -i TERLAN_CONTEXT="$bad" "$tools/RunImage" ../context.bin "${keys[@]}" -- "$PWD" hidden | grep -Fx 'main = true'
    done
    if env -i "$tools/RunImage" ../context.bin --allow-environment 'KEY=value'; then exit 1; fi

    # The interpreted compiler and its application require separate grants.
    cat > Main.terl <<'TERLAN'
import std.system.Environment.
module probe.Main.
pub main(): Bool -> Environment.contains("TERLAN_CONTEXT").
TERLAN
    local grant=(--allow-environment TERLAN_CONTEXT)
    local runner=("$tools/RunImage" --compiler-host "$tools/compiler.bin")
    env -i TERLAN_CONTEXT=δ "${runner[@]}" "${grant[@]}" -- --run "${grant[@]}" --std "$standard" Main.terl | grep -Fx 'Main.terl main = true'
    env -i TERLAN_CONTEXT=δ "${runner[@]}" -- --run "${grant[@]}" --std "$standard" Main.terl | grep -Fx 'Main.terl main = false'
    env -i TERLAN_CONTEXT=δ "${runner[@]}" "${grant[@]}" -- --run --std "$standard" Main.terl | grep -Fx 'Main.terl main = false'
)
# File templates must retain the visibility and argument rules of inline bodies.
check_file_templates() (
    local tools="$PWD/$tools" standard="$PWD/../../std" call code status
    mkdir -p "$work/templates/pages"
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" \
        "$work/template-replay" src ../vm/src tests/FileTemplateReplay.terls
    env -i "$work/template-replay" "$work/templates"
    cd "$work/templates"
    printf '%s\n' 'module pages.Card. pub template Card from "../label.txt" {title: String, #count: Int = 2}.' > pages/Card.terl
    printf '%s' '{title} {count + 1}' > label.txt
    for call in 'Card(title = "λ")' 'Card("λ")' 'Card("λ", 9)' 'Card(title = "λ", count = 9)' 'Card(false)'; do
        printf 'import pages.Card.{Card}. module app.Main. pub main(): String -> %s.\n' "$call" > Main.terl
        case "$call" in
            'Card("λ", 9)') code=call.arity ;;
            'Card(title = "λ", count = 9)') code=call.label ;;
            'Card(false)') code=lower.type ;;
            *) code= ;;
        esac
        status=0
        env -i "$tools/Compile" --build --std "$standard" app.bin pages/Card.terl Main.terl > result 2>&1 || status=$?
        if [[ -z $code ]]; then
            test "$status" = 0
            env -i "$tools/RunImage" app.bin | grep -Fx 'main = λ 3'
            rm -- app.bin
        else
            test "$status" = 80
            grep -F 'Main.terl:' result | grep -F "[$code]"
            test ! -e app.bin
        fi
    done
    # Reject mismatched attribute types and unsafe interpolation contexts
    # at their original HTML location, before publishing an image.
    local body
    cat >Bad.terl <<'TERLAN'
import std.template.Template.
module probe.Bad.
template Card from "bad.terl.html" {text: String, flag: Bool}.
pub main(): String -> Card("x", false).to_string().
TERLAN
    for body in '<p disabled={text}>' '<p class={flag}>' '<a href={flag}>' \
            '<script defer="{text}"></script>' '<link href="{flag}">' \
            '<script src="{text}.js"></script>' '<link href="{text}"suffix>' \
            '<script src="{text}{text}"></script>' '<link href="{text}>' \
            '<script src="{text}">{text}</script>' '<p style="{text}">' \
            '<script src="{text}"></script><style>{text}</style>' \
            '<a href="/find?q={flag}">' '<a href="/find#?q={text}">' \
            '<a href="javascript:bad?q={text}">' '<script src="//example.test/?q={text}"></script>' \
            '<a href="/ok?x={text}#{text}">' '<p onclick="/?x={text}">' \
            '<a href="pre{text}">' '<script>{text}</script>' '<p onclick={text}>' '<div title={text}suffix>' \
            '<style>{text}</style>' '<textarea></text{text}>' '<title></title {text}>' \
            '<textarea></textarea ><script>{text}</script>' '<script></scripted>{text}'; do
        printf '%s' "$body" > bad.terl.html
        case "$body" in
            '<p disabled={text}>'|'<p class={flag}>'|'<a href={flag}>'|'<script defer="{text}"></script>'|'<link href="{flag}">'|'<a href="/find?q={flag}">') code=lower.type ;;
            *) code=template.context ;;
        esac
        status=0
        env -i "$tools/Compile" --build --std "$standard" bad.bin Bad.terl > result 2>&1 || status=$?
        test "$status" = 80
        grep -F 'bad.terl.html:1:' result | grep -F "[$code]"
        test ! -e bad.bin
    done
    # Collection interpolation must check key types even for empty maps.
    cat > Bad.terl <<'TERLAN'
import std.collections.Map.
import std.template.Template.
module app.Bad.
template Config from "bad.terl.yaml" {items: Map[Int, String]}.
pub main(): String -> Config(Map[Int, String]()).
TERLAN
    printf '%s\n' 'name: λ' 'items: {items}' > bad.terl.yaml
    status=0
    env -i "$tools/Compile" --build --std "$standard" bad.bin Bad.terl > result 2>&1 || status=$?
    test "$status" = 80
    grep -F 'bad.terl.yaml:2:9 [lower.type]' result
    test ! -e bad.bin
)
# Exercise the same linked exit type across every launcher. A rejected
# command must not print a successful result or write a report.
check_application_status() (
    local tools="$PWD/$tools" standard="$PWD/../../std" status mode arg expected
    mkdir "$work/exit"
    cd "$work/exit"
    cat > Main.terl <<'TERLAN'
import std.core.Option.Some.
import std.io.Console.
import std.system.Arguments.
import std.system.ExitStatus.{ExitStatus as Status}.
module app.Main.
choice(arg: String): Status -> case arg {
    "accepted" -> (Console.println("report"); Status(0));
    "last" -> Status(255);
    "negative" -> Status(-1);
    "large" -> Status(256);
    "trap" -> Status(1 div (arg.byte_size() - 4));
    _ -> Status(2)
}.
pub main(): Status ->
    case Arguments.get(0) { Some(arg) -> choice(arg); _ -> Status(2) }.
TERLAN
    env -i "$tools/Compile" --build --std "$standard" app.bin Main.terl
    env -i "$tools/Compile" --build --std "$standard" --target linux-x86_64 app Main.terl
    env -i "$tools/Compile" --build --std "$standard" --target linux-x86_64-host host Main.terl
    env -i "$tools/RunImage" --emit-host app.bin replay
    cmp host replay
    for mode in direct saved app host; do
        for arg in accepted rejected last negative large trap; do
            status=0
            case "$mode" in
                direct) env -i "$tools/Compile" --run --std "$standard" Main.terl -- "$arg" ;;
                saved) env -i "$tools/RunImage" app.bin -- "$arg" ;;
                *) env -i "./$mode" "$arg" ;;
            esac > out 2> err || status=$?
            case "$arg" in
                accepted) expected=0; test "$(grep -c '^report$' out)" = 1 ;;
                rejected) expected=2 ;;
                last) expected=255 ;;
                *) case "$mode" in
                    direct|saved)
                        expected=80
                        if [[ $arg == trap ]]; then grep -Fq '[exec.arithmetic]' err
                        else grep -Fq 'Invalid process exit status' err; fi ;;
                    *) if [[ $arg == trap ]]; then expected=70; else expected=73; fi ;;
                esac ;;
            esac
            test "$status" = "$expected"
            if [[ $arg != accepted ]]; then ! grep -q '^report$' out || exit 1; fi
            if [[ $arg == accepted || $arg == rejected || $arg == last ]]; then
                test ! -s err
                if grep -Fq 'main =' out; then exit 1; fi
            fi
        done
    done
    printf 'module app.Data. pub main(): Int -> 2.\n' > Data.terl
    env -i "$tools/Compile" --run Data.terl | grep -Fxq 'Data.terl main = 2'
    env -i "$tools/Compile" --build --target linux-x86_64 data Data.terl
    env -i ./data | grep -Fxq 2
    cat > Command.terl <<'TERLAN'
import std.core.Option.Some.
import std.core.Result.{Err, Ok, Result}.
import std.system.{Arguments, ExitStatus}.
module app.Command.
pub main(): Result[ExitStatus, String] ->
    case Arguments.get(0) { Some(message) -> Err(message); _ -> Ok(ExitStatus(2)) }.
TERLAN
    env -i "$tools/Compile" --build --std "$standard" command.bin Command.terl
    env -i "$tools/RunImage" --emit-host command.bin command
    for mode in direct saved host; do
        for expected in 2 80; do
            local args=()
            if [[ $expected == 80 ]]; then args=('command failed'); fi
            status=0
            case "$mode" in
                direct) env -i "$tools/Compile" --run --std "$standard" Command.terl -- "${args[@]}" ;;
                saved) env -i "$tools/RunImage" command.bin -- "${args[@]}" ;;
                host) env -i ./command "${args[@]}" ;;
            esac > out 2> err || status=$?
            test "$status" = "$expected"
            if [[ $expected == 80 ]]; then grep -Fq 'command failed' err; else test ! -s err; fi
            if grep -Fq 'main =' out; then exit 1; fi
        done
    done
    printf 'import std.system.ExitStatus.\nExitStatus(2).\n' > Exit.terls
    env -i "$tools/Compile" --build --target linux-x86_64 --std "$standard" script Exit.terls
    status=0
    env -i ./script > out 2> err || status=$?
    test "$status" = 2
    test ! -s out && test ! -s err || exit 1
    printf 'module app.Pair. pub main(): {String,Int} -> {"exit_status",2}.\n' > Pair.terl
    env -i "$tools/Compile" --build pair.bin Pair.terl
    for mode in direct saved; do
        status=0
        case "$mode" in
            direct) env -i "$tools/Compile" --build --target linux-x86_64-host invalid Pair.terl ;;
            saved) env -i "$tools/RunImage" --emit-host pair.bin invalid ;;
        esac > out 2> err || status=$?
        test "$status" = 80
        grep -Fq '[native.entry_result]' err
        test ! -e invalid
    done
)
check_nested_append() (
    local input=../programs/inputs/io/TemporaryAppend.terl
    local shared=(--allow-temporary append- --allow-temporary-append append-/δ)
    mkdir "$work/nested-append"
    # Only the shared leaf may be written. Each side withholds one name.
    env -i TMPDIR="$work/nested-append" "$tools/RunImage" --compiler-host "$tools/compiler.bin" \
        "${shared[@]}" --allow-temporary-append append-/outer -- \
        --run --std ../../std "${shared[@]}" --allow-temporary-append append-/inner "$input" -- nested \
        | grep -Fx "$input main = true"
    test -z "$(ls -A "$work/nested-append")"
)

# Only an explicit host choice may lift the compiler's application limits.
# --run and --test inside the compiler must still launch ordinary entries.
check_compiler_policy() (
    local tools="$PWD/$tools" standard="$PWD/../../std" status=0
    mkdir "$work/policy"
    cd "$work/policy"
    local host=("$tools/RunImage" --compiler-host "$tools/compiler.bin")
    cat > Main.terl <<'TERLAN'
import std.vm.Execution.
module probe.Main.
pub main(): Int -> Execution.remaining_fuel().
@test pub bounded(): Bool -> Execution.remaining_fuel() <= 1_000_000.
TERLAN
    env -i "$tools/Compile" --build --std "$standard" direct.bin Main.terl
    env -i "${host[@]}" --allow-create guest.bin -- --build --std "$standard" guest.bin Main.terl
    cmp direct.bin guest.bin
    env -i "$tools/RunImage" direct.bin -- --compiler-host | grep -Fx 'main = 999999'
    env -i "${host[@]}" -- --run --std "$standard" Main.terl | grep -Fx 'Main.terl main = 999999'
    status=0
    env -i "${host[@]}" -- --run --std "$standard" "$standard/../compiler/programs/inputs/system/Exit.terl" > status.log 2>&1 || status=$?
    test "$status" = 2
    if grep -Eq 'main =|Source execution failed' status.log; then exit 1; fi
    env -i "${host[@]}" -- --test --std "$standard" Main.terl | grep -F 'bounded = ok'
    env -i "$tools/Compile" --build-tests --std "$standard" suite.bin Main.terl
    for image in suite.bin direct.bin; do
        status=0
        env -i "$tools/RunImage" --compiler-host "$image" > rejected.log 2>&1 || status=$?
        test "$status" = 80
        grep -Fq 'Expected a single trusted compiler command image' rejected.log
    done
    # Choosing the compiler policy does not authorize a write.
    status=0
    env -i "${host[@]}" -- --build --std "$standard" denied.bin Main.terl > denied.log 2>&1 || status=$?
    test "$status" = 80
    test ! -e denied.bin
)
# Retain the small application-budget compilation probes independently
# of the trusted compiler path.
check_receiver_demand() (
    local tools="$PWD/$tools" standard="$PWD/../../std" value
    mkdir "$work/receivers"
    cd "$work/receivers"
    for value in 42 true 1.5 '"hi"' '{true, 2}' 'Point {x: 2}'; do
        cat > Main.terl <<TERLAN
import std.core.Option.{Option, Some}.
module probe.Main.
struct Point {x: Int}.
make[T](x: T): Option[T] -> Some(x).
pub main(): Bool -> make($value).is_some().
TERLAN
        env -i "$tools/RunImage" "$tools/compiler.bin" -- --run --std "$standard" Main.terl | grep -Fx 'Main.terl main = true'
    done
    cat > Main.terl <<'TERLAN'
module probe.Main.
keep[T](x: T): T -> x.
pub main(): Bool -> keep(5).min(3) == 3.
TERLAN
    env -i "$tools/Compile" --run --std "$standard" Main.terl | grep -Fx 'Main.terl main = true'
    env -i "$tools/Compile" --build --std "$standard" scalar.bin Main.terl
    env -i "$tools/RunImage" scalar.bin | grep -Fx 'main = true'
    env -i "$tools/RunImage" --compiler-host "$tools/compiler.bin" --allow-create scalar-guest.bin -- \
        --build --std "$standard" scalar-guest.bin Main.terl
    cmp scalar.bin scalar-guest.bin
)
# A suite that writes files can request a separate replay directory.
check_emitted_suite() (
    local count=$1
    local coverage=("${@:3}")
    env -i "$tools/Compile" --build-tests --list --std "$standard" "${coverage[@]}" \
        --target linux-x86_64-tests "$work/suite" "${sources[@]}" > "$work/discovery"
    check_suite "${native_arguments[@]}"
    test "$(wc -l < "$work/passed")" = "$count"
    if [[ -n ${2:-} ]]; then cd "$2"; fi
    env -i "$tools/Compile" --build-tests --std "$standard" "${coverage[@]}" suite.bin "${sources[@]}"
    env -i "$tools/RunImage" --emit-tests suite.bin replay
    cmp "$work/suite" replay
    mv replay "$work/suite"
    check_suite "${native_arguments[@]}"
    rm -- "$work/suite"
)

check_host_suite() {
    check_live_suite "$@"
    cmp direct.charges saved.charges
}

# Native grants are opt-in. The interpreter receives the full launch policy.
check_live_suite() {
    local count=$1 mode coverage=()
    shift
    while [[ ${1:-} == --coverage-source ]]; do
        coverage+=(--coverage-source "$2")
        shift 2
    done
    if ((${#coverage[@]})); then coverage=(--coverage-threshold 100 "${coverage[@]}"); fi
    local grants=("$@")
    check_emitted_suite "$count" "" "${coverage[@]}"
    env -i "$tools/Compile" --test --profile "${coverage[@]}" "${grants[@]}" --std "$standard" "${sources[@]}" > direct 2>&1
    env -i "$tools/RunImage" suite.bin --profile "${grants[@]}" > saved 2>&1
    for mode in direct saved; do
        grep -q "^executed=$count failed=0 .* trapped_steps=0 .* unmetered=0$" "$mode"
        awk '/ = ok$/ {print $(NF-2)}' "$mode" | sort | cmp - "$work/expected"
        awk '/^module_id=/ && / ok=true$/ {
            for (i=2; i<=NF; i++) if ($i ~ /^execute_ns=/) print $1, $(i-1), $(NF-2), $(NF-1)
        }' "$mode" > "$mode.charges"
        test "$(wc -l < "$mode.charges")" = "$count"
    done
}

# The focused Linux gate observes the actual descriptors without adding
# diagnostic hooks to the VM. Each launch in CleanupTest ends with no
# live descriptors, even when the kernel reuses their numbers.
check_tcp_trace() {
    awk '
        BEGIN {
            # Last operation before teardown for each run in one round.
            split("read read listen accept prefix sent read read read prefix prefix", expected)
        }
        function reject() {
            print "Unexpected TCP effect at launch", launches, "line", NR, $0 > "/dev/stderr"
            failed = 1
            exit 1
        }
        function acquire(kind) {
            if ($NF !~ /^[0-9]+$/ || ($NF in live)) reject()
            live[$NF] = kind
            active++
            state = kind
        }
        $2 ~ /^socket\(/ {
            if (!active) {
                launches++
                pid = $1
                acquire("listen")
            } else {
                if ($1 != pid || state != "listen") reject()
                acquire("client")
            }
            next
        }
        !launches { next } # Reading the test image precedes the first launch.
        {
            if ($1 != pid) reject()
            split($2, fields, /[(),]/)
            fd = fields[2]
            if (!(fd in live)) reject()
        }
        $2 ~ /^accept4\(/ {
            if (state != "client" || live[fd] != "listen") reject()
            acquire("accept")
            next
        }
        $2 ~ /^sendto\(/ {
            if (live[fd] != "client") reject()
            if (state == "accept" && $3 == "\"a\"," && $NF == 1) state = "prefix"
            else if (state == "prefix" && $3 == "\"bc\"," && $NF == 2) state = "sent"
            else reject()
            writes++
            next
        }
        $2 ~ /^read\(/ {
            if (state != "sent" || live[fd] != "accept" || $3 != "\"abc\"," || $NF != 3) reject()
            state = "read"
            next
        }
        $2 ~ /^close\(/ {
            if ($NF != 0 || state != expected[1 + (launches - 1) % 11]) reject()
            delete live[fd]
            active--
            closes++
            next
        }
        { reject() }
        END {
            if (failed || active || launches != 65 * 11) exit 1
            print "Verified TCP launches=" launches, "writes=" writes, "closes=" closes
        }
    ' "$1"
}

check_tcp() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$standard/vm/TcpTest.terl" "$standard/../tests/language/VmTcpProgressTest.terl")
    local programs="$PWD/../programs" vm="$PWD/../vm/src"
    local probe="$programs/inputs/system/SocketLifecycle.terl"
    mkdir "$work/tcp"
    cd "$work/tcp"
    check_live_suite 6 --allow-tcp 127.0.0.1
    env -i "$tools/Compile" --build --std "$standard" client.bin "$programs/inputs/system/SocketClient.terl"
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --std "$standard" \
        cleanup "$vm" "$programs/tests/sockets/CleanupTest.terl"
    local trace=()
    if [[ ${1:-} == trace ]]; then
        trace=("$(command -v strace)" -f -qq -e signal=none -e trace=socket,accept4,sendto,read,close -o calls)
    fi
    env -i "${trace[@]}" ./cleanup | grep -F 'cancellation_returns_all_listener_and_stream_slots = ok'
    if [[ ${1:-} == trace ]]; then check_tcp_trace calls; fi
    env -i "$tools/Compile" --run --allow-process --std "$standard" "$probe" | grep -F 'main = true'
    env -i "$tools/Compile" --build --std "$standard" admission.bin "$probe"
    env -i "$tools/RunImage" admission.bin --allow-tcp 127.0.0.2 | grep -Fx 'main = true'
    env -i "$tools/RunImage" admission.bin --allow-tcp localhost | grep -Fx 'main = false'
    local grant status
    for grant in 127.00.0.1 127.0.0.256 localhost; do
        status=0
        env -i "$tools/Compile" --run --allow-tcp 127.0.0.1 --allow-tcp "$grant" --std "$standard" "$probe" > rejected 2>&1 || status=$?
        test "$status" = 80
        grep -Fq 'Expected --fmt' rejected
        status=0
        env -i "$tools/RunImage" admission.bin --allow-tcp 127.0.0.1 --allow-tcp "$grant" > rejected 2>&1 || status=$?
        test "$status" = 80
        grep -Fq 'Pass an image' rejected
    done
)

check_ports() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$standard/vm/PortTest.terl" "$standard/../tests/language/VmPortProgressTest.terl")
    mkdir "$work/ports"
    cd "$work/ports"
    # The number of guest polls depends on when the OS schedules the child.
    check_live_suite 11 --allow-process --allow-temporary terlan-port-test. \
        --allow-temporary-publish terlan-port-progress. --allow-temporary terlan-port-cancel.
    cat > Admission.terl <<'TERLAN'
import std.core.Result.{Err, Ok}.
import std.vm.Port.{Command, PortSpawnFailed, close, open}.
module probe.Admission.

pub main(): Bool ->
    case Command("/bin/true", [], []).open() {
        Err(error) -> error.code == PortSpawnFailed;
        Ok(port) ->
            _ <- port.close();
            false
    }.
TERLAN
    env -i "$tools/Compile" --run --std "$standard" Admission.terl | grep -F 'main = true'
    env -i "$tools/Compile" --build --std "$standard" admission.bin Admission.terl
    env -i "$tools/RunImage" admission.bin | grep -Fx 'main = true'
    env -i "$tools/RunImage" admission.bin --allow-process | grep -Fx 'main = false'
)

check_cell_updates() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$PWD/../programs/inputs/json/CellTest.terl")
    mkdir "$work/cells"
    cd "$work/cells"
    check_host_suite 2
)

check_postgres_rows() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$standard/db/PostgresTest.terl" "$standard/db/PostgresRowTest.terl")
    mkdir "$work/postgres-rows"
    cd "$work/postgres-rows"
    check_host_suite 7
)

check_candidate_plan() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local ctl="$PWD/../../scripts/release_control/src/release_control"
    local reports="$PWD/../../scripts/self_validation/release_reports/src/release_reports"
    local sources=("$ctl"/{CandidatePlan,CandidatePlanTest,Support}.terl
        "$reports"/{CompilerInputs,ManagedProfile,MulticoreProfile,ReportContract,Target}.terl)
    local root=.terlan-candidate-plan path
    local grants=(--allow-create "$root" --allow-remove-tree "$root" --allow-delete "$root/Cargo.lock"
        --allow-create "$root/compiler/frontend/_build/native"
        --allow-write "$root/compiler/frontend/_build/native/Compile"
        --allow-write "$root/compiler/frontend/_build/native/RunImage"
        --allow-write "$root/compiler/frontend/_build/native/compiler.bin"
        --allow-create "$root/target/quality" --allow-replace "$root/target/quality/release-candidate-plan.json")
    while IFS= read -r path; do
        [[ $path != */* ]] || grants+=(--allow-create "$root/${path%/*}")
        grants+=(--allow-write "$root/$path")
    done < <(sed -n '/^pub input_paths()/,/^    \]\./s/^        "\(.*\)",$/\1/p' "$ctl/CandidatePlan.terl")
    local bundle=.terlan-compiler-handoff
    grants+=(--allow-create "$bundle" --allow-remove-tree "$bundle"
        --allow-metadata "$bundle/Compile" --allow-metadata "$bundle/RunImage")
    for path in Compile RunImage compiler.bin release-candidate-plan.json extra; do
        grants+=(--allow-write "$bundle/$path")
    done
    mkdir "$work/plan"
    cd "$work/plan"
    check_host_suite 2 --coverage-source "$ctl/CandidatePlan.terl" \
        --coverage-source "$reports/CompilerInputs.terl" \
        "${grants[@]}"
    test ! -e "$root"
    test ! -e "$bundle"
)

check_multicore_measurements() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local package="$PWD/../../scripts/self_validation"
    local inputs="$package/release_reports/src/release_reports/MulticoreInputs.terl"
    local promotion="$package/release_promotion/src/release_promotion"
    local sources=("$inputs" "${inputs%/*}"/{AotInputs,AotSanitizer,CompilerInputs,ManagedProfile,MulticoreFixture,MulticoreProfile,ReportContract,Target}.terl
        "$promotion"/{OwnerArtifacts,OwnerCommit,OwnerStorage,OwnerNative,CandidateFiles}.terl
        "$promotion"/{OwnerDirectory,OwnerDirectoryContract,NativeActivity,ProcessActivity,ActivityField}.terl
        "$package/release_closeout/src/release_closeout/MulticoreEvidenceTest.terl"
        "$PWD/../programs/inputs/release_validation/MulticoreTest.terl")
    local root="$work/measurements/repository" path
    local grants=(--allow-git "$root" --allow-write "$root/untracked" --allow-delete "$root/untracked"
        --allow-write "$root/target/measurement.json" --allow-delete "$root/target/measurement.json"
        --allow-create "$root/target/quality" --allow-remove-tree "$root/target/quality"
        --allow-write "$root/target/quality/output.json" --allow-delete "$root/target/quality/output.json")
    mkdir -p "$root/target"
    cd "$root"
    printf '/target/\n' > .gitignore
    env -i GIT_CONFIG_NOSYSTEM=1 /usr/bin/git init -q
    env -i GIT_CONFIG_NOSYSTEM=1 /usr/bin/git add .gitignore
    env -i GIT_CONFIG_NOSYSTEM=1 /usr/bin/git -c user.email=test@example.org -c user.name=test commit -qm initial
    for path in memory-model memory-model-tsan thread-sanitizer-report release-closeout; do
        path="$root/target/quality/vm-multicore-$path.json"
        grants+=(--allow-write "$path" --allow-delete "$path")
    done
    cd ..
    check_host_suite 10 --coverage-source "$inputs" --coverage-source "${inputs%/*}/MulticoreProfile.terl" "${grants[@]}"
    test ! -e "$root/untracked"
    test ! -e "$root/target/quality"
)

check_publication_bundle() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local package="$PWD/../../scripts/self_validation" root out file
    local promotion="$package/release_promotion/src/release_promotion"
    local sources=("$promotion"/{CandidateFiles,CandidateFixture,PublicationBundle,PublicationBundleTest}.terl
        "$package/release_reports/src/release_reports/"{ManagedProfile,MulticoreProfile,ReportContract}.terl)
    local grants=(--allow-temporary-publish terlan-publication-candidate-fixture-)
    mkdir "$work/publication-bundle"
    cd "$work/publication-bundle"
    for root in .bundle-test .bundle-invalid .bundle-candidate; do
        grants+=(--allow-create "$root" --allow-remove-tree "$root" --allow-create "$root/dist"
            --allow-create "$root/target" --allow-create "$root/target/quality"
            --allow-write "$root/dist/archive.tar.gz" --allow-write "$root/target/quality/release-candidate-plan.json")
        for out in "$root/target/publication-bundle"{,.building}; do
            grants+=(--allow-create "$out" --allow-remove-tree "$out" --allow-create "$out/dist")
            for file in bundle.sha256 candidate-plan.json publication-plan.json dist/archive.tar.gz; do
                grants+=(--allow-create "$out/$file")
            done
        done
    done
    check_host_suite 4 --coverage-source "$promotion/PublicationBundle.terl" \
        --coverage-source "$promotion/CandidateFixture.terl" "${grants[@]}"
    for root in .bundle-test .bundle-invalid .bundle-candidate; do test ! -e "$root"; done
)

check_preparation_reports() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local package="$PWD/../../scripts/self_validation"
    local promotion="$package/release_promotion/src/release_promotion"
    local sources=("$promotion"/{EvidenceReports,EvidenceReportsTest,OwnerStorage,Preflight,PreflightReport,Readiness,SealedFixture,SealedReports}.terl
        "$package/release_reports/src/release_reports/"{AotSanitizer,ManagedProfile,MulticoreFixture,MulticoreInputs,MulticoreProfile,PlatformMatrix,ReportContract,Target}.terl)
    local root=.terlan-evidence-admission name
    local grants=(--allow-create "$root" --allow-remove-tree "$root" --allow-create "$root/dist"
        --allow-create "$root/target/quality" --allow-create "$root/docs/release"
        --allow-write "$root/docs/release/PUBLISHABLE_DOCUMENTATION.tsv"
        --allow-write "$root/dist/terlan-release.json" --allow-write "$root/dist/terlc-linux-x86_64.tar.gz")
    for name in tvm-aot-platform-matrix-report tvm-aot-thread-sanitizer-report vm-multicore-thread-sanitizer-report \
        vm-multicore-memory-model-tsan vm-multicore-memory-model vm-multicore-release-closeout \
        release-readiness-attestation-report release-staged-distribution-verification-report \
        release-support-manifest release-preflight-report; do
        grants+=(--allow-write "$root/target/quality/$name.json")
    done
    mkdir "$work/preparation-reports"
    cd "$work/preparation-reports"
    check_host_suite 4 --coverage-source "$promotion/SealedReports.terl" \
        --coverage-source "$package/release_reports/src/release_reports/PlatformMatrix.terl" "${grants[@]}"
    test ! -e "$root"
)

# Require the same guest charges and owner publications from source and
# the saved image. The mailbox matrix must migrate a live actor in each
# case, including records, options, results and nested collections.
check_scheduler_replay() (
    local entry count group width mode status invalid source
    local suites="$vm/../programs/tests"
    local permissions=()
    for entry in "actors:$actor_test_count" mail:51 tasks:21 supervision:22 channels:11 inbox:8 \
        Cluster:33 DistributedState:19 DistributedStorage:25 Fault:15 ModelSync:10 GenServer:5 Process:12 Scheduler:16 Task:9 Timeout:7 VmRecordMessage:5 VmServiceActor:5 \
        VmMailboxIdentity:10 VmNominalIdentity:2 VmSupervisorPolicy:3 VmSupervisorRestart:14 \
        VmSupervisorRuntime:1 VmTemporaryChild:3; do
        group=${entry%:*}
        count=${entry#*:}
        permissions=()
        case "$group" in
            Vm*) source="$standard/../tests/language/${group}Test.terl" ;;
            [A-Z]*) source="$standard/vm/${group}Test.terl" ;;
            *) source="$suites/$group" ;;
        esac
        local coverage=()
        if [[ $group == Cluster ]]; then
            coverage=(--coverage-threshold 100 --coverage-source "$standard/vm/Cluster.terl")
        fi
        if [[ $group == VmSupervisorRuntime ]]; then
            permissions=(--allow-temporary terlan-supervision- --allow-temporary-store terlan-supervision-/counter.log)
        fi
        rm -f -- pool.bin
        env -i "$tools/Compile" --build-tests --std "$standard" "${coverage[@]}" pool.bin "$source"
        for width in 2 4; do
            env -i "$tools/Compile" --test --profile --schedulers "$width" --std "$standard" "${coverage[@]}" "${permissions[@]}" "$source" > direct 2>&1 ||
                { tail -30 direct; exit 1; }
            env -i "$tools/RunImage" pool.bin --profile --schedulers "$width" "${permissions[@]}" > saved 2>&1 ||
                { tail -30 saved; exit 1; }
            for mode in direct saved; do
                grep -q "^executed=$count failed=0 .* trapped_steps=0 .* unmetered=0$" "$mode"
                awk '/^module_id=/ && / ok=true$/ {
                    for (i=2; i<=NF; i++) if ($i ~ /^execute_ns=/) print $1, $(i-1), $(NF-2), $(NF-1)
                }
                /^resumes=/ {print}' "$mode" > "$mode.profile"
                test "$(grep -c '^module_id=' "$mode.profile")" = "$count"
                test "$(grep -c '^resumes=' "$mode.profile")" = "$count"
            done
            cmp direct.profile saved.profile
            if [[ "$group" == mail ]]; then
                awk '/^module_id=/ {actor = ($2 ~ /^actor_/)}
                    /^resumes=/ && actor {
                        if ($0 !~ / transferred_actors=[1-9][0-9]* rejected_transfers=0$/) exit 1
                        moved++
                    }
                    END {if (moved < 21) exit 1}' saved.profile
            fi
            echo "schedulers=$width suite=$group passed=$count"
        done
    done
    for invalid in 0 33 02 -1 twice; do
        local flags=(--schedulers "$invalid")
        if [[ "$invalid" == twice ]]; then flags=(--schedulers 1 --schedulers 2); fi
        status=0
        env -i "$tools/Compile" --test "${flags[@]}" --std "$standard" "$suites/inbox" > bad 2>&1 || status=$?
        test "$status" = 80
        status=0
        env -i "$tools/RunImage" pool.bin "${flags[@]}" > bad 2>&1 || status=$?
        test "$status" = 80
    done
    local probe="$suites/actors/Scheduling.terl"
    env -i "$tools/Compile" --build --std "$standard" rotation.bin "$probe"
    for width in 1 32; do
        env -i "$tools/Compile" --run --schedulers "$width" --profile --std "$standard" "$probe" > direct 2>&1
        env -i "$tools/RunImage" rotation.bin --profile --schedulers "$width" > saved 2>&1
        for mode in direct saved; do
            grep -q 'main = true$' "$mode"
            grep '^resumes=' "$mode" > "$mode.profile"
        done
        cmp direct.profile saved.profile
        if [[ $width == 32 ]]; then grep -Eq 'owner_switches=[1-9][0-9]* transferred_actors=[1-9]' saved.profile; fi
    done
    # A scheduler change cannot refill a launch budget.
    for mode in direct saved; do
        local run=("$tools/Compile" --run --std "$standard")
        local inputs=("$probe")
        if [[ $mode == saved ]]; then run=("$tools/RunImage" rotation.bin); inputs=(); fi
        status=0
        env -i "${run[@]}" --schedulers 2 --entry-fuel 24 "${inputs[@]}" > bad 2>&1 || status=$?
        test "$status" = 80
        grep -Fq '[exec.fuel]' bad
    done

    # A blocked launch must identify the same source span after a move.
    cat > Blocked.terl <<'TERLAN'
import std.core.Unit.
import std.vm.Process.
module probe.Blocked.

pub spawn_9665(): Unit ->
    _ <- Process.receive[Int]();
    Unit.

pub main(): Bool ->
    _ <- Process.entry[Int](9665).spawn();
    _ <- Process.entry[Int](9665).spawn();
    _ <- Process.entry[Int](9665).spawn();
    Process.receive[Bool]().unwrap().
TERLAN
    env -i "$tools/Compile" --build --std "$standard" blocked.bin Blocked.terl
    local site='Process.receive[Bool]()' start
    start=$(grep -boF "$site" Blocked.terl | cut -d: -f1)
    for width in 1 2 3 32; do
        for mode in direct saved; do
            run=("$tools/Compile" --run --std "$standard")
            inputs=(Blocked.terl)
            if [[ $mode == saved ]]; then run=("$tools/RunImage" blocked.bin); inputs=(); fi
            status=0
            env -i "${run[@]}" --profile --schedulers "$width" "${inputs[@]}" > bad 2>&1 || status=$?
            test "$status" = 80
            grep -F '[exec.blocked]' bad | grep -Fq "bytes $start..$((start + ${#site}))"
            grep '^resumes=' bad > "$mode.profile"
        done
        cmp direct.profile saved.profile
    done

    # OS polling varies. Require a switch, a transfer and real I/O on
    # every path, including cancellation of a reader with a live child.
    local ports="$standard/../tests/language/VmPortProgressTest.terl"
    local grants=(--allow-process --allow-temporary-publish terlan-port-progress. --allow-temporary terlan-port-cancel.)
    env -i "$tools/Compile" --build-tests --std "$standard" ports.bin "$ports"
    for width in 2 4; do
        env -i "$tools/Compile" --test --profile --schedulers "$width" "${grants[@]}" --std "$standard" "$ports" > direct 2>&1
        env -i "$tools/RunImage" ports.bin --profile --schedulers "$width" "${grants[@]}" > saved 2>&1
        for mode in direct saved; do
            grep -q '^executed=3 failed=0 .* trapped_steps=0 .* unmetered=0$' "$mode"
            test "$(grep -Ec '^resumes=.* owner_switches=[1-9][0-9]* transferred_actors=[1-9][0-9]* rejected_transfers=0 pipe_events=[1-9]' "$mode")" = 3
        done
        echo "schedulers=$width suite=ports passed=3"
    done
)

# Allow equality checks on the complete transport frame only in this test
# library. Applications cannot extract the bytes or forge a receipt.
check_cluster_wire() (
    local sources=("$vm/../programs/inputs/store/ClusterWireTest.terl")
    mkdir "$work/wire"
    cd "$work/wire"
    tar -C "$standard" --exclude=_build --exclude=.terlan -cf - . | tar -C "$work/wire" -xf -
    local standard="$work/wire"
    cat >> "$standard/vm/Cluster.terl" <<'TERLAN'

pub (frame: Frame) matches_wire(expected: Bytes): Bool -> frame.#bytes == expected.
TERLAN
    check_host_suite 20
)

check_work_stealing() (
    local tools="$PWD/$tools" standard="$PWD/../../std" vm="$PWD/../vm"
    local sources=("$vm/src/vm/runtime/"{ServiceClass,ServiceCounts,ServiceCycle,StealingError,WorkDirective,WorkSnapshot,WorkStealing}.terl)
    local coverage=() source
    for source in "${sources[@]}"; do coverage+=(--coverage-source "$source"); done
    sources+=("$vm/tests/vm/WorkStealingTest.terl")
    mkdir "$work/stealing" "$work/scheduling" "$work/placement"
    cd "$work/stealing"
    check_host_suite 13 "${coverage[@]}"
    cd "$work/scheduling"
    sources=("$vm/../programs/tests/actors/Scheduling.terl")
    check_host_suite 4
    mkdir "$work/construction"
    cd "$work/construction"
    sources=("$vm/../programs/tests/actors/Construction.terl")
    check_host_suite 23
    cd "$work/placement"
    sources=("$standard/vm/SchedulerTest.terl")
    check_host_suite 16 --coverage-source "$standard/vm/Scheduler.terl" \
        --coverage-source "$standard/vm/MigrationPhase.terl"
    mkdir "$work/distributed"
    cd "$work/distributed"
    sources=("$standard/vm/DistributedStateTest.terl")
    check_host_suite 19 --coverage-source "$standard/vm/DistributedState.terl" \
        --coverage-source "$standard/vm/Payload.terl"
    mkdir "$work/distributed-storage"
    cd "$work/distributed-storage"
    sources=("$standard/vm/DistributedStorageTest.terl")
    check_host_suite 25
    mkdir "$work/fault"
    cd "$work/fault"
    sources=("$standard/vm/FaultTest.terl")
    check_host_suite 15 --coverage-source "$standard/vm/Fault.terl" \
        --coverage-source "$standard/vm/OwnedServer.terl"
    mkdir "$work/model-sync"
    cd "$work/model-sync"
    sources=("$standard/vm/ModelSyncTest.terl")
    check_host_suite 10 --coverage-source "$standard/vm/ModelSync.terl"
    mkdir "$work/terms"
    cd "$work/terms"
    sources=("$vm/src" "$vm/tests/vm/TermEncoderTest.terl")
    check_host_suite 5 --coverage-source "$vm/src/vm/runtime/TermEncoder.terl"
    mkdir "$work/cluster"
    cd "$work/cluster"
    sources=("$standard/vm/ClusterTest.terl")
    check_host_suite 33 --coverage-source "$standard/vm/Cluster.terl"
    check_cluster_wire
    mkdir "$work/pool"
    cd "$work/pool"
    sources=("$vm/src" "$vm/tests/vm/SchedulerPoolTest.terl")
    check_host_suite 8 --coverage-source "$vm/src/vm/runtime/ActorDirectory.terl" \
        --coverage-source "$vm/src/vm/runtime/SchedulerPool.terl"
    check_scheduler_replay
)

check_guest_index() (
    local tools="$PWD/$tools" standard="$PWD/../../std" vm="$PWD/../vm" name mode
    local sources=("$vm/src" "$vm/tests/vm/"{OrderedIndex,ValueIdentity}Test.terl)
    local coverage=() native_arguments=()
    for name in KeyEntry KeyTrie ValueHash ValueIdentity OrderedIndex; do
        coverage+=(--coverage-source "$vm/src/vm/runtime/$name.terl")
    done
    mkdir "$work/guest-index"
    cd "$work/guest-index"
    check_host_suite 9 "${coverage[@]}"
    mkdir "$work/view-index"
    cd "$work/view-index"
    sources=("$vm/../programs/inputs/snapshots/ViewIndexTest.terl")
    check_host_suite 4 --coverage-source "${sources[0]}"
    for mode in direct saved; do
        awk '/^module_id=/ {
            for (i=1; i<=NF; i++) if ($i ~ /^host_steps=/) print $(i-2), $i
        }' "$mode" > "$mode.work"
    done
    test "$(wc -l < direct.work)" = 4
    cmp direct.work saved.work
    cat direct.work
    mkdir "$work/index-ownership"
    cd "$work/index-ownership"
    sources=("$vm/../programs/inputs/snapshots/OwnershipTest.terl")
    check_host_suite 8 --coverage-source "${sources[0]}"
)

check_managed_lists() (
    local tools="$PWD/$tools" standard="$PWD/../../std" vm="$PWD/../vm"
    local reports="$PWD/../../scripts/self_validation/release_reports/src/release_reports"
    local sources=("$vm/src/vm/runtime/"{ListBlock,ListProfile,ManagedList}.terl
        "$vm/tests/vm/ManagedListTest.terl" "$PWD/../programs/inputs/release_validation/BlockMatrixTest.terl")
    local programs="$PWD/../programs/tests"
    mkdir "$work/blocks" "$work/profile" "$work/visible-keys"
    cd "$work/blocks"
    check_host_suite 15 --coverage-source "${sources[0]}" --coverage-source "${sources[2]}"
    cd "$work/visible-keys"
    sources=("$programs/snapshots/EqualKeys.terl" "$programs/actors/Cursors.terl" "$programs/snapshots/Traversal.terl")
    check_host_suite 5 --coverage-source "${sources[0]}" --coverage-source "${sources[1]}" --coverage-source "${sources[2]}"
    cd "$work/profile"
    sources=("$reports"/{ManagedProfile,MulticoreProfile,ReportContract,ReportContractTest}.terl)
    check_host_suite 6 --coverage-source "$reports/ManagedProfile.terl"
)

# Use a private checkout with the real candidate controller and list profile.
# Synthetic platform and multicore inputs do not certify instrumentation.
check_aot_candidate() (
    local repo="$(cd "$standard/.." && pwd)" parent="$PWD"
    local native=compiler/frontend/_build/native quality=target/quality
    local plan="$quality/release-candidate-plan.json"
    local report="$quality/tvm-aot-release-closeout-report.json"
    local digest path
    source "$repo/scripts/ci/candidate_fixture.sh"
    mkdir candidate
    commit_candidate_fixture "$repo" "$parent/candidate"
    cat > Measurements.terls <<'TERLAN'
import release_promotion.{PreparationAotTest, PreparationMulticoreTest}.
import std.core.Unit.
import std.system.Environment.
import std.vcs.Git.
import std.core.Result.{Ok}.

prepare(): Bool ->
    let root = Environment.current_directory();
    when { Ok(identity) <- Git.source_tree_identity(root) } else { _ -> false };
    PreparationMulticoreTest.evidence(root) and PreparationAotTest.measurements(root, identity.revision).

assert(prepare());
Unit.
TERLAN
    env -i "$tools/Compile" --build --std "$standard" measurements.bin Measurements.terls \
        "$promotion/src" "$package/release_reports/src"
    env -i "$tools/RunImage" --emit-host measurements.bin measurements
    cd candidate
    mkdir -p "$native" target/tools
    cp -p "$tools"/{Compile,RunImage,compiler.bin} "$native/"
    ln -s "$standard" std
    echo /std >> .git/info/exclude
    cp -p "$tools/RunImage" target/tools/vm
    cp "$parent/matrix.bin" target/tools/matrix.bin
    GITHUB_SHA=$(git rev-parse HEAD)
    export GITHUB_SHA
    bash scripts/ci/candidate_plan.sh plan > "$parent/rendered"
    cmp "$parent/rendered" "$plan"
    bash scripts/ci/candidate_plan.sh verify-plan
    read -r digest _ < compiler/frontend/_build/candidate-plan.sha256
    local profile=("${run[@]}" make --no-print-directory -f mk/vm-checks.mk tvm-managed-list-profile-benchmark-check)
    mv "$native/Compile" "$parent/withheld"
    if "${profile[@]}"; then exit 1; fi
    test ! -e "$quality/tvm-managed-list-profile.json"
    mv "$parent/withheld" "$native/Compile"
    "${profile[@]}"
    "${run[@]}" "$parent/measurements"
    printf '{"schema":"fixture.hosted.v1"}\n' > "$quality/hosted-candidate-validation.json"
    local owner=("$parent/promotion" prepare-aot-release-record target/tools/vm target/tools/matrix.bin)
    local trusted=("${run[@]}" TERLAN_CANDIDATE_PLAN_SHA256="$digest")
    local verify=("$tools/RunImage" "$parent/matrix.bin" --allow-git "$PWD"
        --allow-environment TERLAN_CANDIDATE_PLAN_SHA256 -- release-verify)
    if "${run[@]}" "${owner[@]}"; then exit 1; fi
    "${trusted[@]}" "${owner[@]}"
    cp "$report" "$parent/original"
    "${trusted[@]}" "${verify[@]}"
    "${trusted[@]}" bash scripts/ci/aot_report.sh record
    cmp "$report" "$parent/original"
    # Keep the trust anchor outside the checkout under test. Exercise the
    # same full controller plan and prepared report on all four paths.
    printf '%s' "$digest" > "$parent/digest"
    sed "s/$digest/invalid/" "$report" > "$quality/changed-report.json"
    local reports="$package/release_reports/src/release_reports"
    local sources=("$reports"/{AotInputs,AotSanitizer,CompilerInputs,ManagedProfile,MulticoreProfile,ReportContract,Target}.terl
        "$repo/compiler/programs/inputs/release_validation/AotTest.terl")
    local sanitizer="$PWD/$quality/tvm-aot-thread-sanitizer-report.json"
    (cd "$parent" && check_host_suite 4 --coverage-source "$reports/AotInputs.terl" \
        --coverage-source "$reports/AotSanitizer.terl" --coverage-source "$reports/Target.terl" \
        --allow-git "$parent/candidate" --allow-write "$sanitizer" --allow-delete "$sanitizer")
    test ! -e "$sanitizer"
    if "${run[@]}" TERLAN_CANDIDATE_PLAN_SHA256="${GITHUB_SHA}" "${verify[@]}"; then exit 1; fi
    for path in "$plan" "$native/Compile" "$native/RunImage" "$native/compiler.bin" target/tools/vm; do
        cp -p "$path" "$parent/pristine"
        printf x >> "$path"
        if "${trusted[@]}" TERLAN_PROCESS_ACTIVITY_LOG="$parent/unexpected.jsonl" "${owner[@]}"; then exit 1; fi
        test ! -s "$parent/unexpected.jsonl"
        cmp "$report" "$parent/original"
        if [[ $path != target/tools/vm ]] && "${trusted[@]}" bash scripts/ci/aot_report.sh verify; then exit 1; fi
        if [[ $path != target/tools/vm ]] && "${trusted[@]}" "${verify[@]}"; then exit 1; fi
        mv "$parent/pristine" "$path"
    done
    sed -i "s/$digest/invalid/" "$report"
    if "${trusted[@]}" bash scripts/ci/aot_report.sh verify; then exit 1; fi
    "${trusted[@]}" "${owner[@]}"
    cmp "$report" "$parent/original"
    "${trusted[@]}" bash scripts/ci/aot_report.sh verify
    local graph=("$parent/promotion" prepare-release-reports target/tools/vm target/tools/matrix.bin)
    "${trusted[@]}" "${graph[@]}" | tee "$parent/cold"
    grep -F 'completed=3 reused=0' "$parent/cold"
    "${trusted[@]}" "${graph[@]}" | tee "$parent/warm"
    grep -F 'completed=0 reused=3' "$parent/warm"
    "${trusted[@]}" bash scripts/ci/aot_report.sh verify
    # Exercise the real hosted rule inside the isolated single-owner checkout.
    # The promotion executable is already built. No external coverage job runs.
    local hosted=("${profile[@]}" TERLAN_RUST_COVERAGE_SCOPE=hosted-source TERLAN_RUST_COVERAGE_CONTEXT=fixture
        TERLAN_RELEASE_PROMOTION="$parent/promotion" -o terlan-release-promotion-bootstrap -o publish-preparation-lock-directory)
    "${hosted[@]}" | tee "$parent/reused"
    grep -F 'managed-list-profile reused: zero producer launches' "$parent/reused"
    cp "$quality/tvm-managed-list-profile.json" "$parent/preserved"
    mv "$native/Compile" "$parent/withheld"
    if "${hosted[@]}"; then exit 1; fi
    mv "$parent/withheld" "$native/Compile"
    cmp "$parent/preserved" "$quality/tvm-managed-list-profile.json"
    echo "AOT candidate handoff, tool and plan substitution, report tampering and recovery passed"
)

# Exercise the actual Make launchers without touching the developer's cache.
# Reuse their outputs for the owner rehearsals below.
check_release_tools() (
    local parent="$PWD" matrix=target/self-validation/tvm-aot-platform-matrix
    local controller=target/self-validation/release-promotion
    local make_tools=(make --no-print-directory terlan-release-promotion-bootstrap release-hosted-publication-verifier)
    local launch=(bash scripts/ci/release_promotion.sh)
    mkdir controller
    tar -C "$standard/.." --exclude=.terlan -cf - Makefile mk compiler/toolchain.mk crates/terlan/cli.mk editors/editor.mk \
        std Cargo.toml scripts/self_validation/{release_promotion,release_reports,tvm_aot_platform_matrix} \
        scripts/ci/release_promotion.sh scripts/{publish_release_from_dist,check_publication_plan}.sh \
        .github/workflows/{ci,release}.yml | tar -xf - -C controller
    cd controller
    mkdir -p compiler/frontend/_build
    ln -s "$tools" compiler/frontend/_build/native
    touch compiler/frontend/_build/toolchain.lock
    printf '/target/\n/compiler/frontend/_build/\n' > .gitignore
    printf 'first\n' > input.txt
    "${run[@]}" git init -q
    "${run[@]}" git add .
    "${run[@]}" git -c user.email=fixture@example.invalid -c user.name=fixture commit -qm 'Release tools'
    "${run[@]}" "${make_tools[@]}"
    "${run[@]}" "${launch[@]}" run contract
    "${run[@]}" "${launch[@]}" run preflight-self-test
    stat -c %i "$controller/receipt" "$matrix/receipt" > target/original
    "${run[@]}" "${make_tools[@]}"
    stat -c %i "$controller/receipt" "$matrix/receipt" | cmp target/original -
    (cd target/quality && sha256sum --strict -c tvm-aot-platform-matrix-verifier.sha256)
    local task
    for task in tsan-self-test release-self-test; do
        "${run[@]}" "${launch[@]}" run-matrix "$task"
        "${run[@]}" "$tools/RunImage" target/quality/tvm-aot-platform-matrix-verifier.bin --allow-git "$PWD" -- "$task"
    done
    # Exercise the complete owner with thousands of tracked sources. Checking
    # the merged path list alone missed unparseable multi-megabyte ledgers.
    local owned=(make --no-print-directory TERLAN_PREPARATION_CONTRACT_OWNERS=1 tvm-aot-thread-sanitizer-contract-check)
    local ledger=target/quality/preparation/$("${run[@]}" git rev-parse HEAD)/platform-contract-tsan-self-test.json
    "${run[@]}" "${owned[@]}" > target/cold.log
    grep -F 'completed contract: tsan-self-test' target/cold.log
    "${run[@]}" "${owned[@]}" > target/warm.log
    grep -F 'reused contract: tsan-self-test' target/warm.log
    jq -e --argjson count "$("${run[@]}" git ls-files | wc -l)" '
        .inputs.source_groups | ([.[].count] | add) == $count and all(.[]; .count > 0 and .count <= 128)
    ' "$ledger"
    jq '.inputs.source_groups[0].count = 0' "$ledger" > target/corrupt.json
    mv target/corrupt.json "$ledger"
    "${run[@]}" "${owned[@]}" > target/repaired.log
    grep -F 'completed contract: tsan-self-test' target/repaired.log
    # Keep HEAD, Git status and file size unchanged. The source digest alone
    # must force a fresh launch, even for an input outside the tool sources.
    "${run[@]}" git update-index --assume-unchanged input.txt
    printf 'other\n' > input.txt
    "${run[@]}" "${owned[@]}" > target/changed.log
    grep -F 'completed contract: tsan-self-test' target/changed.log
    local source=scripts/self_validation/release_reports/src/release_reports/ReportContract.terl
    printf '\n' >> "$source"
    if "${run[@]}" "${launch[@]}" run contract; then exit 1; fi
    if "${run[@]}" "${launch[@]}" export-matrix; then exit 1; fi
    truncate -s -1 "$source"
    printf x >> "$matrix/matrix.bin"
    if "${run[@]}" "${launch[@]}" run-matrix tsan-self-test; then exit 1; fi
    if "${run[@]}" "${launch[@]}" run prepare-platform-contract compiler/frontend/_build/native/RunImage \
        "$matrix/matrix.bin" tsan-self-test; then exit 1; fi
    if "${run[@]}" "${launch[@]}" export-matrix; then exit 1; fi
    truncate -s -1 "$matrix/matrix.bin"
    printf x >> "$controller/promotion"
    if "${run[@]}" "${launch[@]}" run contract; then exit 1; fi
    truncate -s -1 "$controller/promotion"
    "${run[@]}" "${launch[@]}" verify-matrix
    "${run[@]}" "${launch[@]}" run contract
    mv "$controller"/promotion{,.bin} "$matrix/matrix.bin" "$parent/"
)

# Duplicate inherited destinations must receive exactly one copy per event.
check_preparation_processes() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local package="$PWD/../../scripts/self_validation" scope
    local promotion="$package/release_promotion"
    mkdir -p "$work/preparation/scratch"
    cd "$work/preparation"
    local run=(env -i PATH=/usr/bin:/bin HOME="$PWD/scratch" TMPDIR="$PWD/scratch")
    check_release_tools
    ln -s "$tools/RunImage" terlan-vm
    "${run[@]}" ./promotion native-activity-self-test
    scope='terlan-process-scopes-v1:["outer.jsonl","outer.jsonl","terlan-process-scopes-v1:[\"nested.jsonl\"]"]'
    "${run[@]}" TERLAN_PROCESS_ACTIVITY_LOG="$scope" \
        ./promotion preparation-multicore-self-test terlan-vm matrix.bin
    cmp outer.jsonl nested.jsonl
    # Five successful compositions and three expected failures. Reuse
    # and dirty-source rejection must not launch another producer.
    test "$(wc -l < outer.jsonl)" -eq 24
    "${run[@]}" ./promotion native-activity-check "$PWD/outer.jsonl" > inventory
    grep -F '"launches":8,' inventory
    grep -F '"reaped":8,' inventory
    grep -F '"nonzero_exits":3,' inventory
    sed '$d' outer.jsonl > interrupted.jsonl
    if "${run[@]}" ./promotion native-activity-check "$PWD/interrupted.jsonl"; then exit 1; fi
    ln -s outer.jsonl linked.jsonl
    mkdir directory
    ln -s "$PWD" directory/alias
    truncate -s 16777217 oversized.jsonl
    local path
    for path in linked.jsonl directory/alias/outer.jsonl oversized.jsonl; do
        if "${run[@]}" ./promotion native-activity-check "$PWD/$path"; then exit 1; fi
    done
    "${run[@]}" ./promotion preparation-owner-self-test
    local repo="$(cd "$standard/.." && pwd)"
    "${run[@]}" TERLAN_RELEASE_ROOT="$repo" ./promotion preparation-readiness-self-test \
        compiler/frontend/_build/native/RunImage "${PWD#"$repo"/}/promotion.bin"
    mkdir -p compiler/frontend/_build
    ln -s "$tools" compiler/frontend/_build/native
    mkdir -p target/quality
    (cd "$standard/.." && "${run[@]}" TERLAN_MANAGED_LIST_PROFILE_OUTPUT="$work/preparation/target/quality/tvm-managed-list-profile.json" \
        bash scripts/ci/managed_list.sh)
    "${run[@]}" ./promotion preparation-candidate-self-test
    "${run[@]}" ./promotion preparation-local-reports-self-test terlan-vm matrix.bin
    "${run[@]}" ./promotion preparation-release-reports-self-test terlan-vm matrix.bin
    "${run[@]}" TERLAN_PROCESS_ACTIVITY_LOG="$PWD/aot.jsonl" \
        ./promotion preparation-aot-self-test terlan-vm matrix.bin
    "${run[@]}" ./promotion native-activity-check "$PWD/aot.jsonl" > aot-inventory
    grep -F '"launches":6,' aot-inventory
    grep -F '"reaped":6,' aot-inventory
    grep -F '"nonzero_exits":2,' aot-inventory
    check_aot_candidate
)

# These tests inspect the build and admission rules without running a
# workflow or giving the compiler access to a token or a network client.
check_compiler_workflow() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local matrix="$PWD/../../scripts/self_validation/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix"
    local sources=("$matrix"/{CompilerWorkflow,CompilerWorkflowTest}.terl
        "$PWD/../../scripts/ci/src/ci/SelfHostedWorkflowTest.terl")
    mkdir "$work/workflow"
    tar -C ../.. -cf - .github/workflows/{ci,proof,release,source-preflight}.yml \
        compiler/build.sh compiler/toolchain.mk scripts/ci/verify_compiler_run.sh |
        tar -xf - -C "$work/workflow"
    cd "$work/workflow"
    check_host_suite 23
    # Keep the checkout and artifact tests local to the current toolchain.
    (cd "$standard/.." && bash scripts/ci/candidate_plan_test.sh)
)

check_hosted_target() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local package="$PWD/../../scripts/self_validation"
    local matrix="$package/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix"
    local sources=("$matrix"/{Core,CompilerWorkflow,SelfTest,ReleasePackage,ReleasePayload,ReleasePlatform,ReleaseChecksums}.terl
        "$matrix"/{ReleaseSmoke,ReleaseCleanup,ReleaseInstallerSmoke,ReleaseMetadata,LinuxCompatibility}.terl
        "$matrix"/{InstalledRelease,RepositoryMake}.terl "$package/release_reports/src/release_reports/"{CompilerInputs,ManagedProfile,MulticoreProfile,PlatformMatrix,ReportContract,Target}.terl)
    local base=.terlan-matrix-host
    local quality=$base/target/quality
    mkdir "$work/hosted-target"
    cd "$work/hosted-target"
    check_host_suite 4 --allow-create "$base" --allow-remove-tree "$base" \
        --allow-create "$quality" --allow-create "$quality/tvm-aot-platform" \
        --allow-write "$quality/tvm-aot-platform-matrix-report.json" \
        --allow-write "$quality/tvm-aot-platform/linux-x86_64.json"
    test ! -e "$base"
)

# Check the release sources on all four paths. Mutate only the private copy.
check_release_manifest() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$PWD/../../scripts/self_validation/release_manifest/tests/release_manifest/ValidationTest.terl")
    mkdir "$work/manifest"
    tar -C ../.. -cf - std tests/std/RELEASE_API_TESTS.tsv | tar -xf - -C "$work/manifest"
    cd "$work/manifest"
    check_host_suite 12
    grep -E '^setup_stages=[1-9][0-9]* .* setup_reads=[1-9][0-9]*$' direct > setup
    grep '^setup_stages=' saved | cmp - setup
    env -i "$tools/RunImage" --emit-tests suite.bin replay
    reject_manifest_change() {
        local path=$1 edit=$2 message=$3
        cp "$path" original
        sed -i "$edit" "$path"
        if env -i ./replay > rejected 2>&1; then exit 1; fi
        grep -Fq "$message" rejected
        grep -Eq '^0 repository_std_release_manifest_is_complete = (FAILED|failed)$' rejected
        mv original "$path"
    }
    reject_manifest_change std/io/FileTest.terl \
        '/^@test$/{N;/pub read_text_many_preserves_requested_order()/s/^@test\n//;}' \
        'std.io.File.read_text_many.order: missing @test function: read_text_many_preserves_requested_order'
    reject_manifest_change std/js/ArrayTest.terl '/^pub converts_from_list(/i @test' \
        'std.js.Array.generated_surface: generated contract must not use @test: converts_from_list'
    reject_manifest_change std/RELEASE_MANIFEST.tsv 's|std/io/File.terl|std/core/Unit.terl|' \
        'std.io.File: source does not declare this module: std/core/Unit.terl'
    reject_manifest_change tests/std/RELEASE_API_TESTS.tsv 's/^std\.io\.File\.read_text_many\.order\t/other.io.File.order\t/' \
        'other.io.File.order: no release module owns this API id'
    rm -- replay
)

# Exercise the portable codecs and the filesystem publication boundary.
check_release_archives() (
    local tools="$PWD/$tools" standard="$PWD/../../std" base ext
    local sources=("$standard/io/ArchiveTest.terl")
    local grants=()
    for base in archive-{tar,zip,duplicate,corrupt,conflict}; do
        grants+=(--allow-create "$base" --allow-remove-tree "$base")
        case "$base" in
            archive-tar) ext=.tar.gz ;;
            archive-zip) ext=.zip ;;
            *) grants+=(--allow-create "$base/input.zip"); continue ;;
        esac
        grants+=(--allow-create "$base/source/bin/terlc" --allow-metadata "$base/source/bin/terlc"
            --allow-create "$base/source/empty" --allow-create "$base/first$ext" --allow-create "$base/second$ext"
            --allow-create "$base/extracted" --allow-remove-tree "$base/extracted" --allow-create "$base/extracted/bin"
            --allow-create "$base/extracted/empty" --allow-create "$base/extracted/bin/terlc"
            --allow-metadata "$base/extracted/bin/terlc")
    done
    mkdir "$work/archives"
    cd "$work/archives"
    grants+=(--allow-create archive-conflict/out --allow-remove-tree archive-conflict/out
        --allow-create archive-conflict/out/item --allow-create archive-conflict/out/item/child)
    check_host_suite 12 "${grants[@]}"
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --std "$standard" \
        --coverage-threshold 100 --coverage-source "$standard/io/Archive.terl" \
        --coverage-source "$standard/io/archive" covered "${sources[@]}"
    env -i ./covered

    # A regular-file symlink must neither enter the archive nor leave a partial output.
    mkdir -p links/linked
    cd links
    printf value > linked/value
    ln -s value linked/alias
    cat > Linked.terl <<'TERLAN'
import std.core.Result.{Err}.
import std.io.{Archive, File}.

module Linked.

@test
pub rejects_file_links_before_publication(): Bool ->
    when {
        Err(issue) <- Archive.create("linked", "unsafe.tar.gz")
    } else { _ -> false };
    issue.code == Archive.UnsafeEntry and not File.exists("unsafe.tar.gz").
TERLAN
    sources=(Linked.terl)
    check_host_suite 1 --allow-create unsafe.tar.gz
    test ! -e unsafe.tar.gz
    test -L linked/alias
)

# Check real payload inputs in a private checkout. The installed layouts
# claim their own roots, and only the Linux layout publishes a directory link.
release_input_grants() {
    local layout base share ext tool
    # ReleaseMetadata asks for the revision of ".". The absolute checkout
    # grant used by package staging does not authorize this spelling.
    grants=(--allow-git . --allow-temporary-publish terlan-checksum-order --allow-temporary-publish terlan-checksum-inventory
        --allow-temporary-publish terlan-release-payload-inputs.)
    for layout in linux windows; do
        base=.terlan-release-snapshot-$layout
        share=$base/share/terlan
        ext=
        grants+=(--allow-create "$base" --allow-remove-tree "$base" --allow-create "$base/bin/" --allow-create "$share")
        if [[ $layout == linux ]]; then
            grants+=(--allow-create "$base/generation/std" --allow-directory-link "$base/generation/std" "$share/std")
        else
            ext=.exe
            grants+=(--allow-create "$share/std")
        fi
        for tool in terlc terlan-vm terlan-native-worker terlan-lsp; do
            grants+=(--allow-write "$base/bin/$tool$ext")
        done
        grants+=(--allow-write "$share/std/Example.terl" --allow-write "$share/terlan-release.json"
            --allow-write "$share/terlan-other.json" --allow-delete "$share/terlan-release.json"
            --allow-delete "$base/bin/terlan-vm$ext")
    done
}

check_release_inputs() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local package="$PWD/../../scripts/self_validation"
    local matrix="$package/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix"
    local sources=("$matrix"/{InstalledRelease,InstalledReleaseTest,LinuxCompatibility,ReleasePlatform,ReleaseSmoke,ReleaseMetadata}.terl
        "$matrix"/{ReleaseChecksums,ReleaseChecksumsTest,ReleasePayload,ReleasePayloadInputTest}.terl
        "$package/release_reports/src")
    local grants=()
    release_input_grants
    mkdir "$work/release"
    tar -C ../.. --exclude=node_modules --exclude=_build --exclude=.terlan --exclude=.git -cf - \
        Cargo.toml README.md CHANGELOG.md tests/template/INTERPOLATION_TOOLING_FIXTURES.tsv \
        docs std editors/vscode editors/shared tree-sitter-terlan compiler/programs/inputs/web tools/web-toolchain |
        tar -xf - -C "$work/release"
    cd "$work/release"
    # Metadata must bind to the complete revision of this private checkout.
    # Keep VM logs and the compiled test image outside the source snapshot.
    printf '/%s\n' direct saved direct.charges saved.charges suite.bin > .gitignore
    env -i GIT_CONFIG_NOSYSTEM=1 /usr/bin/git init -q
    env -i GIT_CONFIG_NOSYSTEM=1 /usr/bin/git add -f .
    env -i GIT_CONFIG_NOSYSTEM=1 /usr/bin/git -c user.email=test@example.org -c user.name=test commit -qm initial
    check_host_suite 18 "${grants[@]}"
    test ! -e .terlan-release-snapshot-linux
    test ! -e .terlan-release-snapshot-windows
)

# Report all failing contracts even when the first execution fails.
# Keep compiler artifacts and results outside the private source tree.
check_platform_matrix() (
    local tools="$PWD/$tools" root="$work/platform" mode status failed=0 count
    local sources=(scripts/self_validation/tvm_aot_platform_matrix/src scripts/self_validation/release_reports/src)
    local grants=() command=()
    release_input_grants
    mkdir "$root"
    cd ../..
    git ls-files --cached --others --exclude-standard -z -- .github .gitignore CHANGELOG.md Cargo.lock Cargo.toml \
        Makefile README.md compiler/{build,pack_seed,test}.sh compiler/toolchain.mk compiler/programs/inputs/{release_validation,web} \
        tests/template/INTERPOLATION_TOOLING_FIXTURES.tsv tools/web-toolchain scripts/self_validation/TvmPackageInstallConsumer{.terls,Main.terl} \
        docs editors mk rust-toolchain.toml scripts/actionlint.sh scripts/ci scripts/release_control/src "${sources[@]}" \
        std tests/language/opaque_admission tree-sitter-terlan |
        while IFS= read -r -d '' path; do if [[ -f $path ]]; then printf '%s\0' "$path"; fi; done |
        tar -cf - --null -T - | tar -xf - -C "$root"
    cd "$root"
    env -i GIT_CONFIG_NOSYSTEM=1 git init -q
    env -i GIT_CONFIG_NOSYSTEM=1 git add -f -- .
    env -i GIT_CONFIG_NOSYSTEM=1 git -c user.email=fixture@example.org -c user.name=test commit -qm fixture
    printf '/staged/\n/compiler/frontend/_build/\n' >> .git/info/exclude
    mkdir -p compiler/frontend/_build/native
    cp "$tools"/{Compile,RunImage,compiler.bin} compiler/frontend/_build/native/
    local stage="$root/staged" base=.terlan-matrix-host tool
    local quality=$base/target/quality
    grants+=(--allow-git "$root" --allow-process --allow-create "$base" --allow-remove-tree "$base"
        --allow-create "$quality" --allow-create "$quality/tvm-aot-platform"
        --allow-write "$quality/tvm-aot-platform-matrix-report.json" --allow-write "$quality/tvm-aot-platform/linux-x86_64.json"
        --allow-temporary terlan-cleanup-test. --allow-temporary-directory terlan-cleanup-test./nested
        --allow-temporary terlan-cleanup-failure-test. --allow-temporary-publish terlan-release-self-test
        --allow-temporary-publish terlan-release-replay. --allow-metadata "$stage/terlc" --allow-metadata "$stage/terlan-vm")
    for tool in terlc terlan-vm compiler.bin; do
        grants+=(--allow-create "$stage/$tool" --allow-delete "$stage/$tool")
    done
    env -i "$tools/Compile" --build-tests --list --std std "$work/input.bin" "${sources[@]}" > "$work/discovery"
    awk '$1 == "test" {print $2}' "$work/discovery" | sort > "$work/expected"
    count=$(wc -l < "$work/expected")
    test "$count" -gt 0
    test "$count" = "$(find "${sources[@]}" -name '*.terl' -exec grep -h '^@test$' {} + | wc -l)"
    test -z "$(uniq -d "$work/expected")"
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --std std "$work/native" "${sources[@]}"
    env -i "$tools/RunImage" --emit-tests "$work/input.bin" "$work/replayed"
    cmp "$work/native" "$work/replayed"
    for mode in native replayed direct saved; do
        mkdir -p "$stage/share/terlan/runtime"
        cp "$tools/compiler.bin" "$stage/share/terlan/runtime/"
        cp -R std "$stage/share/terlan/std"
        case $mode in
            native|replayed) command=("$work/$mode") ;;
            direct) command=("$tools/Compile" --test --profile "${grants[@]}" --std std "${sources[@]}") ;;
            saved) command=("$tools/RunImage" "$work/input.bin" --profile "${grants[@]}") ;;
        esac
        status=0
        env -i "${command[@]}" > "$work/results" 2>&1 || status=$?
        record_suite "platform-$mode"
        awk '/ = (FAILED|failed|ok)$/ {print $(NF-2), tolower($NF)}' "$work/results" | sort > "$work/$mode.outcomes"
        echo "$mode tests=$count exit=$status"
        awk '$2 != "ok"' "$work/$mode.outcomes"
        if ((status != 0)) || grep -q ' failed$' "$work/$mode.outcomes"; then failed=1; fi
        awk '{print $1}' "$work/$mode.outcomes" | diff -u "$work/expected" - || failed=1
        diff -u "$work/native.outcomes" "$work/$mode.outcomes" || failed=1
        if [[ $mode == direct || $mode == saved ]]; then
            awk '/^module_id=/ {for (i=2;i<=NF;i++) if ($i ~ /^execute_ns=/) print $(i-1),$(NF-2),$(NF-1)}' \
                "$work/results" | sort > "$work/$mode.charges"
            awk '{print $1}' "$work/$mode.charges" | diff -u "$work/expected" - || failed=1
            grep '^executed=' "$work/results" || failed=1
            grep -Eq "^executed=$count failed=0 .* trapped_steps=0 .* unmetered=0$" "$work/results" || failed=1
        fi
        rm -r -- "$stage"
        test -z "$(git status --porcelain --untracked-files=all)"
    done
    diff -u "$work/direct.charges" "$work/saved.charges" || failed=1
    exit "$failed"
)

# Use a temporary local mirror and installation prefix. No network access.
check_installer() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local contract="$PWD/../../scripts/self_validation/installer_contract"
    local sources=("$contract/src" "$contract/tests")
    mkdir "$work/installer"
    cp ../../install.{sh,ps1} "$work/installer/"
    cd "$work/installer"
    local base="$PWD/.terlan-installer" item
    local stage="$base/stage" release="$base/releases/v9.9.9"
    local grants=(--allow-process --allow-create "$base" --allow-remove-tree "$base"
        --allow-create "$stage" --allow-remove-tree "$stage" --allow-create "$release"
        --allow-delete "$release/terlc-linux-x86_64.tar.gz" --allow-delete "$release/terlc-linux-x86_64.tar.gz.sha256")
    for item in std/core editors/vscode tree-sitter-terlan runtime; do
        grants+=(--allow-create "$stage/share/terlan/$item")
    done
    for item in terlc terlan-vm terlan-native-worker terlan-lsp terlan-release.json terlan-install-manifest.json SHA256SUMS \
            share/terlan/{std/core/Unit.terl,editors/vscode/package.json,tree-sitter-terlan/grammar.js,runtime/compiler.bin,runtime/release-self-test.tvm}; do
        grants+=(--allow-write "$stage/$item" --allow-metadata "$stage/$item")
    done
    for item in "$release"/terlc-{linux,macos}-{x86_64,aarch64}.tar.gz; do
        grants+=(--allow-create "$item" --allow-write "$item.sha256")
    done
    check_host_suite 11 --coverage-source "$contract/src" "${grants[@]}"
    test ! -e "$base"
)

# Compare the executable identities to the release metadata input before
# loading any application. A flag with extra arguments is not a request
# to display the version and must not silently skip a command.
check_tool_versions() (
    local version tool name status
    version=$(awk '/^\[workspace.package\]$/ {active=1; next} /^\[/ {active=0}
        active && /^version = "/ {split($0, fields, "\""); print fields[2]}' ../../Cargo.toml)
    [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
    for tool in Compile RunImage; do
        name=terlc
        if [[ $tool == RunImage ]]; then name=terlan-vm; fi
        env -i "$tools/$tool" --version > "$work/version"
        printf '%s %s\n' "$name" "$version" | cmp - "$work/version"
        status=0
        env -i "$tools/$tool" --version ignored > "$work/rejected" 2>&1 || status=$?
        test "$status" = 80
    done
    env -i "$tools/RunImage" --compiler-host "$tools/compiler.bin" -- --version > "$work/portable-version"
    test "$(grep -Fxc "terlc $version" "$work/portable-version")" = 1
)

build_distribution_driver() {
    local compiler=$1 vm=$2 repo=$3
    local package="$repo/scripts/self_validation"
    local matrix="$package/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix"
    env -i "$compiler" --build --std std package.bin \
        "$repo/compiler/programs/inputs/release_validation/Distribution.terl" \
        "$matrix"/{ReleaseArtifact,ReleaseArtifactMatrix,ReleasePackage,ReleasePayload,ReleasePlatform}.terl \
        "$matrix"/{ReleaseMetadata,ReleaseChecksums,LinuxCompatibility,ReleaseCleanup}.terl \
        "$matrix"/{ReleaseSmoke,ReleaseInstallerSmoke,InstalledRelease}.terl \
        "$package/release_reports/src/release_reports/"{CompilerInputs,ManagedProfile,MulticoreProfile,ReportContract}.terl
    env -i "$vm" --emit-host package.bin packager
    env -i ./packager self-test
}

check_handoff() (
    local repo="$(cd ../.. && pwd)" native="$PWD/$tools"
    cd "$work"
    ln -s "$repo/std" std
    build_distribution_driver "$native/Compile" "$native/RunImage" "$repo"
    env -i TMPDIR="$work" TERLAN_RELEASE_ROOT="$repo" TERLAN_SOURCE_REVISION="$GITHUB_SHA" \
        TERLAN_CANDIDATE_PLAN_SHA256="$TERLAN_CANDIDATE_PLAN_SHA256" ./packager verify-compiler
)

# Diagnostic only. Stage in a private checkout and never modify dist or
# the user's installation. The two auxiliary binaries come from the caller.
check_distribution() (
    local repo="$(cd ../.. && pwd)" aux=$1
    local stage="$work/distribution" archive=terlc-linux-x86_64.tar.gz
    local producer="$work/validator" native=compiler/frontend/_build/native
    local plan=target/quality/release-candidate-plan.json
    local incoming=target/quality/incoming
    source "$repo/scripts/ci/candidate_fixture.sh"
    mkdir "$producer"
    tar -C "$repo" --exclude=node_modules --exclude=_build --exclude=.terlan --exclude=.git -cf - \
        Cargo.toml install.sh README.md CHANGELOG.md tests/template/INTERPOLATION_TOOLING_FIXTURES.tsv \
        docs std editors/vscode editors/shared tree-sitter-terlan tools/web-toolchain \
        compiler/programs/inputs/{web,release_validation/Main.terl} | tar -xf - -C "$producer"
    commit_candidate_fixture "$repo" "$producer"
    mkdir -p "$producer/$native"
    cp -p "$tools"/{Compile,RunImage,compiler.bin} "$producer/$native/"
    cd "$producer"
    GITHUB_SHA=$(git rev-parse HEAD)
    export GITHUB_SHA
    echo "Local diagnostic fixture revision $GITHUB_SHA"
    bash scripts/ci/candidate_plan.sh plan > "$work/rendered"
    cmp "$work/rendered" "$plan"
    bash scripts/ci/candidate_plan.sh verify-plan
    local seed=terlan-seed-linux-x86_64.tar.gz
    bash compiler/pack_seed.sh "$native" > "compiler/frontend/_build/$seed"
    bash scripts/ci/candidate_plan.sh prepare-compiler
    TERLAN_CANDIDATE_PLAN_SHA256=$(sha256sum < "$plan" | cut -d' ' -f1)
    TERLAN_COMPILER_SHA256=$(sha256sum < target/quality/prepared-compiler/compiler.tar.gz | cut -d' ' -f1)
    TERLAN_BOOTSTRAP_SHA256=$(sha256sum < "compiler/frontend/_build/$seed" | cut -d' ' -f1)
    export TERLAN_CANDIDATE_PLAN_SHA256 TERLAN_COMPILER_SHA256 TERLAN_BOOTSTRAP_SHA256
    git clone -q --local . "$stage"
    cd "$stage"
    mkdir -p "$incoming/plan"
    cp "$producer/$plan" "$incoming/plan/"
    cp -R "$producer/target/quality/prepared-compiler" "$incoming/tools"
    bash scripts/ci/admit_compiler.sh
    cmp "$producer/compiler/frontend/_build/$seed" "compiler/frontend/_build/$seed"
    mkdir -p target/release tmp
    cp -pL "$aux"/{terlan-native-worker,terlan-lsp} target/release/
    ln -s "$repo/tools/web-toolchain/node_modules" tools/web-toolchain/node_modules
    sha256sum target/release/* "$native"/*
    build_distribution_driver "$native/Compile" "$native/RunImage" "$stage"
    local environment=(env -i PATH="$PATH" TMPDIR="$PWD/tmp" TERLAN_CANDIDATE_PLAN_SHA256="$TERLAN_CANDIDATE_PLAN_SHA256")
    local runner=("${environment[@]}" TERLAN_SOURCE_REVISION="$GITHUB_SHA" ./packager)
    local status=0
    mv "$native/Compile" "$work/verified-compiler"
    cp -p "$work/verified-compiler" "$native/Compile"
    printf x >> "$native/Compile"
    "${runner[@]}" package > rejected 2>&1 || status=$?
    test "$status" = 1
    grep -Fq 'error[release_artifact.identity]' rejected
    test ! -e "dist/$archive"
    mv -f "$work/verified-compiler" "$native/Compile"
    rm -r -- dist
    "${runner[@]}" package
    mv dist first
    "${runner[@]}" package
    cmp "first/$archive" "dist/$archive"
    cmp "first/$archive.sha256" "dist/$archive.sha256"
    (cd dist && sha256sum -c "$archive.sha256" && cat "$archive.sha256" && stat -c 'archive_bytes=%s' "$archive")
    printf 'unexpected\n' >> "dist/$archive.sha256"
    status=0
    "${runner[@]}" smoke > rejected 2>&1 || status=$?
    test "$status" = 1
    grep -Fq 'error[release_artifact_smoke.checksum]' rejected
    cp "first/$archive.sha256" "dist/$archive.sha256"
    status=0
    "${environment[@]}" TERLAN_SOURCE_REVISION=999999999999 ./packager smoke > rejected 2>&1 || status=$?
    test "$status" = 1
    grep -Fq 'error[release_artifact_smoke.identity]' rejected
    "${runner[@]}" matrix
    cat target/quality/vm-release-artifact-matrix-report.json
)

# The package consumer must be reproducible without a Rust target directory.
# A stale binary, a changed source or an unavailable tool must fail admission.
check_release_consumer() (
    local tools="$PWD/$tools" repo="$PWD/../.." base=scripts/self_validation/TvmPackageInstallConsumer
    local input=compiler/programs/inputs/release_validation/Main.terl
    local dir=target/self-validation/tvm-package-install-consumer
    local launcher=(bash scripts/ci/release_promotion.sh)
    mkdir -p "$work/consumer/compiler/frontend/_build" "$work/consumer/scripts/ci"
    cd "$work/consumer"
    mkdir -p "${base%/*}" "${input%/*}"
    cp "$repo/$base.terls" "$repo/${base}Main.terl" scripts/self_validation/
    cp "$repo/$input" "$input"
    cp "$repo/scripts/ci/release_promotion.sh" scripts/ci/
    cp "$repo/compiler/toolchain.mk" compiler/
    cp -R "$repo/std" std
    ln -s "$tools" compiler/frontend/_build/native
    ln -s "$tools/../toolchain.lock" compiler/frontend/_build/toolchain.lock
    make -f compiler/toolchain.mk terlan-tvm-package-consumer-bootstrap
    "${launcher[@]}" run-consumer self-test
    "${launcher[@]}" run-consumer check
    local tool file rc
    for tool in TERLAN_BOOTSTRAP_COMPILER TERLAN_BOOTSTRAP_VM; do
        rc=0
        env -i "$tool=$PWD/missing" "$dir/consumer" self-test 2>diagnostic || rc=$?
        [[ $rc == 80 ]]
        grep -Fq 'Missing release tools or timer fixture' diagnostic
    done
    for file in "$input" "${base}Main.terl" "$dir/consumer.bin" "$dir/consumer"; do
        cp -p "$file" pristine
        printf ' ' >> "$file"
        if "${launcher[@]}" run-consumer check 2>diagnostic; then exit 1; fi
        grep -qx 'release consumer tools missing or stale' diagnostic
        mv pristine "$file"
    done
    "${launcher[@]}" verify-consumer
    echo "Verified release consumer, both tool overrides and four stale inputs"
)

check_release_sidecars() {
    local root=$1 image=$2 sidecar kind rc
    for sidecar in "${image%.tvm}.json" "$image.json" "$image.reuse"; do
        for kind in file link; do
            if [[ $kind == file ]]; then
                printf '{}\n' > "$sidecar"
            else
                ln -s missing "$sidecar"
            fi
            rc=0
            env -i "$tools/RunImage" validate-package "$root" 2>diagnostic || rc=$?
            [[ $rc == 80 ]]
            grep -q '^tvm.package.sidecar:' diagnostic
            rm -- "$sidecar"
        done
    done
    env -i "$tools/RunImage" validate-package "$root"
}

# Only the package construction tests launch trusted tools. Keep these
# grants separate from the metadata, inventory and installation tests.
check_release_package() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local repo="$(cd ../.. && pwd)"
    local matrix="$PWD/../../scripts/self_validation/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix"
    local sources=("$matrix"/{ReleasePackage,ReleasePackageTest,LinuxCompatibility,ReleasePlatform,ReleaseMetadata,ReleaseChecksums,ReleasePayload,ReleaseSmoke}.terl
        "$repo/scripts/self_validation/release_reports/src/release_reports/"{CompilerInputs,ManagedProfile,MulticoreProfile,ReportContract}.terl)
    local input=compiler/programs/inputs/release_validation/Main.terl
    local image=share/terlan/runtime/release-self-test.tvm manifest=share/terlan/terlan-release.json
    mkdir -p "$work/probe/compiler/frontend/_build" "$work/probe/${input%/*}"
    cp "../../$input" "$work/probe/$input"
    cp ../../Cargo.toml "$work/probe/"
    cd "$work/probe"
    ln -s "$tools" compiler/frontend/_build/native
    ln -s "$standard" std
    local stage="$PWD/staged" tool
    mkdir -p "$stage/share/terlan/runtime"
    cp "$tools/compiler.bin" "$stage/share/terlan/runtime/"
    cp -R "$standard" "$stage/share/terlan/std"
    local grants=(--allow-process --allow-temporary-publish terlan-release-self-test
        --allow-temporary-publish terlan-release-replay.)
    for tool in terlc terlan-vm compiler.bin; do
        grants+=(--allow-create "$stage/$tool" --allow-delete "$stage/$tool")
    done
    grants+=(--allow-metadata "$stage/terlc" --allow-metadata "$stage/terlan-vm")
    check_host_suite 4 "${grants[@]}"
    cmp "$tools/Compile" "$stage/terlc"
    cmp "$tools/RunImage" "$stage/terlan-vm"
    cmp "$tools/compiler.bin" "$stage/compiler.bin"
    # Reach the complete archive path even on a host without the auxiliary
    # release binaries. The staging tests alone only reach build_probe.
    build_distribution_driver "$stage/terlc" "$stage/terlan-vm" "$repo"
    # Exercise both compiler entry points from a relocated toolchain.
    (
        cd "$stage"
        cmp compiler.bin share/terlan/runtime/compiler.bin
        cat > Multi.terls <<'EOF'
import std.collections.List.{List}.
attach(xs: List[Int]): List[Int] -> [2, 1 | xs].
assert(attach([0]) == [2, 1, 0]);
Unit.
EOF
        env -i ./terlc --run --std share/terlan/std Multi.terls | grep -Fx 'Multi.terls main = unit'
        env -i ./terlc --build --std share/terlan/std direct.bin Multi.terls
        env -i ./terlan-vm --compiler-host share/terlan/runtime/compiler.bin --allow-create replay.bin -- \
            --build --std share/terlan/std replay.bin Multi.terls
        cmp direct.bin replay.bin
        env -i ./terlan-vm replay.bin | grep -Fx 'main = unit'
    )
    env -i "$tools/Compile" --build --std std portable.bin "$input"
    env -i "$tools/Compile" --build --target linux-x86_64 --std std native "$input"
    mkdir -p "${image%/*}"
    printf '{}\n' > "$image.reuse"
    local rc=0
    env -i "$tools/RunImage" --emit-release portable.bin "$image" 2>diagnostic || rc=$?
    [[ $rc == 80 && ! -e $image ]]
    grep -q '^tvm.image.sidecar:' diagnostic
    rm -- "$image.reuse"
    env -i "$tools/RunImage" --emit-release portable.bin "$image" > metadata
    cmp -n "$(stat -c %s native)" native "$image"
    # A true result without a timer continuation cannot serve as the probe.
    sed '/Process.timer(1).sleep()/d' "$input" > Main.terl
    env -i "$tools/Compile" --build --std std no-timer.bin Main.terl
    if env -i "$tools/RunImage" --emit-release no-timer.bin no-timer; then exit 1; fi
    test ! -e no-timer
    printf '{"schema":"terlan.release-artifact.v1","target_triple":"x86_64-unknown-linux-gnu","native_self_test":%s}\n' \
        "$(cat metadata)" > "$manifest"
    check_release_sidecars . "$image"
    check_release_sidecars share/terlan "$image"
    cp "$manifest" terlan-release.json
    if env -i "$tools/RunImage" validate-package .; then exit 1; fi
    # Actual tar and ZIP roots keep the manifest outside share/terlan.
    rm -- "$manifest"
    check_release_sidecars . "$image"
    echo "Verified release sidecar rejections=18 layouts=3"
    mkdir runtime
    cp "$image" runtime/release-self-test.tvm
    if env -i "$tools/RunImage" validate-package .; then exit 1; fi
    mv terlan-release.json "$manifest"
    if env -i "$tools/RunImage" validate-package .; then exit 1; fi
    rm -- runtime/release-self-test.tvm
    rmdir runtime
    cp "$manifest" original
    local edit
    for edit in 's/"continuation_ids":\[[0-9]*\]/"continuation_ids":[]/' \
            's/"native_debug_record_count":[0-9]*/"native_debug_record_count":0/' \
            's/"descriptor_digest":"[^"]*"/"descriptor_digest":"changed"/' \
            's/"sha256":"[^"]*"/"sha256":"changed"/' \
            's/x86_64-unknown-linux-gnu/other-target/'; do
        sed "$edit" original > "$manifest"
        if env -i "$tools/RunImage" validate-package .; then exit 1; fi
    done
    cp original "$manifest"
    cp "$image" pristine
    printf X | dd of="$image" bs=1 count=1 conv=notrunc status=none
    if env -i "$tools/RunImage" validate-package .; then exit 1; fi
    cp pristine "$image"
    truncate -s -1 "$image"
    if env -i "$tools/RunImage" validate-package .; then exit 1; fi
    cp pristine "$image"
    env -i "$tools/RunImage" validate-package .
)

check_child_streams() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$standard/system/ProcessTest.terl" "$standard/system/ProcessStreamTest.terl")
    local mode pid action run status expected code
    mkdir "$work/streams"
    cd "$work/streams"
    check_host_suite 18 --allow-process --allow-temporary terlan-stream-test.
    # The larger encoded reply allowance belongs only to host services.
    local limits="$standard/../compiler/programs/inputs/system/ServiceLimits.terl"
    env -i "$tools/Compile" --run --allow-process --std "$standard" "$limits" -- guest | grep -F 'main = true'
    env -i "$tools/Compile" --build --std "$standard" limits.bin "$limits"
    env -i "$tools/RunImage" limits.bin --allow-process -- guest | grep -Fx 'main = true'
    env -i "$tools/RunImage" --emit-host limits.bin limits-native
    env -i ./limits-native | grep -Fx true
    # Keep the live comparison above. Also control the request and
    # response bytes while forcing multiple idle scheduler turns.
    local probe="$standard/../compiler/programs/inputs/system/FramedWait.terl" delay
    env -i "$tools/Compile" --build --std "$standard" wait.bin "$probe"
    env -i "$tools/RunImage" --emit-host wait.bin wait-native
    for delay in 0.000 0.120; do
        env -i "$tools/Compile" --run --profile --allow-process --std "$standard" "$probe" -- "$delay" > "direct.$delay" 2>&1
        env -i "$tools/RunImage" wait.bin --profile --allow-process -- "$delay" > "saved.$delay" 2>&1
        env -i ./wait-native "$delay" | grep -Fx true
        for mode in direct saved; do
            grep -q 'main = true$' "$mode.$delay"
            grep -Eq ' pipe_events=[1-9][0-9]* pipe_pending=0 pipe_waits=[1-9][0-9]*$' "$mode.$delay"
            awk '/^executed=1 failed=0 / && / trapped_steps=0 .* unmetered=0$/ {print $3, $6}' "$mode.$delay" > "$mode.$delay.cost"
            grep -Eq '^completed_steps=[1-9][0-9]* allocated_bytes=[1-9][0-9]*$' "$mode.$delay.cost"
            cmp direct.0.000.cost "$mode.$delay.cost"
        done
    done
    # Require the child to publish its PID before returning or trapping.
    # A process that never started cannot satisfy the cleanup check.
    cat > Pipe.terl <<'TERLAN'
import std.core.Effect.
import std.core.Option.{Some}.
import std.core.Result.{Err, Ok}.
import std.system.Arguments.
import std.system.Process.{Stream, command}.
module probe.Pipe.

consume(n: Int): Int -> if { n == 0 -> 0; _ -> consume(n - 1) }.

ready(stream: Stream): Int ->
    case stream.next_chunk() {
        Ok(chunk) where chunk.source == "pending" -> ready(stream);
        Ok(chunk) where chunk.source == "stdout" -> chunk.status;
        _ -> -2
    }.

pub main(): Int ->
    let args = ["-c", "printf %s $$ > pid && printf x && exec sleep 8"];
    when { Ok(stream) <- command("/bin/sh").with_arguments(args).stream(1) } else {
        Err(issue) where issue.message == "process execution not granted" -> -6;
        _ -> -1
    };
    let status = ready(stream);
    case Arguments.get(0) {
        Some("trap") -> 1 div status;
        Some("cancel") -> Effect.cancelled[Int]().run();
        Some("fuel") -> consume(2000000);
        _ -> status
    }.
TERLAN
    env -i "$tools/Compile" --build --std "$standard" pipe.bin Pipe.terl
    env -i "$tools/Compile" --run --std "$standard" Pipe.terl -- --allow-process | grep -Fx 'Pipe.terl main = -6'
    env -i "$tools/RunImage" pipe.bin -- --allow-process | grep -Fx 'main = -6'
    test ! -e pid
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" pipe Pipe.terl
    env -i "$tools/Compile" --build --target linux-x86_64 --std "$standard" application Pipe.terl
    local provider="$standard/../compiler/programs/inputs/system/ProviderRetirement.terl"
    cat > provider <<'SH'
#!/bin/sh
set -eu
printf '%s' "$$" > pid
printf x
exec /bin/sleep 8
SH
    chmod +x provider
    env -i "$tools/Compile" --build --std "$standard" service.bin "$provider"
    for mode in direct saved host application provider-direct provider-saved; do
        case $mode in
            provider-direct) run=("$tools/Compile" --run --allow-postgres "$PWD/provider" --entry-fuel 5000 --std "$standard" "$provider" --) ;;
            provider-saved) run=("$tools/RunImage" service.bin --allow-postgres "$PWD/provider" --entry-fuel 5000 --) ;;
            direct) run=("$tools/Compile" --run --allow-process --entry-fuel 5000 --std "$standard" Pipe.terl --) ;;
            saved) run=("$tools/RunImage" pipe.bin --allow-process --entry-fuel 5000 --) ;;
            host) run=(./pipe) ;;
            application) run=(./application) ;;
        esac
        for action in return trap cancel fuel; do
            case $action in
                trap) expected=70 code=arithmetic ;;
                cancel) expected=82 code=cancelled ;;
                fuel) expected=71 code=fuel ;;
            esac
            status=0
            env -i "${run[@]}" "$action" > result 2>&1 || status=$?
            # The trusted host counts its work without an application fuel cap.
            if [[ $action == return || $mode:$action == host:fuel ]]; then
                test "$status" = 0
                grep -Eq '^(.*main = )?0$' result
            elif [[ $mode == application || $mode == host ]]; then
                test "$status" = "$expected"
            else
                test "$status" != 0
                grep -F "[exec.$code]" result
            fi
            pid=$(cat pid)
            [[ $pid =~ ^[1-9][0-9]*$ ]]
            test ! -d "/proc/$pid"
            echo "reaped mode=$mode action=$action"
            rm -- pid
        done
    done
)

check_process_trees() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$standard/system/ProcessTreeTest.terl")
    mkdir "$work/trees"
    cd "$work/trees"
    check_live_suite 6 --allow-process --allow-temporary terlan-tree-test.
)

check_child_commands() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$standard/system/CommandTest.terl" "$standard/system/ProcessBatchTest.terl") mode
    local vm="$PWD/../vm" flags outer inner
    mkdir "$work/children"
    cd "$work/children"
    # Keep both slots of a concurrent batch usable with 16 descriptors.
    # The outer harness holds the toolchain lock throughout this subshell.
    (exec 9>&-; ulimit -n 16; check_host_suite 35 --allow-process)
    local calls="$vm/../programs/inputs/system/ProcessCalls.terl"
    env -i "$tools/Compile" --build --std "$standard" calls.bin "$calls"
    env -i "$tools/RunImage" --emit-host calls.bin calls
    env -i ./calls | grep -Fx granted
    env -i "$tools/Compile" --run --std "$standard" "$calls" | grep -F 'ProcessCalls.terl main = denied'
    env -i "$tools/RunImage" calls.bin | grep -Fx 'main = denied'
    env -i "$tools/Compile" --run --allow-process --std "$standard" "$calls" | grep -F 'ProcessCalls.terl main = granted'
    env -i "$tools/RunImage" calls.bin --allow-process | grep -Fx 'main = granted'
    local observation="$vm/../programs/inputs/system/ProcessObservation.terl"
    env -i "$tools/Compile" --build --std "$standard" observation.bin "$observation"
    env -i "$tools/RunImage" --emit-host observation.bin observation
    env -i ./observation | grep -Fx observed
    env -i "$tools/Compile" --run --std "$standard" "$observation" | grep -F 'ProcessObservation.terl main = denied'
    env -i "$tools/RunImage" observation.bin | grep -Fx 'main = denied'
    env -i "$tools/Compile" --run --allow-process --std "$standard" "$observation" | grep -F 'ProcessObservation.terl main = observed'
    env -i "$tools/RunImage" observation.bin --allow-process | grep -Fx 'main = observed'
    # A guest cannot grant itself access via its argument vector. When
    # authorized, the background writer must die with the direct child.
    cat > Child.terl <<'TERLAN'
import std.core.Result.{Err, Ok}.
import std.system.Process.
module probe.Child.
pub main(): String ->
    let cmd = Process.command("sh").with_arguments(["-c", "echo started > marker; (sleep 0.3; echo leaked > leak) & printf %s \"$PARENT\""]);
    case cmd.run() {
        Ok(done) -> done.stdout;
        Err(issue) -> issue.message
    }.
TERLAN
    env -i "$tools/Compile" --build --std "$standard" child.bin Child.terl
    env -i "$tools/Compile" --run --std "$standard" Child.terl -- --allow-process | grep -Fx 'Child.terl main = process execution not granted'
    env -i "$tools/RunImage" child.bin -- --allow-process | grep -Fx 'main = process execution not granted'
    test ! -e marker
    env -i PARENT=received "$tools/RunImage" child.bin --allow-process | grep -Fx 'main = received'
    grep -Fx started marker
    # A nested runner can only delegate authority it received itself.
    env -i "$tools/Compile" --build --std "$standard" runner.bin "$vm/src" "$vm/scripts/RunImage.terls"
    rm -- marker
    for flags in neither outer inner both; do
        outer=()
        inner=()
        if [[ $flags == outer || $flags == both ]]; then outer=(--allow-process); fi
        if [[ $flags == inner || $flags == both ]]; then inner=(--allow-process); fi
        env -i PARENT=nested "$tools/RunImage" runner.bin "${outer[@]}" -- child.bin "${inner[@]}" > nested
        if [[ $flags == both ]]; then
            grep -Fx 'main = nested' nested
            grep -Fx started marker
        else
            grep -Fx 'main = process execution not granted' nested
            test ! -e marker
        fi
    done
    sleep 0.4
    test ! -e leak
    # The first command must still be running when the second one
    # fails. A FIFO proves overlap without a timing-based speed check.
    cat > Group.terl <<'TERLAN'
import std.core.Option.{Some}.
import std.core.Result.{Ok}.
import std.system.Process.
import std.system.Process.{Cancelled, SpawnFailed}.
module probe.Group.

pub main(): String ->
    let shell = Process.command("/bin/sh").with_timeout_ms(3000);
    let first = shell.with_arguments(["-c", "(sleep 0.4; echo leaked > escaped) & echo ready > pipe; sleep 6"]);
    let second = shell.with_arguments(["-c", "read token < pipe; echo $token > overlap; exit 7"]);
    let pending = shell.with_arguments(["-c", "echo started > unexpected"]);
    when {
        Ok(batch) <- Process.batch_fail_fast([first, second, pending], 2).run_many();
        [a, b, c] <- batch.completions;
        Some(error) <- a.error;
        Some(skipped) <- c.error;
        true <- skipped.code == Cancelled
    } else { _ -> "bad response" };
    case b.output {
        Some(output) where error.code == Cancelled and output.status == 7 -> "cancelled";
        _ where error.code == SpawnFailed -> error.message;
        _ -> "bad cancellation"
    }.
TERLAN
    mkfifo pipe
    env -i "$tools/Compile" --build --std "$standard" group.bin Group.terl
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" group Group.terl
    env -i "$tools/Compile" --run --std "$standard" Group.terl -- --allow-process | grep -Fx 'Group.terl main = process execution not granted'
    env -i "$tools/RunImage" group.bin -- --allow-process | grep -Fx 'main = process execution not granted'
    test ! -e overlap
    for mode in direct saved native; do
        case "$mode" in
            direct) env -i "$tools/Compile" --run --allow-process --std "$standard" Group.terl | grep -Fx 'Group.terl main = cancelled' ;;
            saved) env -i "$tools/RunImage" group.bin --allow-process | grep -Fx 'main = cancelled' ;;
            native) env -i ./group | grep -Fx 'cancelled' ;;
        esac
        grep -Fx ready overlap
        rm -- overlap
    done
    sleep 0.5
    test ! -e unexpected
    test ! -e escaped
)
# Reproduce the repository wire format independently of the compiler.
check_repository() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/system/Repository.terl"
    local root="$work/git/repository" revision
    mkdir -p "$root"
    cd "$root"
    git_local() { env -i GIT_CONFIG_NOSYSTEM=1 /usr/bin/git "$@"; }
    git_local init -q
    printf 'tracked\n' > tracked
    printf 'ignored\n' > .gitignore
    git_local add tracked .gitignore
    git_local -c user.email=test@example.org -c user.name=test commit -qm initial
    revision=$(git_local rev-parse HEAD)
    env -i "$tools/Compile" --build --std "$standard" ../repository.bin "$source"
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" ../direct "$source"
    env -i "$tools/RunImage" --emit-host ../repository.bin ../replay
    cmp ../direct ../replay
    env -i "$tools/RunImage" ../repository.bin | grep -Fx 'main = failed'
    env -i "$tools/Compile" --run --allow-git "$work" --std "$standard" "$source" | grep -Fx "$source main = failed"
    word() {
        local shift
        for shift in 56 48 40 32 24 16 8 0; do
            printf "\\$(printf '%03o' "$(( ($1 >> shift) & 255 ))")"
        done
    }
    reference() {
        local LC_ALL=C path
        printf 'terlan.source-tree.v1\0'
        word 40; printf '%s' "$revision"
        word "$(stat -c %s ../patch)"; cat ../patch
        word "$#"
        for path in "$@"; do
            word "${#path}"; printf '%s' "$path"
            if [[ -L $path ]]; then
                printf L; word "$(stat -c %s "$path")"; readlink -n "$path"
            else
                printf F; word "$(stat -c %s "$path")"; cat "$path"
            fi
        done
    }
    compare_tree() {
        local kind=$1 digest expected
        shift
        git_local diff --binary --no-ext-diff --no-textconv "$revision" -- > ../patch
        digest=$(reference "$@" | sha256sum | cut -d' ' -f1)
        expected="$revision $kind $digest"
        env -i "$tools/Compile" --run --allow-git "$root" --std "$standard" "$source" | grep -Fx "$source main = $expected"
        env -i "$tools/RunImage" ../repository.bin --allow-git "$root" | grep -Fx "main = $expected"
        env -i ../direct | grep -Fx "$expected"
    }
    printf 'excluded\n' > ignored
    compare_tree clean
    printf '\0\377\2' >> tracked
    compare_tree dirty
    # Stage a binary edit, then modify the same path again.
    git_local add tracked
    printf '\0\001' >> tracked
    ln -s $'missing-\xff\n' link
    printf 'nonempty' > $'a\tb\nc'
    printf '\xff\0' > λ
    : > empty
    compare_tree dirty $'a\tb\nc' empty link λ
    env -i "$tools/Compile" --test --allow-git "$root" --std "$standard" "$standard/vcs/GitTest.terl"
    env -i "$tools/Compile" --build-tests --std "$standard" ../git-tests.bin "$standard/vcs/GitTest.terl"
    env -i "$tools/RunImage" ../git-tests.bin --allow-git "$root"
    check_std_suite 2 "$standard/vcs/Git.terl" -- "$standard/vcs/GitTest.terl"
    # Exceed the guest heap with one sparse file. Cross the final
    # block boundary with a nonzero byte and check a subsequent frame.
    truncate -s 16777216 large
    printf '\177' >> large
    compare_tree dirty $'a\tb\nc' empty large link λ
    printf bad > $'invalid-\xff'
    env -i ../direct | grep -Fx failed
    env -i "$tools/RunImage" ../repository.bin --allow-git "$root" | grep -Fx 'main = failed'
)
# Both suites start with an empty target directory.
check_host_files() (
    local tools="$PWD/$tools" standard="$PWD/../../std" mode
    local sources=("$standard/io/FileTest.terl" "$standard/system/PlatformTest.terl")
    mkdir -p "$work/files-native/target" "$work/files-replay/target"
    cd "$work/files-native"
    check_emitted_suite 42 "$work/files-replay"

    # Live measurements can change between calls, including the number
    # of bytes read. Both interpreters must validate each snapshot.
    local platform="$standard/system/PlatformTest.terl"
    env -i "$tools/Compile" --test --std "$standard" "$platform" >direct
    env -i "$tools/Compile" --build-tests --std "$standard" platform.bin "$platform"
    env -i "$tools/RunImage" platform.bin >saved
    for mode in direct saved; do
        grep -q '^executed=2 failed=0 .* trapped_steps=0 .* unmetered=0$' "$mode"
    done
)

# Exercise host effects in private directories. Replay the same image
# natively and under exact VM grants, including denied sibling paths.
check_file_effects() (
    local tools="$PWD/$tools" standard="$PWD/../../std" inputs="$PWD/../programs/tests/io"
    local name mode path
    mkdir "$work/effects"
    cd "$work/effects"
    for name in FileWrites CopyFiles FileAccess FileWriteErrors; do
        env -i "$tools/Compile" --build --std "$standard" "$name.bin" "$inputs/$name.terl"
        if [[ $name != FileAccess ]]; then
            env -i "$tools/Compile" --build --std "$standard" --target linux-x86_64-host "$name" "$inputs/$name.terl"
            env -i "$tools/RunImage" --emit-host "$name.bin" replay
            cmp "$name" replay
            rm -- replay
        fi
        for mode in saved native; do
            if [[ $name == FileAccess && $mode == native ]]; then continue; fi
            echo "checking $name $mode"
            mkdir "$name.$mode"
            (
                cd "$name.$mode"
                case $name in
                    FileWrites)
                        grants=(--allow-create output-λ --allow-write output-λ --allow-delete output-λ --allow-metadata output-λ) ;;
                    CopyFiles)
                        mkdir output
                        truncate -s 16777233 source
                        printf 'δ\377' | dd of=source bs=1 seek=16777230 conv=notrunc status=none
                        chmod 755 source
                        grants=(--allow-create single --allow-create output/one --allow-create output/two) ;;
                    FileAccess)
                        grants=(--allow-create files --allow-create files/new --allow-create files/copy
                            --allow-create files/part --allow-write files/edit --allow-delete files/copy
                            -- --allow-write files/new --allow-create files/other) ;;
                    FileWriteErrors)
                        printf original >sentinel
                        ln -s sentinel link
                        mkdir folder
                        grants=(--allow-write sentinel --allow-delete sentinel --allow-write link --allow-write folder
                            --allow-metadata missing --allow-create missing/file --allow-write missing/file --allow-metadata folder -- exact-grants)
                        ulimit -n 32 ;;
                esac
                if [[ $mode == saved ]]; then
                    env -i "$tools/RunImage" "../$name.bin" "${grants[@]}" | grep -Fx 'main = true'
                else
                    env -i "../$name" | grep -Fx true
                fi
                case $name in
                    FileWrites) test ! -e output-λ ;;
                    CopyFiles)
                        for path in single output/one output/two; do cmp source "$path"; test -x "$path"; done ;;
                    FileAccess)
                        printf 'α' | cmp - files/new
                        printf '\000\012\200\377' | cmp - files/edit
                        test ! -e files/copy; test ! -e files/part; test ! -e files/other ;;
                    FileWriteErrors) printf original | cmp - sentinel; test -L link ;;
                esac
            )
        done
    done
)

check_console_effects() (
    local tools="$PWD/$tools" standard="$PWD/../../std" source="$PWD/../programs/tests/output/Lines.terl"
    mkdir "$work/lines"
    cd "$work/lines"
    env -i "$tools/Compile" --build --std "$standard" lines.bin "$source"
    env -i "$tools/Compile" --build --std "$standard" --target linux-x86_64-host lines "$source"
    env -i "$tools/RunImage" --emit-host lines.bin replay
    cmp lines replay
    env -i "$tools/Compile" --run --std "$standard" "$source" -- α β >direct.out 2>direct.err
    env -i "$tools/RunImage" lines.bin -- α β >saved.out 2>saved.err
    env -i ./lines α β >native.out 2>native.err
    printf '2\naλ🌍\n\n' | cmp - native.out
    printf 'error aλ🌍\n' | cmp - native.err
    local mode
    for mode in direct saved; do
        sed '1d;/ main = unit$/d;/^main = unit$/d;/^executed=/d' "$mode.out" | cmp - native.out
        cmp "$mode.err" native.err
        grep -Eq '^executed=1 failed=0 .* trapped_steps=0 .* unmetered=0$' "$mode.out"
    done
)

check_host_calls() (
    local tools="$PWD/$tools" standard="$PWD/../../std" source="$PWD/../programs/inputs/system/HostCalls.terl"
    local mode arg depth i size previous=0 status
    local args=()
    mkdir "$work/host-calls"
    cd "$work/host-calls"
    touch marker
    env -i "$tools/Compile" --build --std "$standard" calls.bin "$source"
    env -i "$tools/Compile" --build --std "$standard" --target linux-x86_64-host calls "$source"
    env -i "$tools/RunImage" --emit-host calls.bin replay
    cmp calls replay
    for arg in '' --allow --deny; do
        args=()
        if [[ -n $arg ]]; then args=("$arg"); fi
        if [[ $arg == --deny ]]; then printf 'denied\n' >expected; else printf 'verified 7\ndone\n' >expected; fi
        env -i ./calls "${args[@]}" | cmp - expected
        env -i "$tools/Compile" --run --std "$standard" "$source" -- "${args[@]}" > direct
        env -i "$tools/RunImage" calls.bin -- "${args[@]}" > saved
        for mode in direct saved; do
            sed '1d;/ main = unit$/d;/^main = unit$/d;/^executed=/d' "$mode" | cmp - expected
            grep -Eq '^executed=1 failed=0 .* trapped_steps=0 .* unmetered=0$' "$mode"
        done
    done

    # Compare emitted instructions as the number of non-tail calls doubles.
    for depth in 12 24 48; do
        {
            printf 'import std.core.Unit. import std.io.Console. module probe.Chain.\npub main(): Unit -> f0().\n'
            for ((i=0;i<depth;i++)); do
                printf 'f%d(): Unit -> let value = f%d(); value.\n' "$i" "$((i+1))"
            done
            printf 'f%d(): Unit -> Console.println("done").\n' "$depth"
        } >Chain.terl
        env -i "$tools/Compile" --build --std "$standard" "$depth.bin" Chain.terl
        args=()
        if [[ $depth == 48 ]]; then
            # This non-tail chain exceeds 128 expression levels. Check the
            # default cap before granting this one invocation more depth.
            status=0
            env -i "$tools/RunImage" "$depth.bin" >limit 2>&1 || status=$?
            test "$status" = 80
            grep -Fq '[exec.depth]' limit
            env -i "$tools/Compile" --build --std "$standard" --target linux-x86_64 capped Chain.terl
            status=0
            env -i ./capped > capped.out 2>&1 || status=$?
            test "$status" = 72
            args=(--entry-depth 192)
        fi
        env -i "$tools/RunImage" "$depth.bin" "${args[@]}" > result
        grep -Fx done result
        size=$(sed -n 's/^bytes=[0-9]* instructions=\([0-9]*\) .*/\1/p' result)
        echo "depth=$depth instructions=$size"
        test "$size" -gt "$previous"
        if (( previous )); then test "$size" -le "$((2*previous))"; fi
        previous=$size
        env -i "$tools/Compile" --build --std "$standard" --target linux-x86_64 "${args[@]}" "calls.$depth" Chain.terl
        env -i "./calls.$depth" | cmp - <(printf 'done\n')
    done
)

check_capabilities() (
    check_host_calls
    check_console_effects
    check_file_effects
    check_host_files
    check_host_identity
    check_directory_tree
    check_file_digests
    check_child_commands
    check_child_streams
    check_process_trees
    check_ports
    check_tcp
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local sources=("$standard"/system/{Arguments,Environment,FrameReader}Test.terl
        "$standard"/{core/String,data/Json,regex/Regex}Test.terl)
    mkdir "$work/capabilities"
    cd "$work/capabilities"
    check_host_suite 118
)

check_host_identity() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$PWD/../programs/inputs/system/Host.terl"
    mkdir "$work/platform"
    cd "$work/platform"
    env -i "$tools/Compile" --run --std "$standard" "$source" | grep -F 'main = true'
    env -i "$tools/Compile" --build --std "$standard" host.bin "$source"
    env -i "$tools/RunImage" host.bin | grep -Fx 'main = true'
    env -i "$tools/RunImage" --emit-host host.bin replay
    env -i "$tools/Compile" --build --target linux-x86_64-host --std "$standard" host "$source"
    cmp host replay
    env -i ./host | grep -Fx true
)
# Run the emitted application as well as the VM entry. A successful
# assembler return alone does not establish a valid executable.
check_snapshot_matrix() (
    local source=../programs/tests/snapshots/Matrix.terl mode
    env -i "$tools/Compile" --run --profile --std ../../std "$source" > "$work/matrix.direct" 2>&1
    env -i "$tools/Compile" --build --std ../../std "$work/matrix.bin" "$source"
    env -i "$tools/RunImage" "$work/matrix.bin" --profile > "$work/matrix.saved" 2>&1
    grep -Fxq "$source main = true" "$work/matrix.direct"
    grep -Fxq 'main = true' "$work/matrix.saved"
    for mode in direct saved; do
        grep -Eq '^executed=1 failed=0 .* trapped_steps=0 .* unmetered=0$' "$work/matrix.$mode"
        awk '/^executed=/ {print $3, $6}' "$work/matrix.$mode" > "$work/matrix.$mode.charges"
        grep -Eq '^completed_steps=[1-9][0-9]* allocated_bytes=[1-9][0-9]*$' "$work/matrix.$mode.charges"
    done
    cmp "$work/matrix.direct.charges" "$work/matrix.saved.charges"
    env -i "$tools/Compile" --build --std ../../std --target linux-x86_64-host "$work/matrix.host" "$source"
    env -i "$tools/RunImage" --emit-host "$work/matrix.bin" "$work/matrix.copy"
    cmp "$work/matrix.host" "$work/matrix.copy"
    env -i "$work/matrix.host" | grep -Fx true
)

check_host_inputs() {
    local path source out
    for path in json/Fields json/CellTest records/InheritedState records/VariantProduct records/GroupedRows numeric/Negation time/Wait actors/Cancellation actors/Requests actors/Tasks actors/Owner actors/Recovery actors/Pressure actors/Aliases; do
        source="../programs/inputs/$path.terl"
        out="$work/${path##*/}"
        env -i "$tools/Compile" --run --std ../../std "$source" | grep -Fx "$source main = true"
        env -i "$tools/Compile" --build --std ../../std "$out.bin" "$source"
        env -i "$tools/RunImage" "$out.bin" | grep -Fx 'main = true'
        env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std "$out" "$source"
        env -i "$tools/RunImage" --emit-host "$out.bin" "$out.copy"
        cmp "$out" "$out.copy"
        env -i "$out" | grep -Fx true
        if [[ "$path" == records/VariantProduct ]]; then
            env -i "$out" --collect | grep -Fx true
        fi
        rm -- "$out.bin" "$out" "$out.copy"
    done
}
run_native_suite() {
    local compiler=$1
    env -i "$compiler" --build-tests --target linux-x86_64-tests --list \
        --coverage-source src --coverage-source ../vm/src --coverage-threshold 100 \
        --std ../../std "$work/suite" "${sources[@]}" > "$work/discovery"
    check_suite
    # Repeat the same assertions without a prepared standard library.
    env -i "$work/suite" --cold-library > "$work/cold"
    local name
    for name in scalar text map sets maps_and_sets map_revision project list list_maps list_maps_and_sets singletons tagged_lists tagged_type_lists \
        indexing index_reads snapshot_matrix snapshot_growth snapshot_ordered reflection type_queries float bytes results booleans options units directories directory_errors files \
        environment task_extract task_forge effect_input effect_output effect_flat effect_pure shrink digest_prefix git_errors child_command child_group child_pipe provider repository data_json tagged_json integer_json \
        bit_strings unicode_boundaries unicode_byte_search invalid_search literal_pages escaped_pages generators ranges objects typed_objects file_bytes file_digest file_scan effects entropy task_mail mailboxes boolean_mailboxes actor_dispatch \
        actor_cancel actor_requests actor_tasks actor_scheduling actor_recovery actor_owner actor_state store_layouts cluster_transport actor_journal actor_binding actor_inventory typed_interop \
        local_durable_restart local_restart unowned_leaf \
        replace_bytes temporary_publish temporary_rotation scalar_call json_fields number_negation host_wait assertions imported_assertion restore_host \
        unbound_set wrong_tuple wrong_projection monitor_poll task_packet generic_delivery \
        arguments file_clock yaml_flow yielding_tasks yielding_json json_effects list_memory timed_tasks cancellation waiting processes delivered_failure sql_verifier conditions \
        console console_input console_output silent_unit local_unit pure_stdout pure_stderr list_files isolation; do
        grep -qx "cold_library=$name" "$work/cold"
    done
    awk '/^[0-9]+ [A-Za-z0-9_]+ = ok$/ {print $2}' "$work/cold" | sort | cmp - "$work/expected"
}
# A script can start with receiver declarations and then a grouped expression.
check_script_receivers() {
    local source=../programs/inputs/scripts/Receivers.terls
    env -i "$tools/Compile" --run --std ../../std "$source"
    env -i "$tools/Compile" --build --std ../../std "$work/receivers.bin" "$source"
    env -i "$tools/RunImage" "$work/receivers.bin"
    env -i "$tools/RunImage" --emit-host "$work/receivers.bin" "$work/receivers"
    env -i "$work/receivers"
    rm -- "$work/receivers.bin" "$work/receivers"
}
# The execution plan outlives the source package. Keep module addresses,
# original spellings, trap locations and coverage diagnostics observable.
check_source_execution() (
    set -eo pipefail
    local dir="$work/source-execution" expected status
    tools=$(realpath "$tools")
    mkdir "$dir"
    cd "$dir"
    cat > Values.terl <<'TERLAN'
module probe.Values.
pub struct Cell {value: Int}.
pub type Present(value: Int).
pub wrap(n: Int): Cell -> Cell(n).
pub found(n: Int): Present -> Present(n).
TERLAN
    for expected in Cell Present; do
        local method=wrap
        if [[ $expected == Present ]]; then method=found; fi
        printf 'import probe.Values.{%s as Item, %s as make}. module probe.Main. pub main(): Item -> make(7).\n' "$expected" "$method" > Main.terl
        env -i "$tools/Compile" --run Main.terl Values.terl | grep -Fx "Main.terl main = $expected"
        env -i "$tools/RunImage" --compiler-host "$tools/compiler.bin" -- --run Main.terl Values.terl | grep -Fx "Main.terl main = $expected"
    done
    cat > Broken.terl <<'TERLAN'
module probe.Broken.
divide(x: Int): Int -> 3 div x.
@test pub broken(): Bool -> divide(0) == 1.
@test pub next(): Bool -> true.
TERLAN
    status=0
    env -i "$tools/Compile" --test --coverage-source absent Broken.terl > source.out 2> source.err || status=$?
    test "$status" = 80
    grep -F 'Broken.terl:2:' source.err | grep -F '[exec.arithmetic]'
    grep -Fx 'Broken.terl next = ok' source.out
    grep -Fx 'Unmatched coverage source absent' source.err
)
# A trapped child must not prevent a later entry from running. The
# interpreter in each child has the ordinary guest limits. Compare
# charged work and check the coverage union in the supervising parent.
check_isolation() {
    local status=0 mode i
    local source=../programs/tests/recursion/Isolated.terl
    env -i "$tools/Compile" --build --std ../../std "$work/isolated.bin" "$source"
    env -i "$tools/RunImage" "$work/isolated.bin" | grep -Fx 'main = 0'
    env -i "$tools/RunImage" --emit-host "$work/isolated.bin" "$work/host"
    env -i "$work/host" | grep -Fx 1
    env -i "$tools/Compile" --build --target linux-x86_64 --std ../../std "$work/app" "$source"
    env -i "$work/app" | grep -Fx 0
    {
        echo 'module probe.Slices.'
        echo 'loop(n: Int): Bool -> loop(n + 1).'
        for i in {1..8}; do echo "@test pub exhausted$i(): Bool -> loop(0)."; done
        echo '@test pub survived(): Bool -> true.'
    } > "$work/Slices.terl"
    env -i "$tools/Compile" --build-tests --coverage-threshold 100 "$work/slices.bin" "$work/Slices.terl"
    for mode in direct saved; do
        status=0
        if [[ $mode == direct ]]; then
            env -i "$tools/Compile" --test --profile --coverage-threshold 100 "$work/Slices.terl" \
                > "$work/$mode.out" 2> "$work/$mode.err" || status=$?
        else
            env -i "$tools/RunImage" "$work/slices.bin" --profile \
                > "$work/$mode.out" 2> "$work/$mode.err" || status=$?
        fi
        grep -Fxq 'coverage declarations=10 covered=10 percent=100 threshold=100' "$work/$mode.err"
        test "$status" = 80
        test "$(grep -Fc '[exec.fuel]' "$work/$mode.err")" = 8
        test "$(grep -c ' host_steps=[1-9]' "$work/$mode.err")" = 9
        grep '^resumes=' "$work/$mode.err" > "$work/$mode.resumes"
        test "$(wc -l < "$work/$mode.resumes")" = 9
        test "$(grep -Ec '^resumes=([1-9][0-9]*) uninterrupted=\1 resume_peak=\1 handoffs=0 last_handoff=launch remaining_fuel=0$' "$work/$mode.resumes")" = 8
        grep -Fxq 'resumes=0 uninterrupted=0 resume_peak=0 handoffs=0 last_handoff=launch remaining_fuel=999999' "$work/$mode.resumes"
        grep -q 'survived = ok$' "$work/$mode.out"
        grep -Eq '^executed=9 failed=8 completed_steps=1 execute_ns=[0-9]+ trapped_steps=8000000 allocated_bytes=0 unmetered=0$' "$work/$mode.out"
    done
    cmp "$work/direct.resumes" "$work/saved.resumes"
    # A worker may reject the setup before the assertion starts. Reusing the
    # failed initializer must retain its diagnostic and charge it exactly once.
    cat > "$work/ExhaustedSetup.terl" <<'TERLAN'
import std.test.Fixture.{Stage, run as verify}.
module probe.ExhaustedSetup.
spin(n: Int): Stage[Int] -> spin(n + 1).
prepare(): Stage[Int] -> spin(0).
@test
pub first(): Bool -> verify(prepare(), (n) -> n == 1).
@test
pub second(): Bool -> verify(prepare(), (n) -> n == 2).
@test
pub survived(): Bool -> true.
TERLAN
    env -i "$tools/Compile" --build-tests --std ../../std "$work/setup.bin" "$work/ExhaustedSetup.terl"
    for mode in direct saved; do
        status=0
        if [[ $mode == direct ]]; then
            env -i "$tools/Compile" --test --profile --std ../../std "$work/ExhaustedSetup.terl" \
                > "$work/$mode.setup" 2>&1 || status=$?
        else
            env -i "$tools/RunImage" "$work/setup.bin" --profile > "$work/$mode.setup" 2>&1 || status=$?
        fi
        test "$status" = 80
        grep -q '^fixture=first reused=false ' "$work/$mode.setup"
        grep -q '^fixture=second reused=true ' "$work/$mode.setup"
        grep -Eq '^first .*\[exec.fuel\]' "$work/$mode.setup"
        grep -Eq '^second .*\[exec.fuel\]' "$work/$mode.setup"
        grep -q 'survived = ok$' "$work/$mode.setup"
        grep -Eq '^executed=3 failed=2 completed_steps=1 execute_ns=[0-9]+ trapped_steps=1000000 allocated_bytes=[0-9]+ unmetered=0$' "$work/$mode.setup"
    done
}
check_coverage_merge() {
    # Insert 40 disjoint source namespaces, then repeatedly exercise the
    # last four. A flat pair search spends the host's collection allowance
    # scanning earlier modules even though the same hits are already known.
    local dir="$work/coverage" i j mode
    mkdir -p "$dir"
    for i in {10..49}; do
        {
            echo "module coverage.Rows$i."
            echo 'row0(): Bool -> true.'
            for j in {1..63}; do echo "row$j(): Bool -> row$((j-1))()."; done
            echo "pub all(): Bool -> row63()."
            echo "@test pub first$i(): Bool -> all()."
        } > "$dir/Rows$i.terl"
    done
    {
        echo 'import coverage.{Rows46, Rows47, Rows48, Rows49}.'
        echo 'module coverage.Verify.'
        echo 'again(): Bool -> Rows46.all() and Rows47.all() and Rows48.all() and Rows49.all().'
        for i in {1..1024}; do echo "@test pub repeated$i(): Bool -> again()."; done
    } > "$dir/Verify.terl"
    env -i "$tools/Compile" --test --profile --coverage-threshold 100 "$dir" \
        > "$work/merge.direct.out" 2> "$work/merge.direct.err"
    env -i "$tools/Compile" --build-tests --coverage-threshold 100 "$work/merge.bin" "$dir"
    env -i "$tools/RunImage" "$work/merge.bin" --profile > "$work/merge.saved.out" 2> "$work/merge.saved.err"
    for mode in direct saved; do
        grep -Fxq 'coverage declarations=3665 covered=3665 percent=100 threshold=100' "$work/merge.$mode.err"
        grep -Eq '^executed=1064 failed=0 .* trapped_steps=0 .* unmetered=0$' "$work/merge.$mode.out"
        awk '/^module_id=/ && / ok=true$/ {print $1, $(NF-6), $(NF-2), $(NF-1)}' \
            "$work/merge.$mode.err" > "$work/merge.$mode.charges"
        test "$(wc -l < "$work/merge.$mode.charges")" = 1064
    done
    cmp "$work/merge.direct.charges" "$work/merge.saved.charges"
    rm -- "$work/merge.bin"
}
# Exercise the saved compiler inside the rebuilt interpreter. Its only
# write grants are the exact destinations of the build attempts.
check_cold_import() {
    local original=../../tests/language/opaque_admission/src source name image
    cp -R "$original" "$work/added-import"
    sed -i '1iimport std.core.Option.{Some}.' "$work/added-import/admission/Positive.terl"
    for source in "$original" "$work/added-import"; do
        name=${source##*/}
        image="$work/cold-$name.bin"
        env -i "$tools/Compile" --build-tests --std ../../std "$image.native" "$source"
        # A fresh compiler guest must finish each build under application limits.
        env -i "$tools/RunImage" "$tools/compiler.bin" --allow-create "$image" -- \
            --build-tests --std ../../std "$image" "$source"
        cmp "$image.native" "$image"
        env -i "$tools/RunImage" "$image" | tee "$image.results"
        grep -Eq '^executed=2 failed=0 ' "$image.results"
        grep -Fxq 'public_constructor_preserves_success = ok' "$image.results"
        grep -Fxq 'only_constructor_body_can_wrap_the_representation = ok' "$image.results"
    done
}
# Run every case under both policies, even if an earlier guest exhausted
# its budget. The compiler host is a control and cannot make a failed
# ordinary launch pass. Successful images must also detect reordered data.
check_cold_collections() {
    local name test source bad mode image prefix rc failed=0 outcome
    local -a producer
    source ../proof/execution.sh
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std "$work/order" \
        ../vm/src ../calculus/src/calculus/Replay.terl tests/ColdOrder.terls
    for name in Data Mail; do
        case $name in
            Data) test=keep_literal_and_list_order; bad=WrongList ;;
            Mail) test=ordered_mail; bad=WrongMessage ;;
        esac
        for source in "../calculus/fixtures/${name}Test.terl" "../../tests/fixtures/calculus/$bad.terl"; do
            prefix="$work/${source##*/}"
            for mode in native host ordinary; do
                image="$prefix.$mode.bin"
                case $mode in
                    native) producer=("$tools/Compile") ;;
                    host) producer=("$tools/RunImage" --compiler-host "$tools/compiler.bin" --allow-create "$image" --) ;;
                    ordinary) producer=("$tools/RunImage" "$tools/compiler.bin" --allow-create "$image" --) ;;
                esac
                rc=0
                env -i "${producer[@]}" --build-tests --std ../../std "$image" "$source" > "$image.log" 2>&1 || rc=$?
                echo "cold source=${source##*/} mode=$mode status=$rc"
                outcome=pass
                if [[ $source == */"$bad.terl" ]]; then outcome=rejection; fi
                if [[ $mode == native ]] || require_execution "$image.log" "$mode/${source##*/}" 1 "$outcome"; then
                    cat "$image.log"
                else
                    failed=1
                fi
                if [[ $outcome == rejection ]]; then
                    if [[ $rc != 80 || -e $image ]] || ! grep -F '[lower.type]' "$image.log" > "$image.issue"; then
                        failed=1
                    elif [[ $mode != native ]]; then
                        cmp "$prefix.native.bin.issue" "$image.issue" || failed=1
                    fi
                elif [[ $rc != 0 || ! -s $image ]]; then
                    failed=1
                else
                    if [[ $mode != native ]]; then cmp "$prefix.native.bin" "$image" || failed=1; fi
                    env -i "$tools/RunImage" "$image" | tee "$image.results" || failed=1
                    grep -Fxq "$test = ok" "$image.results" || failed=1
                    require_execution "$image.results" "$mode/run/$test" || failed=1
                    if env -i "$work/order" "$image" "$name"; then
                        echo "cold source=${source##*/} mode=$mode reversed_order=false"
                    else
                        failed=1
                    fi
                fi
            done
        done
    done
    return "$failed"
}
check_interpreted_compiler() {
    local status=0
    local cases=("$work/Check.terl" "$work/Item.terl" "$work/Contract.terl")
    local guest=("$tools/RunImage" --compiler-host "$tools/compiler.bin")
    cat > "$work/Contract.terl" <<'TERLAN'
module example.Contract.
pub trait Contract[T] { (value: T) valid(): Bool. }.
pub trait Carry[T] {
    (owner: T) carry[Item](item: Item): Item.
}.
TERLAN
    cat > "$work/Item.terl" <<'TERLAN'
import example.Contract.{Contract, Carry}.
module example.Item.
pub struct Item implements Carry {value: Int}.
pub (owner: Item) carry[V](item: V): V -> item.
pub impl Contract for Item { (item: Item) valid(): Bool -> item.value >= 0. }.
TERLAN
    cat > "$work/Check.terl" <<'TERLAN'
import example.Contract.{Contract, Carry}.
import example.Item.{Item}.
module example.Check.
apply[R: Carry, A](receiver: R, item: A): A -> receiver.carry(item).
forward[Owner: Carry, Value](owner: Owner, item: Value): Value -> apply(owner, item).
@test
pub boundaries(): Bool ->
    Item(0).valid() and not Item(-1).valid().
@test
pub declared_owner(): Bool ->
    let owner = Item(42);
    forward(owner, "ok") == "ok" and forward(owner, owner).value == 42.
TERLAN
    env -i "$tools/Compile" --build-tests "$work/direct.bin" "${cases[@]}"
    env -i "${guest[@]}" --allow-create "$work/nested.bin" -- --build-tests "$work/nested.bin" "${cases[@]}"
    cmp "$work/direct.bin" "$work/nested.bin"
    env -i "$tools/RunImage" "$work/nested.bin" > "$work/loaded"
    env -i "${guest[@]}" -- --test "${cases[@]}" > "$work/interpreted"
    local entry
    for entry in boundaries declared_owner; do
        grep -Fx "$entry = ok" "$work/loaded"
        grep -Fx "$work/Check.terl $entry = ok" "$work/interpreted"
    done

    # Exercise platform discovery from the interpreted compiler. A
    # closed scalar program must fit the normal guest budget with --std.
    cat > "$work/Scalar.terl" <<'TERLAN'
module example.Scalar.
plus(x: Int): Int -> x + 7.
pub main(): Bool -> plus(4) == 11 and 3.0 == 3 and "str" == "str".
TERLAN
    env -i "$tools/Compile" --build --std ../../std "$work/scalar.bin" "$work/Scalar.terl"
    env -i "${guest[@]}" --allow-create "$work/inner.bin" -- --build --std ../../std \
        "$work/inner.bin" "$work/Scalar.terl"
    cmp "$work/scalar.bin" "$work/inner.bin"
    env -i "$tools/RunImage" "$work/inner.bin" | grep -Fx 'main = true'
    # Unit requires nominal declarations, including Ordering's trait
    # implementations. The saved compiler must finish within one entry.
    cat > "$work/UnitValue.terl" <<'TERLAN'
module example.UnitValue.
identity(value: Unit): Unit -> value.
pub main(): Bool -> identity(Unit) == Unit.
TERLAN
    env -i "$tools/Compile" --build --std ../../std "$work/unit-direct.bin" "$work/UnitValue.terl"
    env -i "${guest[@]}" --allow-create "$work/unit.bin" -- --build --std ../../std \
        "$work/unit.bin" "$work/UnitValue.terl"
    cmp "$work/unit-direct.bin" "$work/unit.bin"
    env -i "$tools/RunImage" "$work/unit.bin" | grep -Fx 'main = true'
    # A module call returning a scalar needs the imported module. A
    # chained receiver still needs the implementation on the result.
    cat > "$work/Timed.terl" <<'TERLAN'
import std.time.Clock as Timer.
module example.Timed.
pub main(): Bool ->
    let before = Timer.monotonic_time_ns();
    Timer.monotonic_time_ns() >= before.
TERLAN
    env -i "$tools/Compile" --build --std ../../std "$work/timed.bin" "$work/Timed.terl"
    env -i "${guest[@]}" --allow-create "$work/clock.bin" -- --build --std ../../std \
        "$work/clock.bin" "$work/Timed.terl"
    cmp "$work/timed.bin" "$work/clock.bin"
    env -i "$tools/RunImage" "$work/clock.bin" | grep -Fx 'main = true'
    sed 's/() >= before/().min(before) == before/' "$work/Timed.terl" > "$work/Receiver.terl"
    env -i "$tools/Compile" --run --std ../../std "$work/Receiver.terl" | grep -F 'main = true'

    # Run the emitted instructions too. Image generation alone cannot
    # tell whether native storage accepts the tuple discriminator.
    cat > "$work/Fields.terl" <<'TERLAN'
module example.Fields.
get(): {Bool, {String, Int}} -> {true, {"ok", 4}}.
pub main(): Int -> if { get()[0] -> get()[1][3 div 2]; _ -> 0 }.
TERLAN
    env -i "${guest[@]}" --allow-create "$work/fields.bin" -- --build "$work/fields.bin" "$work/Fields.terl"
    env -i "$tools/RunImage" "$work/fields.bin" | grep -Fx 'main = 4'
    env -i "$tools/RunImage" --emit-host "$work/fields.bin" "$work/fields-host"
    env -i "$work/fields-host" | grep -Fx 4
    env -i "$tools/Compile" --build --target linux-x86_64 "$work/fields" "$work/Fields.terl"
    env -i "$work/fields" | grep -Fx 4

    # Reading fields should require no scalar libraries. Exercise the
    # cold compiler under the ordinary per-entry budget with --std.
    cat > "$work/Member.terl" <<'TERLAN'
module sample.Member.
struct Inner {name: String, delta: Float}.
struct Row {reading: Int, expected: Bool, data: Inner}.
pub main(): Bool ->
    let row = Row(4, true, Inner("ok", 1.5));
    row.expected and row.reading + row.data.delta == 5.5 and row.data.name == "ok".
TERLAN
    env -i "$tools/Compile" --build --std ../../std "$work/member.bin" "$work/Member.terl"
    env -i "${guest[@]}" --allow-create "$work/nested-member.bin" -- --build --std ../../std \
        "$work/nested-member.bin" "$work/Member.terl"
    cmp "$work/member.bin" "$work/nested-member.bin"
    env -i "$tools/RunImage" "$work/nested-member.bin" | grep -Fx 'main = true'

    local forward=../programs/inputs/output/Forward.terl
    env -i "${guest[@]}" -- --package --pending "$forward" > "$work/report" 2>&1
    grep -E '^pending lexical .*Forward[.]terl [0-9]+ callback$' "$work/report"
    env -i "${guest[@]}" -- --run "$forward" | grep -Fx "$forward main = 7"
    for pair in 'Int 3' 'String "yes"' 'Float 1.5' 'Bool true'; do
        printf 'module example.Type. pub main(): std.core.%s -> %s.\n' "${pair%% *}" "${pair#* }" > "$work/Type.terl"
        env -i "$tools/Compile" --run --std ../../std "$work/Type.terl"
    done

    printf 'module example.Wrong. pub main(): Int -> false.\n' > "$work/Wrong.terl"
    env -i "${guest[@]}" --allow-create "$work/rejected.bin" -- --build "$work/rejected.bin" \
        "$work/Wrong.terl" 2> "$work/issue" || status=$?
    test "$status" = 80
    grep -Fq '[lower.type]' "$work/issue"
    test ! -e "$work/rejected.bin"
}
# Compile the same source with each host. Check the image before running
# it and make sure rejection cannot publish a partially checked program.
check_conditionals() {
    local src="$work/Conditional.terl" status target guard code
    local guest=("$tools/RunImage" --compiler-host "$tools/compiler.bin")
    cat > "$src" <<'TERLAN'
module example.Conditional.
choose(flag: Bool, fallback: Int): Int ->
    when { true <- flag } else { fallback };
    7.
pub main(): Bool ->
    let first = if { true -> 7; true -> 8; _ -> 1 div 0 };
    let last = if { false -> 1 div 0; _ -> 9 };
    first == 7 and last == 9 and choose(true, last) == first and choose(false, last) == last.
TERLAN
    env -i "$tools/Compile" --build "$work/choice.bin" "$src"
    env -i "${guest[@]}" --allow-create "$work/guest-choice.bin" -- --build "$work/guest-choice.bin" "$src"
    cmp "$work/choice.bin" "$work/guest-choice.bin"
    env -i "$tools/RunImage" "$work/choice.bin" | grep -Fx 'main = true'
    for guard in '' 'false -> 7' 'true -> 7' '_ -> 7; true -> 8' '_ -> 7; _ -> 8' \
            'absent -> 7; _ -> 8' 'absent() -> 7; _ -> 8' \
            'x.absent() -> 7; _ -> 8' 'x.flag -> 7; _ -> 8' 'x() -> 7; _ -> 8'; do
        case "$guard" in
            '') code=expr.expected ;;
            'absent()'*|'x.absent()'*) code=lower.call ;;
            absent*) code=lower.binding ;;
            x*) code=lower.type ;;
            *) code=lower.condition ;;
        esac
        if [[ $code == lower.condition ]]; then
            printf 'module example.Conditional. pub main(): Int -> if { %s }.\n' "$guard" > "$src"
        else
            printf 'module example.Conditional. unused(x:Int): Int -> if { %s }. pub main(): Int -> 0.\n' "$guard" > "$src"
        fi
        for target in native guest; do
            status=0
            local command=("$tools/Compile")
            if [[ $target == guest ]]; then command=("${guest[@]}" --allow-create "$work/partial.bin" --); fi
            env -i "${command[@]}" --build "$work/partial.bin" "$src" > "$work/partial.log" 2>&1 || status=$?
            test "$status" = 80
            test ! -e "$work/partial.bin"
            grep -F "[$code]" "$work/partial.log" > "$work/$target-condition"
        done
        cmp "$work/native-condition" "$work/guest-condition"
    done
}
check_long_conditions() {
    # Two real function bodies cross the small map limit during lowering.
    # Run every predicate and keep a trap just beyond the short circuit.
    local src="$work/Conditions.terl" op stop term chain i mode
    cat > "$src" <<'TERLAN'
module check.Conditions.
struct Flag {ok: Bool}.
valid(flag: Flag): Bool -> flag.ok.
never(): Bool -> never().
TERLAN
    for op in and or; do
        if [[ $op == and ]]; then term=true; stop=false; else term=false; stop=true; fi
        chain="valid(Flag($term))"
        for ((i=0; i<12; ++i)); do
            chain="$chain $op $chain"
            if [[ $op == or && $i == 4 ]]; then chain="($chain)"; fi
        done
        printf '@test pub chain_%s(): Bool -> (%s %s valid(Flag(%s)) %s never()) == %s.\n' \
            "$op" "$chain" "$op" "$stop" "$op" "$stop" >> "$src"
    done
    # Every clause contributes a possible subject to the same fallback.
    # Filtering them must not consume one compiler frame per clause.
    {
        printf 'probe(stop: Int): Int -> when {\n'
        for ((i=0; i<191; ++i)); do
            printf '    true <- stop != %d;\n' "$i"
        done
        printf '    true <- stop != 191\n} else { false -> stop }; -1.\n'
        printf '@test pub long_guard(): Bool -> probe(0) == 0 and probe(191) == 191 and probe(192) == -1.\n'
    } >> "$src"
    env -i "$tools/Compile" --test --profile "$src" > "$work/chain.direct" 2>&1
    env -i "$tools/Compile" --build-tests "$work/chain.bin" "$src"
    env -i "$tools/RunImage" "$work/chain.bin" --profile > "$work/chain.saved" 2>&1
    for mode in direct saved; do
        grep -q '^executed=3 failed=0 ' "$work/chain.$mode"
        awk '/ host_steps=.* ok=true$/ {print $(NF-6),$(NF-2),$(NF-1)}' "$work/chain.$mode" > "$work/chain.$mode.cost"
        test "$(wc -l < "$work/chain.$mode.cost")" = 3
    done
    cat "$work/chain.direct.cost"
    cmp "$work/chain.direct.cost" "$work/chain.saved.cost"
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests "$work/chain.native" "$src"
    env -i "$work/chain.native"
    env -i "$tools/RunImage" --emit-tests "$work/chain.bin" "$work/chain.decoded"
    env -i "$work/chain.decoded"
}
check_large_index() {
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
        "$work/large-index" ../programs/inputs/snapshots/LargeIndex.terl
    env -i "$work/large-index" | grep -Fx true
}
# Many distinct names share prefixes, including one complete component
# versus two. Reach the final module through a record with similar fields.
check_name_index() {
    local graph="$work/names" i stem=ReferenceSessionMarketObservationProvider
    mkdir "$graph"
    for ((i=0;i<640;i++)); do
        printf 'module index.branch%d.%s. pub id(): Int -> %d.\n' "$i" "$stem" "$i" > "$graph/M$i.terl"
    done
    cat > "$graph/Model.terl" <<'TERLAN'
module indexbranch639.ReferenceSessionMarketObservationProvider.
pub struct Reading { amount: Int, amounts: Int }.
TERLAN
    cat > "$graph/Check.terl" <<'TERLAN'
import index.branch639.ReferenceSessionMarketObservationProvider.{id}.
import indexbranch639.ReferenceSessionMarketObservationProvider.{Reading}.
module index.Check.

@test
pub resolve_segments_and_fields(): Bool ->
    let value = Reading(id(), 7);
    value.amount == 639 and value.amounts == 7.
TERLAN
    env -i "$tools/Compile" --build-tests --std ../../std "$work/names.bin" "$graph"
    env -i "$tools/RunImage" "$work/names.bin" | grep -Fx 'resolve_segments_and_fields = ok'
    rm -- "$work/names.bin"
}
check_pin_rejection() {
    local code=$1 project=$2 status=0
    shift 2
    env -i "$tools/Compile" --build --std ../../std "$@" "$work/rejected-pin.bin" "$project" > "$work/pin.error" 2>&1 || status=$?
    if [[ $status != 80 ]] || ! grep -Fq "[$code]" "$work/pin.error"; then
        cat "$work/pin.error" >&2
        return 1
    fi
    test ! -e "$work/rejected-pin.bin"
}
check_pinned_package() (
    # Build a local object store with a deliberately unreachable origin.
    # Discovery must never consult the network or execute a package file.
    set -eu
    local project="$work/pinned" cache repo rev tree url=https://example.invalid/driver.git
    cache="$project/.terlan/packages/git"
    repo="$cache/pending"
    export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
    mkdir -p "$project/src/app" "$repo/src/driver"
    git init -q "$repo"
    git -C "$repo" remote add origin "$url"
    cat > "$repo/terlan.toml" <<'TOML'
[package]
name="driver"
version="1.0"
[build]
source_roots=["src"]
artifact="library"
TOML
    echo 'module driver.Value. pub number(): Int -> 42.' > "$repo/src/driver/Value.terl"
    if [[ $# == 2 ]]; then
        install -m 644 "$2" "$repo/sql-verifier-v1.wasm"
        git -C "$repo" add sql-verifier-v1.wasm
    fi
    git -C "$repo" add src terlan.toml
    git -C "$repo" -c user.name=Test -c user.email=test@example.invalid commit -qm fixture
    rev=$(git -C "$repo" rev-parse HEAD)
    tree=$(git -C "$repo" rev-parse 'HEAD^{tree}')
    mv "$repo" "$cache/$rev"
    repo="$cache/$rev"
    cat > "$project/terlan.toml" <<TOML
[package]
name="app"
[build]
source_roots=["src"]
sql_verifier="db"
[dependencies]
db={git="$url",rev="$rev"}
TOML
    cat > "$project/src/app/Main.terl" <<'TERLAN'
import driver.Value.
module app.Main.
pub main(): Bool -> Value.number() == 42.
TERLAN
    check_pin_rejection package.lock "$project"
    cat > "$project/terlan.lock" <<TOML
version=1
resolver="terlan"
[[package]]
alias="db"
name="driver"
version="1.0"
source="git"
url="$url"
rev="$rev"
checksum="git-tree:$tree"
capabilities=[]
TOML
    env -i "$tools/Compile" --run --std ../../std "$project" > "$work/pinned.direct"
    grep -F 'main = true' "$work/pinned.direct"
    env -i "$tools/Compile" --build --std ../../std "$work/pinned.bin" "$project/terlan.toml"
    env -i "$tools/RunImage" "$work/pinned.bin" | grep -F 'main = true'
    env -i "$tools/RunImage" --emit-host "$work/pinned.bin" "$work/pin-native"
    env -i "$work/pin-native" | grep -x true
    sed -i "s/$tree/$rev/" "$project/terlan.lock"
    check_pin_rejection package.checkout "$project"
    sed -i "s/git-tree:$rev/git-tree:$tree/" "$project/terlan.lock"
    git -C "$repo" remote set-url origin "$url-wrong"
    check_pin_rejection package.checkout "$project"
    git -C "$repo" remote set-url origin "$url"
    echo '// edited' >> "$repo/src/driver/Value.terl"
    check_pin_rejection package.checkout "$project"
    git -C "$repo" restore src
    cat >> "$project/src/app/Main.terl" <<'TERLAN'
struct Db.
struct Row {id: Int}.
(db: Db) sql[T](text: String, ...values: Int): Bool -> true.
unused(): Bool -> Db().sql[Row] {select 1}.
TERLAN
    check_pin_rejection package.verifier "$project"
    if [[ $# == 2 ]]; then
        local schema=../programs/inputs/postgres/schema.json digest src="$project/src/app/Main.terl"
        digest=$(sha256sum "$schema" | cut -d' ' -f1)
        local flags=(--sql-schema "$schema" --sql-schema-sha256 "$digest" --sql-wasm-host "$1")
        cat > "$src" <<'TERLAN'
import std.collections.List.
import std.core.{Error, Result}.
import std.db.Postgres.Pool.
module app.Main.
struct Row {id: Int, title: String}.
find(pool: Pool): Result[List[Row], Error] ->
    pool.sql[Row] { SELECT title, id FROM checklist }.
pub main(): Bool -> true.
TERLAN
        check_pin_rejection package.verifier "$project" --sql-verifier /bin/true
        check_pin_rejection sql.schema "$project" --sql-wasm-host "$1" --sql-schema "$schema" --sql-schema-sha256 "$(printf %064d 0)"
        env -i "$tools/Compile" --build --profile --std ../../std "${flags[@]}" "$work/verified.bin" "$project" > "$work/wasm.log" 2>&1 || {
            cat "$work/wasm.log" >&2
            exit 1
        }
        grep -E '^phase=sql queries=1 analysis_ns=[0-9]+$' "$work/wasm.log"
        env -i "$tools/RunImage" "$work/verified.bin" | grep -Fx 'main = true'
        sed -i 's/SELECT title/SELECT missing/' "$src"
        check_pin_rejection sql.verifier "$project" "${flags[@]}"
        sed -i 's/SELECT missing/SELECT title/;s/title: String/title: Int/' "$src"
        check_pin_rejection sql.codec "$project" "${flags[@]}"
        sed -i 's/title: Int/title: String/' "$src"
        # A clean status alone cannot prove which bytes the host executed.
        git -C "$repo" update-index --assume-unchanged sql-verifier-v1.wasm
        printf invalid > "$repo/sql-verifier-v1.wasm"
        check_pin_rejection package.verifier "$project" "${flags[@]}"
        grep -Fq 'pinned Git blob' "$work/pin.error"
        printf 'module app.Main. pub main(): Bool -> true.\n' > "$src"
        env -i "$tools/Compile" --package --std ../../std "${flags[@]}" "$project"
    fi
)
check_c_bindings() (
    set -eu
    local base="$work/c-bind" inputs=../programs/inputs/bindings
    local dest="$base/package" inner="$base/inner" status
    local manifest="$inputs/Counter.json" helper="$base/helper"
    mkdir "$base"
    env -i "$tools/Compile" bind c --manifest "$manifest" --out "$dest"
    local guest=("$tools/RunImage" --compiler-host "$tools/compiler.bin"
        --allow-create "$inner/src/counter/Api.terl" --allow-create "$inner/terlan.toml")
    status=0
    env -i "${guest[@]}" -- bind c --manifest "$manifest" --out "$inner" > "$base/denied" 2>&1 || status=$?
    test "$status" != 0 && test ! -e "$inner" || exit 1
    env -i "${guest[@]}" --allow-create "$inner/native/terlan-vm.catalog" -- bind c --manifest "$manifest" --out "$inner"
    diff -r "$dest" "$inner"
    cp "$inputs/CounterMethods.terl" "$base"
    sed 's/"destructor_symbol":"function.drop"/"destructor_symbol":"function.open"/' "$manifest" > "$base/bad.json"
    status=0
    env -i "$tools/Compile" bind c --manifest "$base/bad.json" --out "$base/rejected" > "$base/error" 2>&1 || status=$?
    test "$status" = 80 && test ! -e "$base/rejected" || exit 1
    grep -Fq 'Invalid native signature for counter.Api.' "$base/error"
    "${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror "$inputs/Counter.c" -o "$helper"
    cat > "$base/Main.terl" <<'TERLAN'
import counter.Api.
module app.Main.
pub main(): Int ->
    let count = Api.open();
    let answer = count.twice();
    count.dispose();
    answer.
TERLAN
    local flags=(--allow-native "$dest/native/terlan-vm.catalog" "$helper")
    local sources=("$base/Main.terl" "$dest/src")
    env -i "$tools/Compile" --run --std ../../std "${flags[@]}" "${sources[@]}" | grep -F 'main = 2'
    env -i "$tools/Compile" --build --std ../../std "$base/main.bin" "${sources[@]}"
    env -i "$tools/RunImage" "$base/main.bin" "${flags[@]}" | grep -Fx 'main = 2'
    env -i "$tools/Compile" --build --target linux-x86_64-host --native-runtime ../vm/src \
        --std ../../std "${flags[@]}" "$base/host" "${sources[@]}"
    env -i "$base/host" "${flags[@]}" -- | grep -Fx 2
)
check_cpp_bindings() (
    set -eu
    local base="$work/cpp-bind" status=0
    mkdir "$base"
    local manifest="../programs/inputs/bindings/Projection.json" dest="$base/package" helper="$base/helper"
    env -i "$tools/Compile" bind cpp --manifest "$manifest" --out "$dest"
    local inner="$base/inner"
    local guest=("$tools/RunImage" --compiler-host "$tools/compiler.bin"
        --allow-create "$inner/src/demo/Api.terl" --allow-create "$inner/src/demo/Types.terl"
        --allow-create "$inner/terlan.toml")
    if env -i "${guest[@]}" -- bind cpp --manifest "$manifest" --out "$inner" > "$base/no-grant" 2>&1; then exit 1; fi
    test ! -e "$inner"
    env -i "${guest[@]}" --allow-create "$inner/native/terlan-vm.catalog" -- bind cpp --manifest "$manifest" --out "$inner"
    diff -r "$dest" "$inner"
    grep -Fxq 'import demo.Types.{Point, Side}.' "$dest/src/demo/Api.terl"
    grep -Fxq '@compiler.native {demo.snap}' "$dest/src/demo/Api.terl"
    grep -Fxq 'pub const DemoRight = "demo_right".' "$dest/src/demo/Types.terl"
    local catalog="$dest/native/terlan-vm.catalog"
    grep -Fq 'Record[demo.Types.Point:x=Int,y=Float,ok=Bool]' "$catalog"
    local flags=(--allow-native "$catalog" "$helper")
    cat > "$base/Main.terl" <<'TERLAN'
import demo.Api.
import demo.Types.{DemoRight, point}.
module app.Main.
pub main(): Bool ->
    let answer = Api.snap(point(7, 1.5, true), DemoRight);
    answer.x == 8 and answer.y == 2.5 and not answer.ok.
TERLAN
    cat > "$helper" <<'SH'
#!/bin/sh
while read -r verb id op point side; do
    test "$verb $op $side" = "call ZGVtby5zbmFw a:ZGVtb19yaWdodA==" || exit 1
    test "$point" = "r:UG9pbnQ=:eA==:i:7,eQ==:f:1.5,b2s=:b:true" || exit 1
    read -r answer < "$0.response" || exit 1
    printf 'reply %s 1 ok_record %s\n' "$id" "$answer"
done
SH
    chmod +x "$helper"
    echo 'UG9pbnQ= eA==:i:8,eQ==:f:2.5,b2s=:b:false' > "$helper.response"
    local sources=("$base/Main.terl" "$dest/src")
    env -i "$tools/Compile" --run --std ../../std "${flags[@]}" "${sources[@]}" | grep -F 'main = true'
    env -i "$tools/Compile" --build --std ../../std "$base/main.bin" "${sources[@]}"
    env -i "$tools/RunImage" "$base/main.bin" "${flags[@]}" | grep -Fx 'main = true'
    env -i "$tools/Compile" --build --target linux-x86_64-host --native-runtime ../vm/src \
        --std ../../std "${flags[@]}" "$base/host" "${sources[@]}"
    env -i "$base/host" "${flags[@]}" -- | grep -Fx true
    local reply
    for reply in 'T3RoZXI= eA==:i:8,eQ==:f:2.5,b2s=:b:false' \
        'UG9pbnQ= eA==:i:8,eA==:f:2.5,b2s=:b:false' \
        'UG9pbnQ= eA==:i:8,eQ==:i:2,b2s=:b:false' \
        'UG9pbnQ= eA==:i:8,eQ==:f:2.5' \
        'UG9pbnQ= eA==:i:8,eQ==:f:2.5,b2s=:b:false,eA==:i:7'; do
        echo "$reply" > "$helper.response"
        status=0
        env -i "$tools/RunImage" "$base/main.bin" "${flags[@]}" > "$base/failure" 2>&1 || status=$?
        test "$status" != 0
        grep -Fq '[exec.native_reply]' "$base/failure"
        if env -i "$base/host" "${flags[@]}" -- > "$base/failure" 2>&1; then exit 1; fi
    done
    # Reject malformed declarations before publishing any file.
    for edit in 's/demo.Types.Point/demo.Types.Unknown/' 's/demo.Api/demo.\/Api/' \
        's/"value"/"dispose_handle"/' 's/"Float"/"Bytes"/' 's/"demo_right"/"demo_left"/'; do
        sed "$edit" "$manifest" > "$base/invalid"
        status=0
        env -i "$tools/Compile" bind cpp --manifest "$base/invalid" --out "$base/rejected" > "$base/failure" 2>&1 || status=$?
        test "$status" = 80 && test ! -e "$base/rejected" || exit 1
    done
    mkdir -p "$base/occupied/native"
    echo original > "$base/occupied/native/terlan-vm.catalog"
    status=0
    env -i "$tools/Compile" bind cpp --manifest "$manifest" --out "$base/occupied" > "$base/failure" 2>&1 || status=$?
    test "$status" = 80 && test ! -e "$base/occupied/src" && test ! -e "$base/occupied/terlan.toml" || exit 1
    grep -Fxq original "$base/occupied/native/terlan-vm.catalog"
)
check_adapter_package() (
    set -eu
    # An independent runtime checks all five scalar payload layouts in the
    # emitted executable. The package tests below use the full worker runtime.
    local echo_root=../programs/inputs/bindings/echo
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
        --native-runtime "$echo_root/bridge" --allow-native "$echo_root/demo.catalog" /unopened \
        "$work/echo-host" "$echo_root/demo/Api.terl"
    env -i "$work/echo-host" --allow-native "$echo_root/demo.catalog" /unopened -- | grep -Fx true
    local project="$work/adapter" provider="$work/adapter/provider" status=0
    mkdir -p "$project/src/app" "$provider/src/demo"
    cat > "$project/terlan.toml" <<'TOML'
[package]
name="app"
[build]
source_roots=["src"]
[dependencies]
demo={path="provider"}
TOML
    cat > "$provider/terlan.toml" <<'TOML'
[package]
name="demo"
compiler=">= 0.0.11"
links=["https://example.invalid"]
[build]
source_roots=["src"]
artifact="library"
[scripts]
check-adapter="scripts/Check.terls"
[native.rust]
crate="frames_native"
path="native/rust"
helper="boundary"
helper_env="DEMO_NATIVE_HELPER"
features=["real-frames"]
TOML
    cat > "$provider/src/demo/Api.terl" <<'TERLAN'
module demo.Api.
@compiler.native {demo.count}
pub count(input: Int): Int.
TERLAN
    cat > "$project/src/app/Main.terl" <<'TERLAN'
import demo.Api.count.
module app.Main.
pub main(): Bool -> count(7) == 42.
@test
pub checked_call(): Bool -> main().
TERLAN
    sed -i 's/>= 0.0.11/>= 999.0.0/' "$provider/terlan.toml"
    check_pin_rejection manifest.compiler "$project"
    sed -i 's/>= 999.0.0/>= 0.0.11/;s@native/rust@../other@' "$provider/terlan.toml"
    check_pin_rejection manifest.adapter "$project"
    sed -i 's@../other@native/rust@' "$provider/terlan.toml"
    local catalog="$work/demo.catalog" helper="$work/adapter-helper"
    cat > "$catalog" <<'CATALOG'
terlan.native.v1 demo
value demo.Api count function demo.count value Int Int
CATALOG
    cat > "$helper" <<'SH'
#!/bin/sh
set -eu
while read -r verb serial op arg; do
    test "$verb $op $arg" = "call ZGVtby5jb3VudA== i:7" || exit 1
    printf 'reply %s 1 ok_int 42\n' "$serial"
done
SH
    chmod +x "$helper"
    env -i "$tools/Compile" --build --std ../../std "$work/adapter.bin" "$project"
    env -i DEMO_NATIVE_HELPER="$helper" "$tools/RunImage" "$work/adapter.bin" > "$work/denied" 2>&1 || status=$?
    test "$status" != 0
    grep -Fq '[exec.native_access]' "$work/denied"
    env -i "$tools/RunImage" "$work/adapter.bin" --allow-native "$catalog" "$helper" | grep -Fx 'main = true'
    env -i "$tools/Compile" --run --std ../../std --allow-native "$catalog" "$helper" "$project" | grep -F 'main = true'
    local mode target
    for mode in build build-tests; do
        target=linux-x86_64-host
        if [[ $mode == build-tests ]]; then target=linux-x86_64-tests; fi
        status=0
        env -i "$tools/Compile" "--$mode" --target "$target" --std ../../std "$work/demo-host" "$project" > "$work/host.error" 2>&1 || status=$?
        cat "$work/host.error"
        test "$status" = 80 && test ! -e "$work/demo-host" || exit 1
        grep -Fq 'provider/src/demo/Api.terl:3:' "$work/host.error"
        grep -Fq '[native.unsupported] Cannot emit demo.Api count function demo.count value Int Int' "$work/host.error"
    done
    cat > "$provider/src/demo/Api.terl" <<'TERLAN'
import std.collections.List.
import std.core.Option.{Option}.
module demo.Api.
pub opaque type Frame.
@compiler.native {demo.make}
pub make(n: Int): Frame.
@compiler.native {demo.height}
pub (frame: Frame) height(): Int.
@compiler.native {demo.dispose}
pub (frame: Frame) dispose(): Unit.
@compiler.native {demo.echo}
pub echo(items: List[Int]): List[Int].
pub type Mode: Int =
    ZERO = 0 // Baseline code.
    | TWO = 2. // Non-contiguous code.
pub const On = "on".
pub opaque type Label = String.
pub trait Flag[T] { (v: T) same(): T -> v. }.
pub impl Flag for On {}.
pub impl Flag for Label {}.
@compiler.native {demo.pick}
pub pick(mode: Mode): Int.
@compiler.native {demo.kind}
pub kind[T: Flag](v: T): Int.
@compiler.native {demo.pair}
pub pair(): {Frame, Frame}.
@compiler.native {demo.maybe}
pub maybe(values: List[Option[Int]]): Option[Frame].
TERLAN
    cat > "$project/src/app/Main.terl" <<'TERLAN'
import demo.Api.{Mode, On, dispose, echo, height, kind, make, maybe, pair, pick}.
import std.core.Option.{None, Some}.
module app.Main.
pub main(): Bool ->
    let frame = make(2);
    let ok = frame.height() == 2;
    let _released = frame.dispose();
    ok.
TERLAN
    cat > "$catalog" <<'CATALOG'
terlan.native.v1 demo
own demo.Api make function demo.make value demo.Api.Frame Int
value demo.Api height method demo.height value Int demo.Api.Frame
release demo.Api dispose method demo.dispose value Unit demo.Api.Frame
value demo.Api echo function demo.echo value List[Int] List[Int]
value demo.Api pick function demo.pick value Int EnumInt[demo.Api.Mode:0,2]
value demo.Api kind function demo.kind value Int Choice[demo.Api.Flag:demo.Api.Label:on]
own demo.Api pair function demo.pair value Tuple[demo.Api.Frame,demo.Api.Frame]
own demo.Api maybe function demo.maybe value Option[demo.Api.Frame] List[Option[Int]]
CATALOG
    cat > "$helper" <<'SH'
#!/bin/sh
set -eu
while read -r verb serial op arg; do
    test "$verb" = call
    case "$op $arg" in
        "ZGVtby5lY2hv li:7,-2,9") reply="ok_ints 7,-2,9" ;;
        "ZGVtby5lY2hv li:") reply=ok_ints ;;
        "ZGVtby5waWNr i:2") reply="ok_int 2" ;;
        "ZGVtby5raW5k a:b24=") reply="ok_int 7" ;;
        "ZGVtby5wYWly ") reply="ok_tuple_handles ZGVtbw==:4:1:ZGVtby5BcGkuRnJhbWU=,ZGVtbw==:5:1:ZGVtby5BcGkuRnJhbWU=" ;;
        "ZGVtby5tYXliZQ== loi:n,v7") reply="ok_some_handle ZGVtbw== 6 1 ZGVtby5BcGkuRnJhbWU=" ;;
        "ZGVtby5tYXliZQ== loi:n") reply=ok_none ;;
        "ZGVtby5oZWlnaHQ= h:ZGVtbw==:"[456]":1:ZGVtby5BcGkuRnJhbWU=")
            id=${arg#h:ZGVtbw==:}
            reply="ok_int ${id%%:*}" ;;
        "ZGVtby5kaXNwb3Nl h:ZGVtbw==:"[456]":1:ZGVtby5BcGkuRnJhbWU=") reply=ok_unit ;;
        "ZGVtby5tYWtl i:"[123])
            reply="ok_handle ZGVtbw== ${arg#i:} 1 ZGVtby5BcGkuRnJhbWU=" ;;
        "ZGVtby5oZWlnaHQ= h:ZGVtbw==:2:1:ZGVtby5BcGkuRnJhbWU=") reply="ok_int 2" ;;
        "ZGVtby5kaXNwb3Nl h:ZGVtbw==:"[123]":1:ZGVtby5BcGkuRnJhbWU=")
            case "$arg" in
                *:1:1:*) while [ ! -e "$0.release" ]; do /bin/sleep 0.01; done ;;
                *:3:1:*) read -r extra && exit 1 || exit 0 ;;
            esac
            reply=ok_unit ;;
        *) exit 1 ;;
    esac
    printf 'reply %s 1 %s\n' "$serial" "$reply"
done
SH
    chmod +x "$helper"
    env -i "$tools/Compile" --build --std ../../std "$work/handles.bin" "$project"
    env -i "$tools/RunImage" "$work/handles.bin" --allow-native "$catalog" "$helper" | grep -Fx 'main = true'
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std "$work/session" \
        ../vm/src ../vm/scripts/CheckNativeSession.terls
    env -i "$work/session" "$work/handles.bin" "$catalog" "$helper"
    test -f "$helper.release"
    local vmroot="$PWD/../vm/src" host="$work/host-adapter"
    # Exercise the same package boundary in the app and each test runner.
    sed -i 's/^pub main(): Bool ->$/baseline(): Bool ->/' "$project/src/app/Main.terl"
    cat >> "$project/src/app/Main.terl" <<'TERLAN'
@test
pub checked_resources(): Bool -> main().
pub main(): Bool ->
    let {first, second} = pair();
    let left = first.height();
    let _first = first.dispose();
    let right = second.height();
    let _second = second.dispose();
    when {
        None <- maybe([None]);
        Some(third) <- maybe([None, Some(7)])
    } else { _ -> false };
    let last = third.height();
    let _third = third.dispose();
    left == 4 and right == 5 and last == 6 and kind(On) == 7 and pick(Mode.TWO) == 2
        and baseline() and echo([7, -2, 9]) == [7, -2, 9] and echo([]) == [].
TERLAN
    env -i "$tools/Compile" --test --std ../../std --allow-native "$catalog" "$helper" "$project" \
        | grep -F 'checked_resources = ok'
    env -i "$tools/Compile" --build-tests --std ../../std "$work/adapter-tests.bin" "$project"
    env -i "$tools/RunImage" "$work/adapter-tests.bin" --allow-native "$catalog" "$helper" \
        | grep -F 'checked_resources = ok'
    local options=(--std ../../std --native-runtime "$vmroot" --allow-native "$catalog" "$helper")
    env -i "$tools/Compile" --build --target linux-x86_64-host "${options[@]}" "$host" "$project"
    if grep -aFq "$helper" "$host"; then echo "Leaked package helper path" >&2; exit 1; fi
    env -i "$host" --allow-native "$catalog" "$helper" -- | grep -Fx true
    # Exit before any output and exit inside a reply are distinct failures.
    # Use the same application, package grant and OS pipe on every path.
    local broken="$work/broken-worker" failure path
    local -a probe
    env -i "$tools/Compile" --build --std ../../std "$work/boundary.bin" "$project"
    for failure in native_worker native_reply; do
        printf '#!/bin/sh\nread -r verb serial op arg || exit 1\n' > "$broken"
        if [[ $failure == native_reply ]]; then
            echo 'printf "reply %s 1 ok_" "$serial"' >> "$broken"
        fi
        chmod +x "$broken"
        for path in direct saved host; do
            case $path in
                direct) probe=("$tools/Compile" --run --std ../../std --allow-native "$catalog" "$broken" "$project") ;;
                saved) probe=("$tools/RunImage" "$work/boundary.bin" --allow-native "$catalog" "$broken") ;;
                host) probe=("$host" --allow-native "$catalog" "$broken" --) ;;
            esac
            status=0
            timeout 10s env -i "${probe[@]}" > "$work/$failure-$path.log" 2>&1 || status=$?
            if [[ $status != 80 ]] || ! grep -Fq "[exec.$failure]" "$work/$failure-$path.log"; then
                echo "$path expected $failure, exit=$status" >&2
                cat "$work/$failure-$path.log" >&2
                exit 1
            fi
        done
    done
    status=0
    env -i "$host" -- >"$work/missing-grant" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[exec.native_access]' "$work/missing-grant"
    sed 's/^release /value /' "$catalog" > "$work/swapped.catalog"
    status=0
    env -i "$host" --allow-native "$work/swapped.catalog" "$helper" -- >"$work/bad-mode" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[exec.native_access]' "$work/bad-mode"
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests "${options[@]}" "$work/host-tests" "$project"
    env -i "$work/host-tests" --allow-native "$catalog" "$helper" -- | grep -F ' checked_resources = ok'
    sed '/^release /d' "$catalog" > "$work/incomplete.catalog"
    status=0
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std --native-runtime "$vmroot" \
        --allow-native "$work/incomplete.catalog" "$helper" "$work/partial" "$project" >"$work/bad-link" 2>&1 || status=$?
    test "$status" = 80 && test ! -e "$work/partial" || exit 1
    grep -Fq 'demo/Api.terl:' "$work/bad-link"
    grep -Fq '[native.signature] No grant for demo.Api dispose method demo.dispose' "$work/bad-link"

    # The host and the runtime can come from different checkouts. Reject
    # skew before emitting code, including a wrong type at the same arity.
    local bad="$work/bad-runtime" bridge=vm/runtime/NativeHost.terl change symbol
    cp -R "$vmroot" "$bad"
    for change in missing arity parameter result; do
        case $change in
            missing)
                symbol=unpack_text
                sed 's/^pub unpack_text(/pub removed_unpack_text(/' "$vmroot/$bridge" > "$bad/$bridge" ;;
            arity)
                symbol=exchange
                sed '/^pub exchange(/,$d' "$vmroot/$bridge" > "$bad/$bridge"
                echo 'pub exchange(state: State, site: Bytes, args: List[RuntimeValue]): Answer -> Answer(state, 1, IntValue(0)).' >> "$bad/$bridge" ;;
            parameter)
                symbol=pack_atom
                sed 's/^pub pack_atom(.*/pub pack_atom(text: Int): RuntimeValue -> IntValue(text)./' "$vmroot/$bridge" > "$bad/$bridge" ;;
            result)
                symbol=unpack_column
                sed '/^pub unpack_column(/,/^$/c\pub unpack_column(value: RuntimeValue): Option[{Int, String}] -> None.' "$vmroot/$bridge" > "$bad/$bridge" ;;
        esac
        status=0
        env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std --native-runtime "$bad" \
            --allow-native "$catalog" "$helper" "$work/rejected-host" "$project" >"$work/rejected-$change" 2>&1 || status=$?
        test "$status" = 80 && test ! -e "$work/rejected-host" || exit 1
        grep -Fq '[native.runtime]' "$work/rejected-$change"
        grep -Fq "vm.runtime.NativeHost.$symbol" "$work/rejected-$change"
        if [[ $change != missing ]]; then
            grep -Fq 'NativeHost.terl:' "$work/rejected-$change"
        fi
    done
    grep -Fq 'List[vm.runtime.RuntimeValue.RuntimeValue], Int, Int)' "$work/rejected-arity"
    grep -Fq 'found vm.runtime.NativeHost.exchange/3' "$work/rejected-arity"

    cp ../programs/inputs/bindings/actors/Main.terl "$project/src/app/Main.terl"
    cat > "$helper" <<'SH'
#!/bin/bash
set -eu
frame=
generation=0
while read -r verb serial op arg; do
    test "$verb" = call
    case "$op $arg" in
        "ZGVtby5tYWtl i:2")
            test -z "$frame"
            frame=live
            reply="ok_handle ZGVtbw== 2 1 ZGVtby5BcGkuRnJhbWU=" ;;
        "ZGVtby5tYWtl i:3")
            test "$frame" = live
            reply="ok_handle ZGVtbw== 3 1 ZGVtby5BcGkuRnJhbWU=" ;;
        "ZGVtby5tYWtl i:5")
            # Ignore a cooperative stop. Neither closing the request pipe nor
            # sending TERM can unblock this independent, bounded read.
            test "$frame" = live
            trap '' TERM HUP
            exec 3<> "$0.gate"
            printf '%s\n' "$$" >> "$0.admitted"
            printf '%s\n' "$$" > "$0.busy"
            if ! read -rt 10 permit <&3; then echo expired >> "$0.late"; exit 1; fi
            test "$permit" = publish
            echo late >> "$0.late"
            reply="ok_handle ZGVtbw== 5 1 ZGVtby5BcGkuRnJhbWU=" ;;
        "ZGVtby5tYWtl i:4")
            test "$frame" = live
            while [ ! -s "$0.busy" ]; do /bin/sleep 0.01; done
            generation=$((generation + 1))
            reply="ok_handle ZGVtbw== 4 $generation ZGVtby5BcGkuRnJhbWU=" ;;
        "ZGVtby5kaXNwb3Nl h:ZGVtbw==:4:$generation:ZGVtby5BcGkuRnJhbWU=")
            read -r retired < "$0.busy"
            : > "$0.busy"
            alive=0
            if kill -0 "$retired" 2>/dev/null; then alive=1; fi
            exec 3<> "$0.gate"
            printf 'publish\n' >&3
            exec 3>&-
            test "$alive" = 0
            echo stopped >> "$0.stopped"
            reply=ok_unit ;;
        "ZGVtby5kaXNwb3Nl h:ZGVtbw==:3:1:ZGVtby5BcGkuRnJhbWU=")
            printf '%s\n' "$$" > "$0.pid"
            read -r extra && exit 1 || exit 0 ;;
        "ZGVtby5tYWtl i:1")
            test "$frame" = live
            while [ ! -s "$0.pid" ]; do /bin/sleep 0.01; done
            reply="ok_handle ZGVtbw== 1 1 ZGVtby5BcGkuRnJhbWU=" ;;
        "ZGVtby5oZWlnaHQ= h:ZGVtbw==:2:1:ZGVtby5BcGkuRnJhbWU=")
            test "$frame" = live
            read -r retired < "$0.pid"
            if kill -0 "$retired" 2>/dev/null; then exit 1; fi
            reply="ok_int 2" ;;
        "ZGVtby5kaXNwb3Nl h:ZGVtbw==:"[12]":1:ZGVtby5BcGkuRnJhbWU=")
            reply=ok_unit ;;
        *) exit 1 ;;
    esac
    printf 'reply %s 1 %s\n' "$serial" "$reply"
done
SH
    mkfifo "$helper.gate"
    # Prove the same blocked call can publish when its permit arrives.
    # A worker that never reached the I/O would be a false positive.
    (
        printf 'call 1 ZGVtby5tYWtl i:2\ncall 2 ZGVtby5tYWtl i:5\n' | "$helper" > "$work/accepted"
    ) &
    local control=$!
    timeout 5s bash -c 'while [[ ! -s "$1.busy" ]]; do sleep 0.01; done' _ "$helper"
    timeout 5s bash -c 'printf "publish\n" > "$1.gate"' _ "$helper"
    wait "$control"
    grep -Fxq 'reply 2 1 ok_handle ZGVtbw== 5 1 ZGVtby5BcGkuRnJhbWU=' "$work/accepted"
    printf 'late\n' | cmp - "$helper.late"
    rm -- "$helper.late"
    local grant=(--allow-native "$catalog" "$helper")
    local runner=() label
    for label in host tests direct saved direct-pool saved-pool; do
        : > "$helper.pid"
        : > "$helper.busy"
        : > "$helper.admitted"
        : > "$helper.stopped"
        case $label in
            host)
                env -i "$tools/Compile" --build --target linux-x86_64-host "${options[@]}" "$work/actor-host" "$project"
                runner=("$work/actor-host" "${grant[@]}" --) ;;
            tests)
                env -i "$tools/Compile" --build-tests --target linux-x86_64-tests "${options[@]}" "$work/actor-tests" "$project"
                runner=("$work/actor-tests" "${grant[@]}" --) ;;
            direct) runner=("$tools/Compile" --test --std ../../std "${grant[@]}" "$project") ;;
            saved)
                env -i "$tools/Compile" --build-tests --std ../../std "$work/actor-tests.bin" "$project"
                runner=("$tools/RunImage" "$work/actor-tests.bin" "${grant[@]}") ;;
            direct-pool)
                runner=("$tools/Compile" --test --profile --schedulers 3 --std ../../std "${grant[@]}" "$project") ;;
            saved-pool)
                runner=("$tools/RunImage" "$work/actor-tests.bin" --profile --schedulers 3 "${grant[@]}") ;;
        esac
        timeout 20s env -i "${runner[@]}" 2>&1 | tee "$work/actor-$label.log"
        test -s "$helper.pid"
        test "$(wc -l < "$helper.admitted")" = 2
        test ! -s "$helper.busy"
        printf 'stopped\nstopped\n' | cmp - "$helper.stopped"
        test ! -e "$helper.late"
        if [[ $label == host ]]; then
            grep -Fxq true "$work/actor-$label.log"
        else
            grep -Eq '(^| )actor_sessions = ok$' "$work/actor-$label.log"
        fi
        if [[ $label == *-pool ]]; then
            grep -Eq '^resumes=.* owner_switches=[1-9][0-9]* transferred_actors=[1-9][0-9]* rejected_transfers=0$' "$work/actor-$label.log"
        fi
    done
)
check_package_selection() (
    local graph="$work/selection" status
    mkdir -p "$graph/app/src/measure" "$graph/base/src/measure" "$graph/app/tests"
    printf "[package]\nname='base'\nnamespace='measure'\n[build]\nsource_roots=['src']\n" > "$graph/base/terlan.toml"
    printf "[package]\nname='app'\nnamespace='measure'\n[build]\nsource_roots=['src']\n[dependencies]\nbase={path='../base'}\n" > "$graph/app/terlan.toml"
    echo 'module measure.Base. pub size():Int -> 7. @test pub unrelated_dependency():Bool -> false.' > "$graph/base/src/measure/Base.terl"
    echo 'import measure.Base. module measure.Length. pub size():Int -> Base.size(). @test pub unrelated_source():Bool -> false.' > "$graph/app/src/measure/Length.terl"
    echo 'module checks.Constants. pub expected():Int -> 7.' > "$graph/app/tests/Constants.terl"
    echo 'import measure.Length. import checks.Constants. module checks.Chosen. @test pub selected():Bool -> Length.size() == Constants.expected().' > "$graph/app/tests/Chosen.terl"
    echo 'module checks.Other. @test pub unrelated_test():Bool -> false.' > "$graph/app/tests/Other.terl"
    local selection=("$graph/app/terlan.toml" tests/Chosen.terl tests/Constants.terl)
    env -i "$tools/Compile" --test --std ../../std "${selection[@]}" > "$graph/direct" || { cat "$graph/direct"; exit 1; }
    grep -q '^executed=1 failed=0 ' "$graph/direct"
    grep -Fq 'Chosen.terl selected = ok' "$graph/direct"
    env -i "$tools/Compile" --build-tests --std ../../std "$graph/tests.bin" "${selection[@]}"
    env -i "$tools/RunImage" "$graph/tests.bin" > "$graph/saved"
    grep -Fxq 'selected = ok' "$graph/saved"
    grep -q '^executed=1 failed=0 ' "$graph/saved"
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --std ../../std "$graph/suite" "${selection[@]}"
    env -i "$tools/RunImage" --emit-tests "$graph/tests.bin" "$graph/replay"
    cmp "$graph/suite" "$graph/replay"
    env -i "$graph/suite" > "$graph/native"
    grep -Eq '^[0-9]+ selected = ok$' "$graph/native"
    test "$(wc -l < "$graph/native")" = 1
    status=0
    env -i "$tools/Compile" --build-tests --std ../../std "$graph/invalid" "$graph/app/terlan.toml" tests/../src/measure/Length.terl > "$graph/error" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[manifest.unsupported]' "$graph/error"
    test ! -e "$graph/invalid"
)

check_package_namespaces() {
    # Two distinct packages can contribute different modules to one namespace.
    # Their shared dependency must be visited once, with its tests excluded.
    local graph="$work/packages" name status
    for name in app base width height; do
        mkdir -p "$graph/$name/src/measure"
        printf "[package]\nname='%s'\nnamespace='measure'\n[build]\nsource_roots=['src']\n" "$name" \
            > "$graph/$name/terlan.toml"
    done
    printf "[dependencies]\nwidth={path='../width'}\nheight={path='../height'}\n" >> "$graph/app/terlan.toml"
    for name in width height; do
        printf "[dependencies]\nbase={path='../base'}\n" >> "$graph/$name/terlan.toml"
    done
    printf 'module measure.Base. pub fn_base(): Int -> 2. @test pub excluded(): Bool -> false.\n' \
        > "$graph/base/src/measure/Base.terl"
    printf 'import measure.Base. module measure.Width. pub value(): Int -> Base.fn_base() + 1.\n' \
        > "$graph/width/src/measure/Width.terl"
    printf 'import measure.Base. module measure.Height. pub value(): Int -> Base.fn_base() + 3.\n' \
        > "$graph/height/src/measure/Height.terl"
    printf 'import measure.{Width, Height}. module measure.Main. @test pub area(): Bool -> Width.value() * Height.value() == 15.\n' \
        > "$graph/app/src/measure/Main.terl"
    env -i "$tools/Compile" --build-tests --std ../../std "$work/joined.bin" "$graph/app"
    env -i "$tools/RunImage" "$work/joined.bin" > "$work/joined.out"
    grep -Fxq 'area = ok' "$work/joined.out"
    grep -q '^executed=1 failed=0 ' "$work/joined.out"

    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
        "$work/project-roots" src ../vm/src tests/ProjectRoots.terls
    mkdir -p "$graph/invalid/src/measure"
    cp "$graph/base/terlan.toml" "$graph/invalid/"
    printf 'module outside.Base.\n' > "$graph/invalid/src/measure/Base.terl"
    env -i "$work/project-roots" "$graph/app" "$work/joined.bin" "$graph/invalid"

    cp "$graph/width/src/measure/Width.terl" "$graph/height/src/measure/"
    status=0
    env -i "$tools/Compile" --build-tests --std ../../std "$work/conflict.bin" "$graph/app" \
        2> "$work/conflict" || status=$?
    test "$status" = 80
    grep -Fq '[module.conflict]' "$work/conflict"
    test ! -e "$work/conflict.bin"
    rm "$graph/height/src/measure/Width.terl"
    cp "$graph/width/terlan.toml" "$graph/height/terlan.toml"
    status=0
    env -i "$tools/Compile" --build-tests --std ../../std "$work/conflict.bin" "$graph/app" \
        2> "$work/conflict" || status=$?
    test "$status" = 80
    grep -Fq '[package.conflict]' "$work/conflict"
    test ! -e "$work/conflict.bin"
}
check_build_rejection() {
    local expected=$1 status=0
    printf '%s\nmodule demo.Negative.\n%s\n' "$2" "$3" > "$work/Negative.terl"
    env -i "$tools/Compile" --build --std ../../std "$work/rejected.bin" "$work/Negative.terl" "${@:4}" \
        > "$work/rejected" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq "[$expected]" "$work/rejected"
    test ! -e "$work/rejected.bin"
}
check_clause_inference() {
    local imports='import std.core.Result.{Err, Ok}.'
    local clauses='take(Ok(value), _) -> value;
        take(Err(_), fallback) -> fallback.'
    # Ignoring the error payload cannot hide a disagreement on the success type.
    check_build_rejection lower.type "$imports" "$clauses
        pub main(): Bool -> take(Ok(3), false)."
    check_build_rejection lower.type "$imports" "$clauses
        pub main(): Bool -> take(Err(1), 7)."
    check_build_rejection lower.generic '' 'hold[T, E](x: T): T -> x.
        pub main(): Bool -> hold(true).'
}
check_record_receivers() {
    cat > "$work/Receivers.terl" <<'TERLAN'
module demo.Receivers.
pub type Config = {url: String}.
pub opaque type Hidden = {url: String}.
pub (config: Config) connect(): Bool -> true.
pub (hidden: Hidden) inspect(): Bool -> true.
TERLAN
    local imports='import demo.Receivers.'
    check_build_rejection lower.call "$imports" 'pub main(): Bool -> Receivers.connect({url: 1}).' "$work/Receivers.terl"
    check_build_rejection lower.call "$imports" 'pub main(): Bool -> Receivers.connect({name: "x"}).' "$work/Receivers.terl"
    check_build_rejection lower.call "$imports" 'pub main(): Bool -> Receivers.inspect({url: "x"}).' "$work/Receivers.terl"
    local argument
    for argument in 'true' '' '1, 2'; do
        check_build_rejection lower.type '' "struct Net {value: (Int) -> Int}.
            pub main(): Int -> let net = Net((x) -> x + 1); net.value($argument)."
    done
}
check_console_input() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    mkdir "$work/console"
    cd "$work/console"
    cat > Input.terl <<'TERLAN'
import std.core.Option.{None, Some}.
import std.core.Result.{Err, Ok}.
import std.io.Console.

module demo.Input.

const Limit = "console.line_limit".
const Invalid = "console.invalid_limit".
const Encoding = "console.invalid_utf8".
const Io = "console.io".

pub main(): Int ->
    when {
        Err(zero) <- Console.read_line(0);
        Err(large) <- Console.read_line(1_048_577);
        true <- zero.code == Invalid and large.code == Invalid
    } else { _ -> 0 };
    case Console.read_line(2) {
        Ok(None) -> 1;
        Ok(Some("??")) -> when {
            Ok(Some("D4")) <- Console.read_line(2);
            Ok(Some("")) <- Console.read_line(1);
            Ok(Some("λ")) <- Console.read_line(2);
            Ok(Some("a\r")) <- Console.read_line(2);
            Ok(None) <- Console.read_line(1_048_576)
        } else { _ -> 0 };
        2;
        Err(reason) where reason.code == Limit -> 3;
        Err(reason) where reason.code == Encoding -> 4;
        Err(reason) where reason.code == Io -> 5;
        _ -> 0
    }.
TERLAN
    env -i "$tools/Compile" --build --std "$standard" input.bin Input.terl
    env -i "$tools/RunImage" --emit-host input.bin input
    verify_line() {
        local expected=$1 file=$2
        env -i "$tools/Compile" --run --std "$standard" Input.terl < "$file" | grep -Fx "Input.terl main = $expected"
        env -i "$tools/RunImage" input.bin < "$file" | grep -Fx "main = $expected"
        env -i ./input < "$file" | grep -Fx "$expected"
    }
    verify_line 1 /dev/null
    printf '??\nD4\r\n\nλ\na\r' > lines
    verify_line 2 lines
    printf 'λx\n' > lines
    verify_line 3 lines
    printf 'ab\r' > lines
    verify_line 3 lines
    printf '\377\n' > lines
    verify_line 4 lines
    verify_line 5 .
)
check_sql_rejections() {
    local rows='import std.core.Result.{Ok}.
        import std.db.Postgres.{Row, decode_row}.
        import std.vm.Process.{ActorMessage}.'
    check_build_rejection lower.call "$rows" 'pub main(): Bool -> let row = Row(1); true.'
    check_build_rejection lower.generic "$rows" 'send[T: ActorMessage](value: T): T -> value.message().
        pub main(): Bool -> when { Ok(row) <- decode_row([]) } else { _ -> false }; let sent = send(row); true.'
    local sessions='import std.core.Result.{Ok}.
        import std.db.Postgres.{Config, Connection, Pool, connect}.
        import std.vm.Process.{ActorMessage}.'
    check_build_rejection lower.generic "$sessions" 'send[T: ActorMessage](value: T): T -> value.message().
        pub main(): Bool -> when { Ok(pool) <- connect(Config("postgres://local")) } else { _ -> false }; let sent = send(pool); true.'
    check_build_rejection lower.generic "$sessions" 'send[T: ActorMessage](value: T): T -> value.message().
        pub main(): Bool -> when { Ok(pool) <- connect(Config("postgres://local")) } else { _ -> false };
            pool.transaction((tx: Connection) -> Ok(send(tx))).is_ok().'
    local api='struct Db {session: Int}.
        struct Row {id: Int}.
        (db: Db) sql[T](text: String, ...args: Int): Bool -> true.'
    local imports='import std.collections.List.'
    check_build_rejection lower.generic "$imports" 'struct Cursor[T] {row: T}.
        (cursor: Cursor[T]) sql(statement: String, ...values: Int): T -> cursor.row.
        pub main(): Int -> Cursor(1).sql[String] {select 1}.'
    check_build_rejection sql.receiver "$imports" "$api"' pub main(): Bool -> sql[Row] {select 1}.'
    check_build_rejection sql.boundary "$imports" "$api"' pub main(): Bool -> Db(1).sql[Row] {select ${1}2}.'
    check_build_rejection sql.boundary "$imports" "$api"' pub main(): Bool -> Db(1).sql[Row] {select code${1}}.'
    check_build_rejection sql.positional "$imports" "$api"' pub main(): Bool -> Db(1).sql[Row] {select ${1}, $1}.'
    check_build_rejection lower.type "$imports" "$api"' pub main(): Bool -> Db(1).sql[Row] {select ${false}}.'
    check_build_rejection effect.pure "$imports" "$api"' @pure pub main(): Bool -> Db(1).sql[Row] {select 1}.'
}
check_sql_provider() {
    local verifier="$work/sql-provider" status=0
    # Test the offline process contract without a database or package checkout.
    cat > "$verifier" <<'SH'
#!/bin/sh
set -eu
test "$#" = 1 && test "$1" = --analyze || exit 1
request=$(/bin/cat)
case "$request" in
    *'"sql":"SELECT id FROM items WHERE id = $1 FOR UPDATE"'*) ;;
    *) exit 2 ;;
esac
case "$request" in
    *'"parameters":["Int"]'*) ;;
    *) exit 3 ;;
esac
printf '%s\n' '{"query_kind":"select","transaction_requirement":"active_transaction_required","cardinality":"many_rows","projection_fields":["id"],"schema_projection":null}'
SH
    chmod +x "$verifier"
    cat > "$work/Sql.terl" <<'TERLAN'
import std.collections.List.
import std.core.{Error, Result}.
import std.db.Postgres.{Connection, Pool}.
module app.Sql.
struct Item {id: Int}.
pub find(tx: Connection, key: Int): Result[List[Item], Error] ->
    tx.sql[Item] { SELECT id FROM items WHERE id = ${key} FOR UPDATE }.
pub main(): Bool -> true.
TERLAN
    env -i "$tools/Compile" --package --profile --sql-verifier "$verifier" --std ../../std \
        "$work/Sql.terl" > "$work/sql-analysis" 2>&1
    grep -Eq '^phase=sql queries=1 analysis_ns=[0-9]+$' "$work/sql-analysis"
    # Check even unreachable declarations before publishing any output.
    sed -i 's/tx: Connection/tx: Pool/' "$work/Sql.terl"
    env -i "$tools/Compile" --build --sql-verifier "$verifier" --std ../../std \
        "$work/wrong-sql.bin" "$work/Sql.terl" > "$work/sql-error" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[sql.transaction]' "$work/sql-error"
    test ! -e "$work/wrong-sql.bin"
}
check_json_rejections() {
    local imports='import std.collections.Map.
        import std.core.Option.{Some}.
        import std.data.Json.'
    local input
    for input in 'Map[Int, String]()' 'Map({true, "x"})' '[Map({1, true})]' \
        'Map({"key", Some(1)})' 'Map({"key", Private()})' 'Map({"child", Child()})'; do
        check_build_rejection lower.generic "$imports" "
            struct Private {#secret: String = \"hidden\"}.
            struct Child includes Private {id: Int = 0}.
            pub main(): Bool -> Json.encode($input).is_null()."
    done
}
check_transfer_rejections() {
    # Preserve the generic diagnostic code and report a concrete layout
    # failure for direct requests and specializations of hidden arguments.
    local layout='[lower.generic] Cannot derive a persistent state layout.'
    check_build_rejection lower.generic 'import std.vm.Supervisor.' '
        pub main(): Bool ->
            let bad = Supervisor.persistent_schema[{callback: () -> Int}]("Item", 1);
            true.'
    grep -Fq "$layout" "$work/rejected"
    check_build_rejection lower.generic 'import std.vm.Supervisor.' '
        schema[T](value: T): Supervisor.PersistentSchema[T] ->
            Supervisor.persistent_schema[T]("Item", 1).
        pub main(): Bool -> let bad = schema[() -> Int](() -> 1); true.'
    grep -Fq "$layout" "$work/rejected"
    check_build_rejection lower.type 'import std.vm.Process.' '
        pub main(): Bool -> Process.current[Int]().set_capacity(true).'
    check_build_rejection lower.type 'import std.vm.{Message, Process}.' '
        pub main(): Bool -> Process.alias[Int]().send(Message.wrap[Bool](true)).'
    check_build_rejection constructor.private 'import std.vm.Process.' '
        pub main(): Bool -> Process.Alias[Int](Process.current[Int](), 1).revoke().'
    check_build_rejection import.private 'import std.vm.Process.' '
        pub main(): Bool -> Process.open_reference[Int](Process.current[Int]()) == 1.'
    check_build_rejection lower.type 'import std.vm.Process.' '
        take(level: Process.SchedulingClass): Unit -> level.schedule().
        pub main(): Bool -> let _turn = take(1); true.'
    check_build_rejection constructor.private 'import std.vm.Process.' '
        pub main(): Bool -> Process.SchedulingClass(9) == Process.priority().'
    check_build_rejection lower.type 'import std.vm.Process.' '
        pub main(): Bool -> Process.priority().#level == 1.'
    check_build_rejection lower.type 'import std.vm.Process.' '
        pub main(): Bool ->
            let normal = Process.normal();
            let invalid = normal {#level: 4};
            normal == invalid.'
    check_build_rejection import.private 'import std.vm.Process.' '
        pub main(): Bool -> let _turn = Process.schedule_level(1); true.'
    # Private fields alone must never turn a local capability into
    # serializable data, even if its concrete representation is numeric.
    local capability
    for capability in SchedulingClass 'ResourceKind[Int]' 'Resource[Int]'; do
        check_build_rejection lower.generic 'import std.vm.{Process, Supervisor}.' "
            pub main(): Supervisor.PersistentSchema[Process.$capability] ->
                Supervisor.persistent_schema[Process.$capability](\"Item\", 1)."
        grep -Fq "$layout" "$work/rejected"
    done
    check_build_rejection import.private 'import std.vm.Process.' '
        pub main(): Bool -> Process.revoke_reference[Int](Process.current[Int](), 1).'
    check_build_rejection lower.type 'import std.vm.Process. import std.vm.Process.{Resource}.' '
        take(resource: Resource[String]): Bool -> resource.release().
        pub main(): Bool -> take(Process.resource_kind[Int](1).acquire()).'
    check_build_rejection lower.type 'import std.vm.Process.{ResourceKind}.' '
        take(kind: ResourceKind[Int]): Bool -> kind.acquire().release().
        pub main(): Bool -> take(1).'
    check_build_rejection lower.type 'import std.vm.Process.{Resource}.' '
        take(resource: Resource[Int]): Bool -> resource.release().
        pub main(): Bool -> take(1).'
    check_build_rejection constructor.private 'import std.vm.Process. import std.vm.Process.{ResourceKind}.' '
        pub main(): Bool ->
            let owner = Process.current[ResourceKind[Int]]();
            Process.Resource[Int](Process.resource_kind[Int](1), owner, 1).release().'
    check_build_rejection lower.type 'import std.vm.Process.' '
        pub main(): Bool -> Process.resource_kind[Int](7).acquire().#reference == 1.'
    check_build_rejection lower.type 'import std.vm.Process.' '
        pub main(): Bool ->
            let lease = Process.resource_kind[Int](7).acquire();
            let fake = lease {#reference: 9};
            fake.release().'
    check_build_rejection lower.type 'import std.vm.Process.' '
        pub main(): Bool ->
            let lease = Process.resource_kind[Int](7).acquire();
            lease.#reference = 7;
            lease.release().'
    check_build_rejection lower.generic 'import std.core.Task. import std.vm.{Message, Process}.' '
        pub main(): Bool ->
            let recipient = Process.current[Message[Task[Int]]]();
            let local = Message.wrap[Task[Int]](Task.deferred(() -> 1));
            _ <- recipient.send(Message.wrap[Message[Task[Int]]](local));
            true.'
    if grep -Fq "$layout" "$work/rejected"; then return 1; fi
    local imports='import std.collections.List.
        import std.core.Option.{None, Option}.
        import std.vm.Cluster.{SendAcrossNode}.
        import std.vm.PersistentActor.{Persistable}.
        import std.vm.Process.
        import std.vm.Process.{ActorMessage, Monitor, Process}.'
    local store='store[T: Persistable](value: T): T -> value.persist().'
    # Validate the concrete session call even when the forbidden payload
    # branch is absent. An actor-owned profile is never portable.
    check_build_rejection lower.generic 'import std.core.Option.{None, Option}.
        import std.vm.Cluster.{Profile, profile}.' '
        struct Packet {origin: Option[Profile]}.
        pub main(): Bool ->
            let a = profile("app", "one", "a", "cart", "1", "items");
            let b = profile("app", "two", "b", "cart", "1", "items");
            let sent = a.open(b, 512).send("items", Packet(None));
            sent.frame.message_id() == 1.'
    check_build_rejection lower.generic "$imports" "struct Saved {reply: Option[Process.Alias[Int]]}. $store
        pub main(): Bool -> let saved = store(Saved(None)); true."
    check_build_rejection lower.generic "$imports" 'struct Address {reply: Process.Alias[Int]}.
        impl SendAcrossNode for Address { (a: Address) transfer(): Address -> a. }.
        send[T: SendAcrossNode](value: T): T -> value.transfer().
        pub main(): Bool -> let sent = send(Address(Process.alias[Int]())); true.'
    check_build_rejection lower.generic "$imports" 'struct Ticket {lease: Process.Resource[Int]}.
        impl SendAcrossNode for Ticket { (ticket: Ticket) transfer(): Ticket -> ticket. }.
        send[T: SendAcrossNode](value: T): T -> value.transfer().
        pub main(): Bool -> let sent = send(Ticket(Process.resource_kind[Int](7).acquire())); true.'
    local override='impl Persistable for Packet { (packet: Packet) persist(): Packet -> packet. }.'
    # Never infer evidence from a particular value or trust an identity validator.
    local body
    for body in '' "$override"; do
        check_build_rejection lower.generic "$imports" "struct Packet {value: List[Process[Int]]}. $body $store
            pub main(): Bool -> let saved = store(Packet([])); true."
        check_build_rejection lower.generic "$imports" "struct Packet {value: (Int) -> Int}. $body $store
            pub main(): Bool -> let saved = store(Packet((x: Int) -> x)); true."
        check_build_rejection lower.generic "$imports" "struct Packet {value: Option[Monitor[Int]]}. $body $store
            pub main(): Bool -> let saved = store(Packet(None)); true."
        check_build_rejection lower.generic "$imports" "struct Packet {value: Option[Process.Resource[Int]]}. $body $store
            pub main(): Bool -> let saved = store(Packet(None)); true."
    done
    check_build_rejection lower.generic "$imports" "$store
        struct Packet {value: Int}.
        impl Persistable for Packet { (packet: Packet) persist(): Int -> packet.value. }.
        pub main(): Bool -> let saved = store(Packet(42)); true."
    check_build_rejection lower.generic "$imports" "$store
        struct Envelope[T] {value: Option[T]}.
        pub main(): Bool -> let saved = store(Envelope[Process[Int]](None)); true."
    check_build_rejection lower.generic "$imports" "$store
        type Alias = Process[Int].
        struct Base {hidden: List[Alias]}.
        struct Packet includes Base {value: Int}. $override
        pub main(): Bool -> let saved = store(Packet {value: 42, hidden: []}); true."
    check_build_rejection lower.generic "$imports" "$store
        struct Packet {next: List[Packet], #hidden: List[Process[Int]]}. $override
        pub main(): Bool -> let saved = store(Packet {next: [], #hidden: []}); true."
    # A wrapper cannot hide an unsupported payload, even behind an
    # empty collection or a user-provided persistence validator.
    local backing
    for backing in 'Supervisor.Persistence[Int]' 'Process[Int]' 'Monitor[Int]' 'Task[Int]' 'Message[Int]' '() -> Int' 'List[Process[Int]]'; do
        check_build_rejection lower.generic "$imports import std.core.Task. import std.vm.{Message, Supervisor}." "$store
            opaque type Secret = $backing.
            struct Packet {value: List[Secret]}. $override
            pub main(): Bool -> let saved = store(Packet([])); true."
        check_build_rejection lower.generic "$imports import std.core.Task. import std.vm.{Message, Supervisor}." "
            opaque type Secret = $backing.
            struct Packet {value: List[Secret]}.
            pub main(): Supervisor.PersistentSchema[Packet] -> Supervisor.persistent_schema[Packet](\"Item\", 1)."
        grep -Fq "$layout" "$work/rejected"
    done
    check_build_rejection lower.generic "$imports" 'struct Address {reply: Process[Int]}.
        impl SendAcrossNode for Address { (a: Address) transfer(): Address -> a. }.
        send[T: SendAcrossNode](value: T): T -> value.transfer().
        pub main(): Bool -> let sent = send(Address(Process.current[Int]())); true.'
    check_build_rejection lower.generic "$imports" 'struct Callback {run: (Int) -> Int}.
        send[T: ActorMessage](value: T): T -> value.message().
        pub main(): Bool -> let sent = send(Callback((x: Int) -> x)); true.'
    check_build_rejection lower.generic '' 'trait Persistable[T] { (value: T) persist(): T -> value. }.
        struct Packet {value: Int}.
        store[T: Persistable](value: T): T -> value.persist().
        pub main(): Bool -> store(Packet(42)).value == 42.'
}
check_callback_rejections() {
    # Scope and key precede the nine payloads. The tuple is one input.
    local last
    for last in 'Column[Stock, Int](9)' 'Column[Other, Int](9)' '' 'column(Arguments(9,10))'; do
        local field='first'
        if test -n "$last"; then field="first.group($last)"; fi
        check_build_rejection lower.type 'import std.core.Functional.Arguments.' "
            struct Stock. struct Other.
            struct Column[B,T] {value:T}.
            (left:Column[B,T]) group[U](right:Column[B,U]):Column[B,Arguments[T,U]] ->
                Column[B,Arguments[T,U]](Arguments(left.value,right.value)).
            struct Row {scope:String,key:Int,a:Int,b:Int,c:Int,d:Int,e:Int,f:Int,g:Int,h:{Int,Bool},i:String,revision:Int}.
            (s:Stock) row[T](fields:Column[Stock,T],make:(String,Int,T,Int)->Row):Row ->
                make(\"west\",7,fields.value,10).
            pub main(): Row ->
                let four = Arguments(Arguments(1,2),Arguments(3,4));
                let rest = Arguments(Arguments(5,6),Arguments(7,{8,true}));
                let first = column(Arguments(four,rest));
                Stock().row($field, Row).
            column[T](x:T):Column[Stock,T] -> Column[Stock,T](x)."
        if test "$last" = 'Column[Stock, Int](9)'; then
            grep -Fq 'at constructor argument 11 ' "$work/rejected"
            if grep -Fq 'Arguments[' "$work/rejected"; then return 1; fi
        fi
    done
    # A same-named method alone does not establish a trait. An explicit
    # implementation must still provide a compatible result.
    local body
    for body in '(x: Other) to_string(): String -> "no".' \
        'impl Show for Other { (x: Other) to_string(): Int -> x.i. }.'; do
        check_build_rejection lower.generic 'import std.core.String.{Show}.' "
            struct Other {i: Int}.
            $body
            render(x: Show): String -> x.to_string().
            apply[T](v: T, f: (T) -> String): String -> f(v).
            pub main(): String -> apply(Other(7), render)."
    done
}
# Exercise the exact wire limits in separate launches. A full record needs
# an explicit guest budget above the default, even for one 16 MiB snapshot.
check_store_limits() (
    local dir="$work/store" i size action expected before
    mkdir "$dir"
    env -i "$tools/Compile" --build --std ../../std "$dir/guest.bin" ../programs/inputs/store/Boundary.terl
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std "$dir/Launch" ../vm/src ../vm/scripts/StoreLimits.terls
    cd "$dir"
    check_action() {
        timeout 20s env -i ./Launch guest.bin "$1"
    }
    truncate -s 16777217 payload
    check_action too_large
    test ! -e journal
    i=0
    for action in checkpoint second third fourth; do
        i=$((i + 1))
        size=16777216
        # Header, snapshot and three record frames plus the hex digest take 110 bytes.
        if test "$i" = 4; then size=$((size - 110)); fi
        truncate -s "$size" payload
        printf "\\00$i" | dd of=payload conv=notrunc status=none
        printf '\377' | dd of=payload bs=1 seek=$((size - 1)) conv=notrunc status=none
        check_action "$action"
    done
    test "$(stat -c%s journal)" = 67108864
    expected=$(head -c -64 journal | sha256sum)
    test "$(tail -c 64 journal)" = "${expected%% *}"
    before=$(sha256sum journal)
    for action in restore low_fuel low_memory overflow; do check_action "$action"; done
    test "$(sha256sum journal)" = "$before"
    truncate -s 67108865 journal
    check_action oversize
    test "$(stat -c%s journal)" = 67108865
    rm -- journal payload guest.bin Launch
)
# A saved image and the source compiler must select the same native
# operations and preserve every entry across emission.
check_native_replay() {
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --list --std ../../std \
        "$work/suite" "$@" > "$work/discovery"
    env -i "$tools/RunImage" --emit-tests "$work/scheduled.bin" "$work/replay"
    cmp "$work/suite" "$work/replay"
    check_suite
    awk '/ = ok$/ {print $(NF-2)}' "$work/saved" | sort | cmp - "$work/passed"
    rm -- "$work/suite" "$work/replay"
}

# Pass only the store grants to native test launches. Each image must
# produce the same bytes from source and replay, and the two VM runs
# must agree on per-test charges.
check_native_persistence() (
    local tools="$PWD/$tools" standard="$PWD/../../std" inputs="$PWD/../programs/inputs/store"
    local status group sources native_arguments=() grants=()
    # Keep the compiler suite, discovery and coverage reports intact.
    local work="$work/persistence"
    mkdir "$work"
    cd "$work"
    mkdir codec
    sources=("$inputs/CodecTest.terl")
    (cd codec && check_host_suite 4 --coverage-source "$standard/vm/ActorStore.terl" \
        --coverage-source "$standard/vm/binary/Reader.terl" --coverage-source "$standard/vm/binary/Encoding.terl")
    sources=("$inputs/Restore.terl")
    check_host_suite 1
    # A test image must still be rejected as a host command.
    status=0
    env -i "$tools/RunImage" --emit-host suite.bin invalid > kind.log 2>&1 || status=$?
    test "$status" = 80
    test ! -e invalid
    grep -Fxq 'Expected a supported executable host image' kind.log

    for group in Admission VmSupervisorRuntime VmDurableStore VmTypedPersistence VmTypedStore; do
        mkdir "$group"
        cd "$group"
        sources=("$standard/../tests/language/${group}Test.terl")
        case "$group" in
            Admission)
                sources=("$inputs/AdmissionTest.terl")
                grants=(--allow-temporary terlan-bind- --allow-temporary-store terlan-bind-/stock) ;;
            VmSupervisorRuntime)
                grants=(--allow-temporary terlan-supervision- --allow-temporary-store terlan-supervision-/counter.log) ;;
            VmDurableStore)
                grants=(--allow-temporary terlan-store- --allow-temporary-store terlan-store-/journal) ;;
            VmTypedPersistence)
                grants=(--allow-temporary terlan-typed-recovery- --allow-temporary-store terlan-typed-recovery-/stock.log) ;;
            VmTypedStore)
                grants=(--allow-temporary terlan-state- --allow-temporary-store terlan-state-/item
                        --allow-temporary-publish terlan-damaged- --allow-temporary-store terlan-damaged-/item) ;;
        esac
        native_arguments=("${grants[@]}" --)
        case "$group" in
            VmDurableStore) check_host_suite 4 "${grants[@]}" ;;
            VmTypedStore) check_host_suite 28 "${grants[@]}" ;;
            *) check_host_suite 1 "${grants[@]}" ;;
        esac
        cd ..
    done

    mkdir interop
    cd interop
    local source="$inputs/InteropTest.terl" generation=0
    env -i "$tools/Compile" --build-tests --std "$standard" suite.bin "$source"
    env -i "$tools/Compile" --build-tests --std "$standard" --target linux-x86_64-tests direct "$source"
    env -i "$tools/RunImage" --emit-tests suite.bin replay
    cmp direct replay
    # Compare against an independently encoded journal at all three width
    # transitions. Each engine has to reopen the previous generation.
    advance_store() {
        env -i "$@" > result
        grep -q 'advance_shared_journal = ok$' result
        generation=$((generation + 1))
        python3 - "$generation" <<'PY'
import hashlib, pathlib, struct, sys
n = int(sys.argv[1])
body = b"\x0bTerlanActor\x01" + struct.pack(">BIBH", 253, 65536, 252, 252)
body += b"\x05Stock\x01\x00" + bytes([n])
body += struct.pack(">BQBB", 254, (1 << 32) + n - 1, 1, n)
body += struct.pack(">BQBB", 254, (1 << 32) + n, 1, 255)
if pathlib.Path("journal").read_bytes() != body + hashlib.sha256(body).hexdigest().encode():
    raise SystemExit(f"unexpected journal at generation {n}")
PY
    }
    advance_store "$tools/Compile" --test --std "$standard" --allow-store journal "$source"
    advance_store ./direct --allow-store journal --
    advance_store "$tools/RunImage" suite.bin --allow-store journal
    advance_store ./replay --allow-store journal --
    # Neither a missing grant, an inexact name nor a damaged file can
    # authorize an overwrite. Require a failed assertion, never a trap.
    deny_store() {
        cp journal original
        status=0
        env -i ./replay "$@" > refused 2>&1 || status=$?
        test "$status" = 80
        grep -Fq 'advance_shared_journal [test.false]' refused
        cmp original journal
    }
    deny_store
    deny_store --allow-store journal.other --
    deny_store -- --allow-store journal --
    printf x >> journal
    deny_store --allow-store journal --
    : > journal
    deny_store --allow-store journal --
    echo "Verified cross-engine journal generations=$generation"

    # Each engine reads the previous typed snapshot and saves twice at
    # the same sequence. Independently check all integer widths, nested
    # alternatives, bit padding, collection order and the journal digest.
    mkdir ../typed
    cd ../typed
    source="$inputs/TypedInteropTest.terl"
    env -i "$tools/Compile" --build-tests --std "$standard" suite.bin "$source"
    env -i "$tools/Compile" --build-tests --std "$standard" --target linux-x86_64-tests direct "$source"
    env -i "$tools/RunImage" --emit-tests suite.bin replay
    cmp direct replay
    generation=0
    advance_typed() {
        env -i "$@" > result
        grep -q 'advance_typed_journal = ok$' result
        generation=$((generation + 1))
        python3 - "$generation" <<'PY'
import hashlib, pathlib, struct, sys
n = int(sys.argv[1])
data = pathlib.Path("journal").read_bytes()
head = b"\x0bTerlanActor\x01I\x01\x05Stock\x01\x01\x40"
identity = data[len(head):len(head)+64]
if len(bytes.fromhex(identity.decode())) != 32:
    raise SystemExit("invalid typed schema identity")
if n == 1:
    pathlib.Path("identity").write_bytes(identity)
if identity != pathlib.Path("identity").read_bytes():
    raise SystemExit("schema identity changed across engines")
state = bytes([10, n, 7, 251]) + struct.pack(">BHBHBIBIBQBq", 252, 252, 252, 65535,
    253, 65536, 253, 4294967295, 254, 4294967296, 254, -1)
state += bytes([2, 0, 42, 1, 254]) + struct.pack(">d", -1.25) + bytes([1, 1])
state += b"\x02\x03tea\x02\x05\x01\x05" + "café".encode() + b"\x02\x09\xfe" + struct.pack(">q", -1)
state += bytes([2, 9, 3, 0, 1, 1, 1, 5]) + "Rīga".encode() + bytes([2, 0, 255, 3, 160])
body = head + identity + bytes([2*n, n, len(state)]) + state
if data != body + hashlib.sha256(body).hexdigest().encode():
    raise SystemExit(f"unexpected typed journal at launch {n}")
PY
    }
    advance_typed "$tools/Compile" --test --std "$standard" --allow-store journal "$source"
    advance_typed ./direct --allow-store journal --
    advance_typed "$tools/RunImage" suite.bin --allow-store journal
    advance_typed ./replay --allow-store journal --
    echo "Verified cross-engine typed journal launches=$generation"
    # Re-seal each invalid body so the typed decoder, not the digest
    # check, must refuse both restore and replacement. No unrelated
    # application input, permissions or journal files are available.
    python3 - "$tools/RunImage" <<'PY'
import hashlib, pathlib, subprocess, sys
journal = pathlib.Path("journal")
valid = journal.read_bytes()[:-64]
head, state = valid[:-97], valid[-96:]
assert valid[-97] == len(state)
def replace(before, after):
    assert state.count(before) == 1
    return state.replace(before, after)
cases = {
    "arity": bytes([11]) + state[1:],
    "overlong": replace(b"\xfb\xfc", b"\xfc\x00\xfb\xfc"),
    "negative size": replace(b"\x07\xfb", b"\xfe" + b"\xff"*8 + b"\xfb"),
    "duplicate member": replace(b"tea\x02\x05\x01", b"tea\x02\x05\x05"),
    "nonfinite": replace(b"\xbf\xf4", b"\x7f\xf8"),
    "utf8": replace("Rīga".encode(), b"R\xc0\xafga"),
    "bit padding": state[:-1] + b"\xa1",
    "trailing": state + b"\0",
    "truncated": state[:-1],
    "union": replace(b"\x03\x00\x01\x01\x01\x05R", b"\x03\x03\x01\x01\x01\x05R"),
    "duplicate key": replace(b"\x05" + "café".encode(), b"\x03tea"),
    "enum": replace(b"\x01\x01\x02\x03tea", b"\x01\x03\x02\x03tea"),
    "fixed array": replace(b"\x02\x09\x03\x00\x01\x01\x01\x05R", b"\x03\x09\x03\x04\x00\x01\x01\x01\x05R"),
}
for name, payload in cases.items():
    data = head + bytes([len(payload)]) + payload
    original = data + hashlib.sha256(data).hexdigest().encode()
    journal.write_bytes(original)
    for engine in ([sys.argv[1], "suite.bin"], ["./replay"]):
        command = engine + ["--allow-store", "journal", "--", "damaged"]
        run = subprocess.run(command, env={}, capture_output=True, timeout=15)
        if run.returncode or b"advance_typed_journal = ok" not in run.stdout or journal.read_bytes() != original:
            raise SystemExit(f"{name} failed on {engine}: {run}")
print(f"Verified typed checkpoint rejection cases={len(cases)}")
PY
)

# Changing the input graph renumbers the imported module. Both binaries
# must report the original UTF-8 source lines and the non-tail caller.
check_native_locations() (
    local tools="$PWD/$tools" graph status
    mkdir "$work/host-locations"
    cd "$work/host-locations"
    printf 'module probe.Recursive.\n// π%65536s\n' '' > Recursive.terl
    cat >> Recursive.terl <<'TERLAN'
pub deep(n: Int): Int ->
    if {
        n == 0 -> 1;
        _ -> 1 + descend(n - 1)
    }.
descend(n: Int): Int ->
    1 + deep(n).
TERLAN
    cat > Main.terl <<'TERLAN'
import probe.Recursive.{deep}.
module probe.Main.
pub main(): Int -> deep(500).
@test pub limit(): Bool -> deep(500) == 3.
@test pub normal(): Bool -> deep(2) == 5.
TERLAN
    echo 'module probe.Extra. pub value(): Bool -> false.' > Extra.terl
    local roots=(Main.terl Recursive.terl)
    for graph in 1 2; do
        env -i "$tools/Compile" --build --target linux-x86_64-host "plain$graph" "${roots[@]}"
        status=0
        env -i "./plain$graph" > out 2> err || status=$?
        test "$status" = 72 && test ! -s out || exit 1
        grep -Eq "^native at $graph/[0-9]+ bytes " err
        if grep -aqF 'Recursive.terl' "plain$graph"; then exit 1; fi

        env -i "$tools/Compile" --build --target linux-x86_64-host --source-map "mapped$graph" "${roots[@]}"
        status=0
        env -i "./mapped$graph" > out 2> err || status=$?
        test "$status" = 72 && test ! -s out || exit 1
        cmp - err <<'EXPECTED'
native at deep Recursive.terl:6
caller at descend Recursive.terl:9
[exec.depth] Execution reached the evaluation depth limit
EXPECTED
        status=0
        env -i "./mapped$graph" 2>&- || status=$?
        test "$status" = 72
        roots=(Extra.terl Main.terl Recursive.terl)
    done

    # A callback belongs to its enclosing declaration. Its dynamic
    # caller can live in another module and return through a dispatcher.
    cat > Apply.terl <<'TERLAN'
module probe.Apply.
pub run(f: (Int) -> Int): Int ->
    1 + f(5).
TERLAN
    cat > Callback.terl <<'TERLAN'
import probe.Apply.{run}.
module probe.Callback.
pub main(): Int ->
    run((n) -> 1 + (2 + (3 + (4 + n)))).
TERLAN
    env -i "$tools/Compile" --build --source-map --entry-depth 3 --target linux-x86_64-host callback Callback.terl Apply.terl
    status=0
    env -i ./callback > out 2> err || status=$?
    test "$status" = 72 && test ! -s out || exit 1
    cmp - err <<'EXPECTED'
native at main Callback.terl:4
caller at run Apply.terl:3
[exec.depth] Execution reached the evaluation depth limit
EXPECTED
    env -i "$tools/Compile" --build --source-map --target linux-x86_64-host success Callback.terl Apply.terl
    env -i ./success > out 2> err
    grep -Fxq 16 out
    test ! -s err

    # No caller exists for a trap inside the initial expression.
    echo 'module probe.Root. pub main():Int -> 1 + 2.' > Root.terl
    env -i "$tools/Compile" --build --source-map --entry-depth 1 --target linux-x86_64-host root Root.terl
    status=0
    env -i ./root > out 2> err || status=$?
    test "$status" = 72 && test ! -s out || exit 1
    cmp - err <<'EXPECTED'
native at main Root.terl:1
[exec.depth] Execution reached the evaluation depth limit
EXPECTED

    # The test parent reports the original failure and still runs the
    # following case. Entering through a comparison spends more depth.
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --source-map suite Main.terl Recursive.terl
    status=0
    env -i ./suite > out 2> err || status=$?
    test "$status" = 80
    cmp - out <<'EXPECTED'
0 limit = failed
0 normal = ok
EXPECTED
    cmp - err <<'EXPECTED'
native at deep Recursive.terl:5
caller at descend Recursive.terl:9
0 limit [exec.depth] Execution reached the evaluation depth limit (exit 72)
EXPECTED
)

# A failed arithmetic branch must trap before the comparison. A false
# return alone is insufficient, so verify the VM trap and native status.
check_native_failures() {
    local status=0 depth_start work_start
    # The suite must survive each failed case. Keep result lines on
    # stdout for discovery tools and report the child cause on stderr.
    # Exercise the wide site format and distinguish UTF-8 bytes from
    # characters. The work trap below stays in the compact format.
    printf 'module probe.Recursive.\n// π%65536s\n' '' > "$work/Recursive.terl"
    cat >> "$work/Recursive.terl" <<'TERLAN'
pub deep(n: Int): Int -> if { n == 0 -> 1; _ -> 1 + deep(n - 1) }.
TERLAN
    cat > "$work/Failures.terl" <<'TERLAN'
import probe.Recursive.{deep}.
module probe.Failures.

burn(n: Int): Bool -> if { n == 0 -> true; _ -> burn(n - 1) }.
@test pub rejected(): Bool -> false.
@test pub trapped(): Bool -> 1 div 0 == 1.
@test pub recursive(): Bool -> deep(300) == 1.
@test pub exhausted(): Bool -> burn(1_100_000_000).
@test pub survived(): Bool -> true.
TERLAN
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests "$work/fail" \
        "$work/Failures.terl" "$work/Recursive.terl"
    env -i "$work/fail" > "$work/probe" 2> "$work/probe.err" || status=$?
    test "$status" = 80
    cmp - "$work/probe" <<'EXPECTED'
0 rejected = failed
0 trapped = failed
0 recursive = failed
0 exhausted = failed
0 survived = ok
EXPECTED
    # Function IDs depend on the syntax tree. Check the owning module
    # and the precise expression bytes, then compare raw replay output.
    depth_start=$(LC_ALL=C grep -boF 'n - 1' "$work/Recursive.terl" | cut -d: -f1)
    work_start=$(LC_ALL=C grep -boF 'burn(n - 1)' "$work/Failures.terl" | cut -d: -f1)
    test "$depth_start" -gt 65535
    test "$work_start" -lt 65535
    sed -E 's#^(native at [0-9]+/)[0-9]+ #\1id #' "$work/probe.err" > "$work/sites"
    cmp - "$work/sites" <<EXPECTED
0 rejected [test.false] Returned false (exit 1)
0 trapped [exec.arithmetic] Numeric arithmetic failed during execution (exit 70)
native at 1/id bytes $depth_start..$((depth_start + 5))
0 recursive [exec.depth] Execution reached the evaluation depth limit (exit 72)
native at 0/id bytes $work_start..$((work_start + 11))
0 exhausted [exec.fuel] Native test exhausted its work budget (exit 71)
EXPECTED

    # The standalone host has no parent reporter. Preserve the same
    # location and exit code even if the diagnostic stream is closed.
    cat > "$work/Depth.terl" <<'TERLAN'
import probe.Recursive.{deep}.
module probe.Depth.
pub main(): Int -> deep(300).
TERLAN
    local depth=("$work/Depth.terl" "$work/Recursive.terl")
    env -i "$tools/Compile" --build "$work/depth.bin" "${depth[@]}"
    env -i "$tools/RunImage" --emit-host "$work/depth.bin" "$work/depth-replay"
    env -i "$tools/Compile" --build --target linux-x86_64-host "$work/depth" "${depth[@]}"
    cmp "$work/depth" "$work/depth-replay"
    status=0
    env -i "$work/depth" > "$work/depth.out" 2> "$work/depth.err" || status=$?
    test "$status" = 72
    test ! -s "$work/depth.out"
    sed -E 's#^(native at [0-9]+/)[0-9]+ #\1id #' "$work/depth.err" > "$work/depth.site"
    cmp - "$work/depth.site" <<EXPECTED
native at 1/id bytes $depth_start..$((depth_start + 5))
[exec.depth] Execution reached the evaluation depth limit
EXPECTED
    status=0
    env -i "$work/depth-replay" 2>&- || status=$?
    test "$status" = 72
    env -i "$tools/Compile" --build --target linux-x86_64 "$work/plain" "${depth[@]}"
    status=0
    env -i "$work/plain" > "$work/plain.out" 2>&1 || status=$?
    test "$status" = 72
    test ! -s "$work/plain.out"

    # SIGXFSZ on the child's regular file. Keep the parent's two streams
    # on a pipe outside the file size limit and disable core dumps.
    cat > "$work/Signal.terl" <<'TERLAN'
import std.io.File.
module probe.Signal.
@test pub interrupted(): Bool ->
    let _write = File.write_text("trigger", "x");
    false.
@test pub survived(): Bool -> true.
TERLAN
    env -i "$tools/Compile" --build-tests --target linux-x86_64-tests --std ../../std \
        "$work/signal" "$work/Signal.terl"
    status=0
    (cd "$work" && ulimit -c 0 && ulimit -f 0 && exec env -i ./signal) 2>&1 | cat > "$work/signaled" || status=$?
    test "$status" = 80
    cmp - "$work/signaled" <<'EXPECTED'
0 interrupted = failed
0 interrupted [test.signal] Native test terminated by signal 25
0 survived = ok
EXPECTED
}

check_execution_traps() {
    local mode
    cat > "$work/NumericTraps.terl" <<'TERLAN'
import std.core.Float.
module probe.NumericTraps.
add(a: Number, b: Number): Number -> a + b.
divide(a: Number, b: Number): Number -> a / b.
negative(n: Number): Number -> -n.
@test pub overflow(): Bool -> add(9_223_372_036_854_775_807, 1) == 0 or true.
@test pub negative_limit(): Bool -> negative(-9_223_372_036_854_775_808) == 0 or true.
@test pub invalid_quotient(): Bool -> divide(-9_223_372_036_854_775_808, -1) == 0 or true.
@test pub integer_zero(): Bool -> divide(5, 0) == 0 or true.
@test pub negative_zero(): Bool -> divide(5, -0.0) == 0 or true.
@test pub non_finite(): Bool -> add(1e308, 1e308) == 0 or true.
@test pub power_overflow(): Bool -> (10.0).pow(400.0) == 0.0 or true.
@test pub survived(): Bool -> add(2, 0.5) == 2.5.
TERLAN
    printf '[exec.arithmetic]\n%.0s' {1..7} > "$work/expected.codes"
    check_traps "$work/NumericTraps.terl"
    grep -Eq '^[0-9]+ power_overflow \[exec.arithmetic\].*\(exit 70\)$' "$work/native"

    printf '[exec.failed]\n%.0s' {1..7} > "$work/expected.codes"
    check_traps ../programs/inputs/http/CookieTraps.terl
    test "$(grep -c 'Native test exited with status 81$' "$work/native")" = 7
    for mode in direct saved; do
        awk '/ ok=false / {for (i=1;i<=NF;i++) if ($i ~ /^\(error\[/) print $i}' "$work/$mode" \
            | cmp - <(printf '(error[%s]\n' http.cookie.invalid_{name,value,path,attribute,attribute} \
                dispatch.http.cookie.invalid_same_site http.cookie.invalid_value)
    done

    printf '[exec.failed]\n%.0s' {1..5} > "$work/expected.codes"
    check_traps ../programs/inputs/http/SseTraps.terl
    test "$(grep -c 'Native test exited with status 81$' "$work/native")" = 5
    for mode in direct saved; do
        awk '/ ok=false / {for (i=1;i<=NF;i++) if ($i ~ /^\(error\[/) print $i}' "$work/$mode" \
            | cmp - <(printf '(error[http.sse.invalid_%s]:\n' metadata metadata metadata retry retry)
        if grep -Eq 'secret|private' "$work/$mode"; then return 1; fi
    done

    cat > "$work/MailTraps.terl" <<'TERLAN'
import std.collections.List.
import std.core.{Task, Unit}.
import std.data.Json.
import std.vm.{Message, Process}.
import std.vm.Process.{ActorMessage}.
module probe.MailTraps.
struct Bad implements ActorMessage {cb: () -> Int}.
struct Cell implements ActorMessage {cells: List[Json]}.
@test pub callback(): Bool ->
    let target = Process.current[Bad]();
    _ <- target.send(Message.wrap[Bad](Bad(() -> 1)));
    true.
@test pub root(): Bool ->
    let target = Process.current[Cell]();
    _ <- target.send(Message.wrap[Cell](Cell([Json.int(42)])));
    true.
@test pub miss(): Bool ->
    let target = Process.current[Int]();
    _ <- target.send(Message.wrap[Int](1));
    Process.receive[Bool]().unwrap() or true.
@test pub launch_hidden_cell(): Bool ->
    let cells = [Json.int(42)];
    let read = () -> cells;
    _ <- Process.fork[Unit](() -> (let _hidden = read(); Unit));
    true.
@test pub launch_hidden_task(): Bool ->
    let values = [Task.deferred(() -> 7)];
    _ <- Process.fork_detached[Unit](() -> (let _hidden = values; Unit));
    true.
@test pub launch_hidden_entry(): Bool ->
    let entries = [Process.entry[Int](9676)];
    _ <- Process.fork[Unit](() -> (let _hidden = entries; Unit));
    true.
pub spawn_9676(): Unit -> Unit.
@test pub launch_hidden_monitor(): Bool ->
    let monitor = Process.current[Int]().monitor();
    _ <- Process.fork_detached[Unit](() -> (let _hidden = monitor; Unit));
    true.
@test pub survived(): Bool -> true.
TERLAN
    printf '%s\n' '[exec.message_value]' '[exec.message_value]' '[exec.blocked]' \
        '[exec.capture]' '[exec.capture]' '[exec.capture]' '[exec.capture]' > "$work/expected.codes"
    check_traps "$work/MailTraps.terl"

    cat > "$work/PayloadTraps.terl" <<'TERLAN'
import std.collections.Map.
import std.core.Option.{Some}.
import std.core.{Task, Unit}.
import std.data.Json.
import std.vm.{DistributedState, Payload, Process}.
module probe.PayloadTraps.
struct Callback {cb: () -> Int}.
pub spawn_9677(): Unit -> Unit.
@test pub hidden_task(): Bool ->
    _ <- Payload.capture([Task.deferred(() -> 1)]);
    true.
@test pub hidden_entry(): Bool ->
    _ <- Payload.capture(Some(Process.entry[Int](9677)));
    true.
@test pub callback(): Bool ->
    _ <- Payload.capture([Callback(() -> 1)]);
    true.
@test pub local_root(): Bool ->
    _ <- Payload.capture(Map({"row", [Json.int(42)]}));
    true.
@test pub reference(): Bool ->
    _ <- Payload.capture({42, Some(Process.current[Int]().monitor())});
    true.
@test pub actor_in_state(): Bool ->
    let store = DistributedState.store();
    let key = DistributedState.scope("namespace", "key");
    let stamp = DistributedState.version(1, "writer");
    _ <- store.write(key, "a", [Process.current[Int]()], stamp, DistributedState.policy("merge"));
    true.
@test pub survived(): Bool -> true.
TERLAN
    printf '[exec.payload_value]\n%.0s' {1..6} > "$work/expected.codes"
    check_traps "$work/PayloadTraps.terl"

    cat > "$work/EffectTraps.terl" <<'TERLAN'
import std.collections.List.
import std.core.Effect.
import std.vm.Process.

module probe.EffectTraps.

struct Record[T] {items: List[T]}.

unexpected(item: Int): Int -> 1 div (item - item).

@test pub failed(): Bool ->
    Effect.fail[Record[Int], Int](Record([7])).map(unexpected).run() == 0 or true.

@test pub cancelled(): Bool ->
    Effect.cancelled[Int]().map(unexpected).run() == 0 or true.

@test pub address(): Bool ->
    let _plan = Effect.fail[Record[Process[Int]], Int](Record([Process.current[Int]()]));
    true.

@test pub callback(): Bool ->
    let _plan = Effect.fail[Record[(Int) -> Int], Int](Record([unexpected]));
    true.

@test pub survived(): Bool -> true.
TERLAN
    printf '%s\n' '[exec.failed]' '[exec.cancelled]' '[exec.failure_value]' '[exec.failure_value]' > "$work/expected.codes"
    check_traps "$work/EffectTraps.terl"
    grep -Fxq '0 failed [test.exit] Native test exited with status 81' "$work/native"
    grep -Fxq '0 cancelled [test.exit] Native test exited with status 82' "$work/native"

    # A test runner treats every nonzero exit as a failure. Verify each
    # native terminal reason separately so a callback trap cannot pass.
    local expected plan status
    for expected in 81 82; do
        case "$expected" in
            81) plan='Effect.fail[Int, Int](7)' ;;
            82) plan='Effect.cancelled[Int]()' ;;
        esac
        cat > "$work/Terminal.terl" <<TERLAN
import std.core.Effect.
module probe.Terminal.
unexpected(n: Int): Int -> 1 div (n - n).
pub main(): Int -> $plan.map(unexpected).run().
TERLAN
        env -i "$tools/Compile" --build --target linux-x86_64 --std ../../std "$work/terminal" "$work/Terminal.terl"
        status=0
        env -i "$work/terminal" || status=$?
        test "$status" = "$expected"
        rm -- "$work/terminal"
    done
}

check_traps() {
    local source=$1 mode status
    env -i "$tools/Compile" --build-tests --std ../../std "$work/traps.bin" "$source"
    env -i "$tools/RunImage" --emit-tests "$work/traps.bin" "$work/traps"
    for mode in direct saved native; do
        status=0
        case "$mode" in
            direct) env -i "$tools/Compile" --test --profile --std ../../std "$source" ;;
            saved) env -i "$tools/RunImage" "$work/traps.bin" --profile ;;
            native) env -i "$work/traps" ;;
        esac > "$work/$mode" 2>&1 || status=$?
        test "$status" = 80
        if [[ $mode == native ]]; then
            awk '/ = failed$/ {print $2}' "$work/$mode" | cmp - "$work/direct.traps"
        else
            awk '/ ok=false .*\[exec\./ {for(i=2;i<=NF;i++) if ($i ~ /^execute_ns=/) print $(i-1)}' "$work/$mode" > "$work/$mode.traps"
            awk '/ ok=false .*\[exec\./ {for(i=2;i<=NF;i++) if ($i ~ /^\[exec\./) print $i}' "$work/$mode" | cmp - "$work/expected.codes"
        fi
        grep -q 'survived = ok$' "$work/$mode"
    done
    cmp "$work/direct.traps" "$work/saved.traps"
    rm -- "$work/traps" "$work/traps.bin"
}
check_json_expansion() {
    local status mode
    cat > "$work/Expansion.terl" <<'TERLAN'
import std.data.Json.
import std.data.Json.{Json}.
module probe.Expansion.
grow(value: Json, depth: Int): Json ->
    if {
        depth == 0 -> value;
        _ -> grow(Json.array().push(value).push(value), depth - 1)
    }.
@test
pub shared_tree_exhausts_budget(): Bool ->
    grow(Json.string("abcdefgh"), 24).to_string() != "".
@test
pub next_entry_starts_clean(): Bool ->
    grow(Json.int(1), 2).to_string() == "[[1,1],[1,1]]".
TERLAN
    env -i "$tools/Compile" --build-tests --std ../../std "$work/expand.bin" "$work/Expansion.terl"
    env -i "$tools/RunImage" --emit-tests "$work/expand.bin" "$work/expand"
    for mode in direct saved native; do
        status=0
        case "$mode" in
            direct) env -i "$tools/Compile" --test --profile --std ../../std "$work/Expansion.terl" ;;
            saved) env -i "$tools/RunImage" "$work/expand.bin" --profile ;;
            native) env -i "$work/expand" ;;
        esac > "$work/$mode" 2>&1 || status=$?
        test "$status" = 80
        if [[ $mode == native ]]; then
            grep -q 'shared_tree_exhausts_budget = failed$' "$work/native"
        else
            grep -q 'shared_tree_exhausts_budget .*ok=false .*\[exec\.fuel\]' "$work/$mode"
        fi
        grep -q 'next_entry_starts_clean = ok$' "$work/$mode"
    done
    rm -- "$work/expand" "$work/expand.bin"
}

check_bound_inputs() {
    local imports='import std.core.Option.{None, Option, Some}.'
    local declarations='trait Read[T, V] { (x: T) read(): V. }.
        struct Source {}.
        impl Read[Option[Int]] for Source {
            (x: Source) read(): Option[Int] -> Some(2).
        }.
        pick[S: Read[V], V](s: S, default_value: V): V -> s.read().'
    check_build_rejection lower.generic "$imports" "$declarations
        pub main(): Bool -> pick(Source(), Some(\"wrong\")) == None."
    check_build_rejection lower.generic "$imports" "$declarations
        pub main(): Bool -> pick[Source, None](Source(), None) == None."
    check_build_rejection lower.generic "$imports" "$declarations
        struct Other {}.
        impl Read[Option[String]] for Other {
            (x: Other) read(): Option[String] -> None.
        }.
        both[A: Read[V], B: Read[V], V](a: A, b: B, fallback: V): V -> a.read().
        pub main(): Bool -> both(Source(), Other(), None) == None."
    local packets='struct Packet[V] {payload: V}.
        struct Reader {}.
        trait Decode[S, Input, Output] { (s: S) read(input: Input): Output. }.
        impl Decode[Packet[T], T] for Reader {
            (s: Reader) read(input: Packet[T]): T -> input.payload.
        }.'
    check_build_rejection lower.generic "" "$packets
        pub main(): Bool -> Reader().read(1)."
    check_build_rejection lower.generic "" "$packets
        decode[S: Decode[I, R], I, R](s: S, input: I, fallback: R): R -> s.read(input).
        pub main(): Bool -> decode(Reader(), Packet {payload: 1}, false)."
    check_build_rejection lower.type "" "$packets
        pub main(): Bool -> Reader().read(Packet {payload: 1})."
}
check_memory_measurement() {
    local source target status=0
    # Native applications have no collector scratch. Check the dedicated
    # mapping separately from the compiler host and native test harness.
    for source in ../programs/tests/memory/{Measurement,ActorMeasurement,ScalarRecord,FrozenRecord,FrozenPair,FrozenVariant}Test.terl; do
        for target in linux-x86_64 linux-x86_64-host; do
            env -i "$tools/Compile" --build --target "$target" --std ../../std "$work/measure" "$source"
            env -i "$work/measure" | grep -Fx true
            rm -- "$work/measure"
        done
    done

    # Keep a live variant list larger than the minimum host arena would
    # admit with full-width slots. An old alias must still fork safely.
    env -i "$tools/Compile" --build --target linux-x86_64-host --entry-bytes 268435456 \
        --std ../../std "$work/pressure" ../programs/inputs/records/VariantPressure.terl
    env -i "$work/pressure" | grep -Fx true
    rm -- "$work/pressure"

    # Repeated walks must debit the application budget even when all
    # children share a single allocation. Construction alone fits easily.
    cat > "$work/MemoryBudget.terl" <<'TERLAN'
import std.collections.List.
import std.core.Memory.

module probe.MemoryBudget.

fill(items: List[String], child: String, n: Int): List[String] ->
    if { n == 0 -> items; _ -> (items.push(child); fill(items, child, n - 1)) }.

total(items: List[String], n: Int, sum: Int): Int ->
    if { n == 0 -> sum; _ -> total(items, n - 1, sum + Memory.retained_size(items)) }.

pub main(): Int -> total(fill([], "abc", 4096), 256, 0).
TERLAN
    source="$work/MemoryBudget.terl"
    env -i "$tools/Compile" --run --std ../../std "$source" > "$work/direct" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[exec.fuel]' "$work/direct"
    env -i "$tools/Compile" --build --std ../../std "$work/measure.bin" "$source"
    status=0
    env -i "$tools/RunImage" "$work/measure.bin" > "$work/saved" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[exec.fuel]' "$work/saved"
    env -i "$tools/Compile" --build --target linux-x86_64 --std ../../std "$work/measure" "$source"
    status=0
    env -i "$work/measure" || status=$?
    test "$status" = 71
    rm -- "$work/measure" "$work/measure.bin"
}

check_task_dispatch() {
    local source="$work/TaskTraps.terl" target mode work_item status plan expected
    env -i "$tools/Compile" --build --target linux-x86_64 --std ../../std "$work/task" ../programs/inputs/actors/Tasks.terl
    env -i "$work/task" | grep -Fx true
    rm -- "$work/task"
    cat > "$source" <<'TERLAN'
import std.core.{Effect, Task}.

module probe.TaskTraps.

cancel(): Int -> Effect.cancelled[Int]().run().

@test pub eager(): Bool ->
    let _read = Task.spawn(cancel).result();
    true.

@test pub deferred(): Bool ->
    let _read = Task.deferred(cancel).result();
    true.

@test pub nested(): Bool ->
    let child = Task.deferred(cancel);
    let task = Task.spawn(() -> child.result());
    let _read = task.result();
    true.

@test pub survived(): Bool -> true.
TERLAN
    printf '%s\n' '[exec.cancelled]' '[exec.cancelled]' '[exec.cancelled]' > "$work/expected.codes"
    check_traps "$source"

    # Check the native outcome itself. An arbitrary crash also fails a test.
    for mode in spawn deferred; do
        for work_item in cancelled failed; do
            case "$work_item" in
                cancelled) plan='Effect.cancelled[Int]()' expected=82 ;;
                failed) plan='Effect.fail[Int, Int](7)' expected=81 ;;
            esac
            cat > "$work/TaskTerminal.terl" <<TERLAN
import std.core.{Effect, Task}.
module probe.TaskTerminal.
pub main(): Bool ->
    let child = Task.$mode(() -> $plan.run());
    let waiter = Task.spawn(() -> child.result());
    let _result = waiter.result();
    true.
TERLAN
            for target in linux-x86_64 linux-x86_64-host; do
                env -i "$tools/Compile" --build --target "$target" --std ../../std "$work/terminal" "$work/TaskTerminal.terl"
                status=0
                env -i "$work/terminal" || status=$?
                test "$status" = "$expected"
                rm -- "$work/terminal"
            done
        done
    done
}
check_actor_dispatch() {
    local turns=../programs/tests/actors/Turns.terl target
    cat > "$work/Dispatch.terl" <<'TERLAN'
import actors.Turns.

module probe.Dispatch.

pub main(): Bool ->
    Turns.woken_receiver_keeps_its_turn()
        and Turns.logical_deadlines_wake_the_earlier_peer_first()
        and Turns.retired_address_cannot_reach_the_next_worker()
        and Turns.suspended_call_keeps_managed_locals_through_collection()
        and Turns.nested_read_cannot_consume_a_reserved_candidate()
        and Turns.busy_peer_cannot_consume_the_launch_before_parent_resumes().
TERLAN
    env -i "$tools/Compile" --run --std ../../std "$turns" "$work/Dispatch.terl" | grep -Fx "$work/Dispatch.terl main = true"
    env -i "$tools/Compile" --build --std ../../std "$work/dispatch.bin" "$turns" "$work/Dispatch.terl"
    env -i "$tools/RunImage" "$work/dispatch.bin" | grep -Fx 'main = true'
    env -i "$tools/RunImage" --emit-host "$work/dispatch.bin" "$work/replay"
    for target in linux-x86_64 linux-x86_64-host; do
        env -i "$tools/Compile" --build --target "$target" --std ../../std "$work/dispatch" "$turns" "$work/Dispatch.terl"
        if [[ $target == linux-x86_64-host ]]; then cmp "$work/dispatch" "$work/replay"; fi
        env -i "$work/dispatch" | grep -Fx true
        rm -- "$work/dispatch"
    done
    rm -- "$work/replay" "$work/dispatch.bin"
    cat > "$work/ActorTraps.terl" <<'TERLAN'
import std.core.Option.{None}.
import std.core.{Effect, Unit}.
import std.service.Context.
import std.service.Context.{RequestContext, Source}.
import std.vm.{Message, Process}.

module probe.ActorTraps.

pub spawn_18(): Unit ->
    _ <- Process.receive[Int]();
    Unit.

type Rejected(code: Int).

pub spawn_19(): Unit ->
    let code = Process.receive[Int]().unwrap();
    _ <- Process.timer(1).sleep();
    case code {
        0 -> Effect.cancelled[Unit]().run();
        1 -> let _invalid = 1 div (code - 1); Unit;
        _ -> Effect.fail[Rejected, Unit](Rejected(code)).run()
    }.

linked(code: Int): Bool ->
    let peer = Process.entry[Int](19).spawn();
    _ <- peer.link();
    _ <- peer.send(Message.wrap[Int](code));
    _ <- Process.timer(10).sleep();
    true.

@test pub linked_failure(): Bool -> linked(83).
@test pub linked_cancel(): Bool -> linked(0).
@test pub linked_arithmetic(): Bool -> linked(1).

@test pub foreign_monitor(): Bool ->
    let watch = Process.current[Int]().monitor();
    let context = RequestContext("id", "wire", "/", "feed", "", None, Source("test", "watch", "", 0), None);
    let _invalid = Context.run[Bool](context, () -> watch.failure() == None);
    true.

@test pub zero_kind(): Bool -> Process.resource_kind[Int](0).acquire().release().
@test pub negative_kind(): Bool -> Process.resource_kind[String](-7).acquire().release().

@test pub blocked(): Bool ->
    let _peer = Process.entry[Int](18).spawn();
    Process.receive[Bool]().unwrap() or true.

@test pub skipped(): Bool ->
    let peer = Process.entry[Int](18).spawn();
    _ <- peer.send(Message.wrap[Int](8));
    let me = Process.current[Int]();
    _ <- me.send(Message.wrap[Int](3));
    Process.receive_where[Int]((x: Int) -> x > 3).unwrap() == 3 or true.

@test pub survived(): Bool -> true.
TERLAN
    printf '%s\n' '[exec.failed]' '[exec.cancelled]' '[exec.arithmetic]' '[exec.invalid]' \
        '[exec.invalid]' '[exec.invalid]' '[exec.blocked]' '[exec.blocked]' > "$work/expected.codes"
    check_traps "$work/ActorTraps.terl"
    grep -Fxq '0 linked_failure [test.exit] Native test exited with status 81' "$work/native"
    grep -Fxq '0 linked_cancel [test.exit] Native test exited with status 82' "$work/native"
    grep -Fxq '0 linked_arithmetic [exec.arithmetic] Numeric arithmetic failed during execution (exit 70)' "$work/native"
    grep -Fxq '0 foreign_monitor [test.exit] Native test exited with status 73' "$work/native"
    grep -Fxq '0 zero_kind [test.exit] Native test exited with status 73' "$work/native"
    grep -Fxq '0 negative_kind [test.exit] Native test exited with status 73' "$work/native"
    for mode in direct saved; do
        grep -F 'linked_failure execute_ns=' "$work/$mode" | grep -Fq '[exec.failed] Effect execution failed (variant('
    done
}
check_channel_bounds() {
    local imports='import std.vm.Process.'
    local definitions='obtain[T](): Process[T] -> Process.current[T]().
        relay[V](): Process[V] -> obtain[V]().
        struct Pair[A, B] {a: A, b: B}.
        both[A, B](): Process[Pair[A, B]] -> relay[Pair[A, B]]().
        twice[T](): Process[Pair[T, T]] -> both[T, T]().'
    local fields
    printf -v fields 'Int, %.0s' {1..61}
    local small="{${fields}Bool}" large="{${fields}Bool, String}"
    # Pair plus its two tuple arguments uses exactly 128 nodes.
    printf '%s\nmodule demo.Channel.\n%s\n' "$imports" "$definitions
        identity(x: Int): Int -> x.
        reflect[T](x: T): Type -> type_of(x).
        shared[T](x: T): Type ->
            let handle = relay[T]();
            reflect(x).
        pub main(): Bool ->
            let pair = both[$small, $large]();
            let repeated = twice[$small]();
            shared(true) == type_of(true) and reflect(identity) == type_of(identity)." > "$work/Channel.terl"
    env -i "$tools/Compile" --build --std ../../std "$work/channel.bin" "$work/Channel.terl"
    env -i "$tools/RunImage" "$work/channel.bin" > "$work/channel.out" 2>&1
    grep -Fxq 'main = true' "$work/channel.out"
    check_build_rejection lower.generic "$imports" "$definitions
        pub main(): Bool -> let channel = both[$large, $large](); true."
    check_build_rejection lower.generic "$imports" "$definitions
        pub main(): Bool -> let channel = twice[$large](); true."
    check_build_rejection lower.generic "$imports" "$definitions
        pub main(): Bool -> let channel = relay[(Int) -> Int](); true."
}

check_state_joins() {
    local imports='import std.core.Option.{None, Some, Option}.'
    local declarations='type Idle. type Busy. type Unrelated.
        type State = Idle | {Busy, Int}.
        struct Machine {state: State}.'
    local arm
    for arm in '{Busy, true}' '{Busy, 1, 2}' '{Unrelated, 1}' '{1, 1}';do
        check_build_rejection lower.type "$imports" "$declarations
            step(active: Bool): Option[Machine] ->
                when {
                    Some(next) <- if { active -> Some(Idle); _ -> Some($arm) }
                } else { _ -> None };
                Some(Machine {state: next}).
            pub main(): Bool -> step(true) != None."
    done
    check_build_rejection lower.type "$imports" "$declarations
        step(active: Bool): Option[Machine] ->
            when {
                Some(next) <- if { active -> Some({Busy, 1}); _ -> Some({Unrelated, 1}) }
            } else { _ -> None };
            Some(Machine {state: next}).
        pub main(): Bool -> step(true) != None."
}

# The direct profile carries the source path and module ID. A saved
# image has the same IDs but no paths. Compare within each build first,
# then use paths to join the individual profiles to the combined run.
check_property_batch() {
    local mode count
    env -i "$tools/Compile" --test --list --profile --std ../../std "$@" > "$work/direct" 2>&1 ||
        { tail -30 "$work/direct"; return 1; }
    env -i "$tools/Compile" --build-tests --std ../../std "$work/properties.bin" "$@"
    env -i "$tools/RunImage" "$work/properties.bin" --profile > "$work/saved" 2>&1 ||
        { tail -30 "$work/saved"; return 1; }
    rm -- "$work/properties.bin"
    count=$(grep -c '^test ' "$work/direct")
    test "$count" -gt 0
    for mode in direct saved; do
        grep -q "^executed=$count failed=0 .* trapped_steps=0 .* unmetered=0$" "$work/$mode"
        awk '/^module_id=[0-9]+ .* host_steps=.* ok=true$/ {
            print $1, $(NF-6), $(NF-2), $(NF-1)
        }' "$work/$mode" | sort > "$work/$mode.keys"
        test "$(wc -l < "$work/$mode.keys")" = "$count"
    done
    cmp "$work/direct.keys" "$work/saved.keys"
    test "$(cut -d' ' -f1-2 "$work/direct.keys" | uniq | wc -l)" = "$count"
    awk '/^module_id=[0-9]+ .* host_steps=.* ok=true$/ {
        print $2, $(NF-6), $(NF-2), $(NF-1)
    }' "$work/direct" > "$work/batch"
}

check_properties() {
    local suite
    check_build_rejection lower.type 'import std.test.Gen.{int_range}.' \
        'pub main(): Bool -> int_range(1, 3).for_all((value: String) -> value == "").'
    # Equal test names in different modules must retain separate results.
    # The second element traps if a false first predicate fails to stop.
    cat > "$work/Stop.terl" <<'TERLAN'
import std.test.Gen.{elements}.
module control.Stop.
@test pub observe(): Bool ->
    not elements([false, true]).for_all((x) -> if { x -> 1 div 0 == 0; _ -> false }).
TERLAN
    cat > "$work/Continue.terl" <<'TERLAN'
import std.test.Gen.{elements}.
module control.Continue.
@test pub observe(): Bool -> elements([true, true]).for_all((x) -> x).
TERLAN
    check_property_batch "$work/Stop.terl" "$work/Continue.terl"
    test "$(wc -l < "$work/batch")" = 2
    local roots=(
        ../../std/collections/{List,Map,Set}PropertyTest.terl
        ../../std/binary/BinaryPropertyTest.terl
        ../../std/core/{Atom,Error,Bool,Float,Int,Object,Option,Ordering,Result,String,Unit}PropertyTest.terl
        ../../std/data/JsonPropertyTest.terl ../../std/encoding/Base64PropertyTest.terl
        ../../std/io/PathPropertyTest.terl ../../std/net/UriPropertyTest.terl
        ../../std/range/RangePropertyTest.terl ../../std/random/RandomPropertyTest.terl
        ../../std/regex/RegexPropertyTest.terl ../../std/test/GenTest.terl
        ../../std/proof/{FormulaLimits,PropositionProperty}Test.terl
        ../../std/test/{PropertyDistribution,Property,Shrink,StatefulProperty}Test.terl
    )
    : > "$work/individual"
    for suite in "${roots[@]}"; do
        check_property_batch "$suite"
        awk -v file="$suite" '$1 != file {exit 1}' "$work/batch"
        cat "$work/batch" >> "$work/individual"
    done
    check_property_batch "${roots[@]}"
    sort "$work/individual" > "$work/expected"
    sort "$work/batch" | cmp - "$work/expected"
    echo "Matched $(wc -l < "$work/expected") tests from ${#roots[@]} property suites and their guest charges"
}

check_guest_replay() {
    check_state_joins
    check_channel_bounds
    check_actor_dispatch
    check_task_dispatch
    check_memory_measurement
    check_bound_inputs
    check_clause_inference
    check_record_receivers
    check_console_input
    check_json_rejections
    check_sql_rejections
    check_sql_provider
    check_transfer_rejections
    check_callback_rejections
    check_build_rejection lower.generic '' 'trait Check[T] { (value: T) valid(): Bool -> true. }.
        struct Packet[T] implements Check {data: T}.
        (packet: Packet[V]) valid(): Int -> 0.
        accepted[T: Check](value: T): Bool -> value.valid().
        pub main(): Bool -> accepted(Packet(42)).'
    # Semantic descriptors cannot be forged from their storage. The
    # operand must still resolve even if its descriptor is known.
    check_build_rejection lower.type '' 'pub main(): Bool -> type_of(1) == 1.'
    check_build_rejection lower.type '' 'pub main(): Bool -> type_of(1) == {0, 2}.'
    check_build_rejection lower.type '' 'pub main(): Bool -> is_type(1, Missing).'
    check_build_rejection lower.call '' 'pub main(): Bool -> type_of(unknown(1)) == Int.'
    # Declaring a union's membership cannot excuse an incompatible receiver.
    check_build_rejection lower.generic '' 'trait Visible[T] { (x:T) visible():Bool. }.
        type Left. type Right. type Choice implements Visible = Left | Right.
        (x:Choice) visible():Int -> 1.
        check[T:Visible](x:T):Bool -> x.visible().
        choose():Choice -> Left.
        pub main():Bool -> check(choose()).'
    # Subscripts require the actual platform contract. Never redirect a
    # read to a namesake, or discard a command's updated receiver.
    local index_import='import std.collections.Index.{IndexGet, IndexSet}.'
    local cell='struct Cell {value: Int}.'
    local setter='impl IndexSet[String, Int] for Cell {
        (mut cell: Cell) set_at(key: String, value: Int): Unit -> cell {value}.
    }.'
    check_build_rejection lower.type "$index_import" "$cell
        (cell: Cell) get_at(key: Int): Int -> cell.value.
        pub main(): Int -> Cell(5)[0]."
    check_build_rejection lower.type "$index_import" "$cell
        trait Lookup[C] { (row: C) get_at(key: Int): Int. }.
        impl Lookup for Cell { (row: Cell) get_at(key: Int): Int -> row.value. }.
        pub main(): Int -> Cell(5)[0]."
    check_build_rejection lower.type "$index_import" "$cell $setter
        pub main(): Int -> let cell = Cell(5); cell[0] = 4; cell.value."
    check_build_rejection lower.type "$index_import" "$cell $setter
        pub main(): Int -> let cell = Cell(5); cell[\"key\"] = true; cell.value."
    check_build_rejection lower.binding "$index_import" "$cell $setter
        pub main(): Unit -> Cell(5)[\"key\"] = 4."
    check_build_rejection lower.type 'import std.core.Unit.' "$cell
        (mut c: Cell) invalid(flag: Bool): Unit -> if { flag -> Cell(5); _ -> false }.
        pub main(): Unit -> let cell = Cell(0); cell.invalid(true)."
    check_build_rejection lower.type 'import std.collections.List.' '
type Empty.
type Entry(value: String).
type Item = Empty | Entry.
type Box(items: List[Item]).
pub main(): Bool -> let box = Box([true]); true.'
    check_build_rejection lower.type 'import std.collections.List.' '
type Column[T](items: List[T]).
pub main(): Column[String] -> Column[Bool]([true]).'
    check_build_rejection lower.type 'import std.core.Task.' 'pub main(): Task[Bool] -> Task.spawn(() -> 7).'
    check_build_rejection lower.type 'import std.core.Task.' 'pub main(): Task[Bool] -> Task.deferred[Bool](() -> 7).'
    check_build_rejection lower.type 'import std.core.Task.' 'pub main(): Task[Int] -> Task.spawn((a: Int) -> a).'
    check_build_rejection effect.pure 'import std.core.Task.' '@pure pub main(): Task[Int] -> Task.spawn(() -> 7).'
    check_build_rejection effect.pure 'import std.service.Context.' '@pure pub main(): Bool -> Context.cancelled().'
    check_build_rejection import.private 'import std.service.Context.' 'pub main(): Bool -> Context.invoke[Bool](true, () -> true) == true.'
    check_build_rejection lower.type 'import std.core.Option.{Option, Some}.' '
type Side: Int =
    BID = 1     // Buy side.
    | ASK = 2.  // Sell side.
pub main(): Option[Side] -> Some(2).'
    # The retired exception syntax must fail before any image is published.
    local suite count mode status=0
    env -i "$tools/Compile" --build-tests --std ../../std "$work/removed.bin" \
        ../../tests/types/ProtectedExitTest.terl > "$work/removed" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[decl.period]' "$work/removed"
    test ! -e "$work/removed.bin"

    local -a grants roots
    for suite in ../programs/tests/{tasks,generics,defaults,records,traits,supervision,http,http/ScopeTest.terl,http/DispatchTest.terl,channels,mail,mail/Actors.terl,actors,inbox,transfer,layouts,memory,overloads,branches,numeric,sql} ../../std/core/TaskTest.terl ../../tests/types/TaskPayloadTest.terl ../../std/http/{Request,Router,Cookies,CookieDate,Response,Sse,WebSocket,LiveChannel}Test.terl \
        ../programs/tests/constants ../../std/random/{Random,RandomProperty,Replay,Selection}Test.terl ../../std/crypto/EntropyTest.terl \
        ../../std/net/{Uri,UriNormalization}Test.terl \
        ../../std/encoding/{Base64,Base64Property}Test.terl \
        ../programs/tests/interpolation ../vm/tests/vm/JsonParserTest.terl tests/frontend/linking/LibraryFileTest.terl \
        ../../std/data/{Json,JsonMap,JsonParse,JsonProjection,JsonProperty}Test.terl \
        ../../std/regex/{Regex,RegexEngine,RegexProperty}Test.terl \
        ../../std/core/{IntegerConversion,String,StringJoin,StringRange}Test.terl ../../std/time/DateTest.terl \
        ../../std/io/{Path,PathProperty}Test.terl ../../std/system/FrameReaderTest.terl \
        ../../std/crypto/Sha256Test.terl ../../std/range/RangeTest.terl ../../std/collections/ListTest.terl \
        ../../std/range/RangePropertyTest.terl ../../std/test/{Property,PropertyDistribution,StatefulProperty}Test.terl \
        ../../std/collections/EnumerableTest.terl ../../tests/binary/BinaryProtocolHelperTest.terl \
        ../../std/collections/{Iterable,Iterator,Map,Set}Test.terl ../../std/css/PropertiesTest.terl \
        ../../std/core/{Effect,Equal,Functional,Object,Option,Ordering,OrderingTrait,Result,StringInterpolation,Unit}Test.terl \
        ../../std/time/ClockTest.terl ../../tests/language/{InlineTraitRecord,VmElapsed}Test.terl \
        ../../tests/language/{VmMailboxIdentity,VmRecordMessage,VmServiceActor}Test.terl ../../std/vm/{Process,GenServer,Task,PersistentActor,BitString}Test.terl \
        ../../tests/language/{VmSupervisorPolicy,VmSupervisorRestart,VmTemporaryChild,VmSupervisorRuntime,VmDurableStore,VmTypedPersistence,VmTypedStore}Test.terl \
        ../../tests/types/{ClauseInference,ForwardedEvidence,Reflection,CollectionIdentity,ValuedIdentity,IntrinsicResult}Test.terl \
        ../../tests/types/StructuralKeysTest.terl \
        ../../tests/types/{KeyedPatternTest,LocalOwnerTest,NumberTest,OptionLayoutTest,TupleProjectionTest,ReceiverPositionTest,UnionPatternTest,ValuedProjectionTest}.terl; do
        grants=()
        roots=("$suite")
        case "$suite" in
            */mail/Actors.terl) roots+=("../programs/tests/mail/Side.terl" "../programs/tests/mail/Services.terl") ;;
            */interpolation|*/LibraryFileTest.terl) roots=(src ../vm/src "$suite") ;;
            */JsonParserTest.terl) roots=(../vm/src "$suite") ;;
            */VmSupervisorRuntimeTest.terl)
                grants=(--allow-temporary terlan-supervision- --allow-temporary-store terlan-supervision-/counter.log) ;;
            */VmTypedPersistenceTest.terl)
                grants=(--allow-temporary terlan-typed-recovery- --allow-temporary-store terlan-typed-recovery-/stock.log) ;;
            */VmTypedStoreTest.terl)
                grants=(--allow-temporary terlan-state- --allow-temporary-store terlan-state-/item
                        --allow-temporary-publish terlan-damaged- --allow-temporary-store terlan-damaged-/item) ;;
            */VmDurableStoreTest.terl)
                grants=(--allow-temporary terlan-store- --allow-temporary-store terlan-store-/journal) ;;
        esac
        env -i "$tools/Compile" --test --profile --std ../../std "${grants[@]}" "${roots[@]}" > "$work/direct" 2>&1 || { tail -30 "$work/direct"; return 1; }
        env -i "$tools/Compile" --build-tests --std ../../std "$work/scheduled.bin" "${roots[@]}"
        env -i "$tools/RunImage" "$work/scheduled.bin" --profile "${grants[@]}" > "$work/saved" 2>&1 || { tail -30 "$work/saved"; return 1; }
        case "$suite" in
            */EffectTest.terl|*/PersistentActorTest.terl|*/ClauseInferenceTest.terl|*/ForwardedEvidenceTest.terl|\
            */IteratorTest.terl|*/ObjectTest.terl|*/PropertiesTest.terl|*/VmMailboxIdentityTest.terl|\
            */generics|*/defaults|*/records|*/traits|*/TaskPayloadTest.terl|\
            */constants|*/random/*Test.terl|*/EntropyTest.terl|*/net/Uri*Test.terl|\
            */supervision|*/http|*/VmSupervisorPolicyTest.terl|*/VmSupervisorRestartTest.terl|*/VmTemporaryChildTest.terl|\
            */channels|*/http/SseTest.terl|*/http/WebSocketTest.terl|*/http/LiveChannelTest.terl|\
            */tasks|*/mail|*/actors|*/ProcessTest.terl|*/http/ScopeTest.terl|*/http/DispatchTest.terl|*/mail/Actors.terl|*/StructuralKeysTest.terl|*/VmRecordMessageTest.terl|\
            */inbox|*/layouts|*/memory|*/ReflectionTest.terl|*/CollectionIdentityTest.terl|*/ValuedIdentityTest.terl|*/IntrinsicResultTest.terl|\
            */numeric|*/sql|*/overloads|*/branches|*/core/TaskTest.terl|*/interpolation|*/JsonParserTest.terl|*/data/Json*Test.terl)
                check_native_replay "${roots[@]}" ;;
        esac
        rm -- "$work/scheduled.bin"
        case "$suite" in
            */numeric) count=21 ;;
            */sql) count=6 ;;
            */overloads) count=23 ;;
            */branches) count=21 ;;
            */generics) count=$generic_test_count ;;
            */defaults) count=33 ;;
            */constants) count=23 ;;
            */RandomTest.terl) count=16 ;;
            */RandomPropertyTest.terl|*/EntropyTest.terl) count=2 ;;
            */ReplayTest.terl) count=7 ;;
            */SelectionTest.terl) count=22 ;;
            */UriTest.terl) count=8 ;;
            */UriNormalizationTest.terl) count=10 ;;
            */records) count=$record_test_count ;;
            */traits) count=22 ;;
            */TaskPayloadTest.terl) count=3 ;;
            */supervision) count=22 ;;
            */tasks) count=21 ;;
            */http) count=22 ;;
            */channels|*/http/SseTest.terl) count=11 ;;
            */http/WebSocketTest.terl) count=10 ;;
            */http/LiveChannelTest.terl) count=5 ;;
            */CookiesTest.terl|*/ResponseTest.terl) count=19 ;;
            */CookieDateTest.terl) count=3 ;;
            */DateTest.terl) count=6 ;;
            */IntegerConversionTest.terl) count=8 ;;
            */StringJoinTest.terl) count=5 ;;
            */StringTest.terl) count=52 ;;
            */RequestTest.terl) count=5 ;;
            */RouterTest.terl) count=9 ;;
            */mail) count=51 ;;
            */mail/Actors.terl) count=23 ;;
            */actors) count=$actor_test_count ;;
            */http/ScopeTest.terl) count=10 ;;
            */http/DispatchTest.terl) count=7 ;;
            */inbox) count=8 ;;
            */EffectTest.terl) count=13 ;;
            */ClauseInferenceTest.terl|*/ForwardedEvidenceTest.terl) count=3 ;;
            */ReflectionTest.terl) count=12 ;;
            */CollectionIdentityTest.terl) count=5 ;;
            */ValuedIdentityTest.terl) count=20 ;;
            */IntrinsicResultTest.terl) count=8 ;;
            */transfer) count=26 ;;
            */layouts) count=31 ;;
            */memory) count=27 ;;
            */PersistentActorTest.terl) count=21 ;;
            */core/TaskTest.terl) count=8 ;;
            */vm/TaskTest.terl) count=9 ;;
            */VmSupervisorPolicyTest.terl|*/VmTemporaryChildTest.terl) count=3 ;;
            */VmSupervisorRuntimeTest.terl) count=1 ;;
            */VmDurableStoreTest.terl) count=4 ;;
            */VmTypedPersistenceTest.terl) count=1 ;;
            */VmTypedStoreTest.terl) count=28 ;;
            */VmSupervisorRestartTest.terl) count=14 ;;
            */StructuralKeysTest.terl) count=10 ;;
            */ClockTest.terl) count=3 ;;
            */InlineTraitRecordTest.terl) count=1 ;;
            */VmElapsedTest.terl) count=2 ;;
            */IterableTest.terl|*/IteratorTest.terl|*/FrameReaderTest.terl) count=4 ;;
            */PropertiesTest.terl) count=7 ;;
            */VmMailboxIdentityTest.terl) count=10 ;;
            */VmRecordMessageTest.terl|*/VmServiceActorTest.terl|*/GenServerTest.terl) count=5 ;;
            */ProcessTest.terl) count=12 ;;
            */LocalOwnerTest.terl) count=1 ;;
            */NumberTest.terl) count=5 ;;
            */UnionPatternTest.terl) count=6 ;;
            */Base64Test.terl) count=18 ;;
            */Base64PropertyTest.terl) count=4 ;;
            */JsonParseTest.terl) count=7 ;;
            */JsonTest.terl) count=44 ;;
            */interpolation) count=12 ;;
            */JsonParserTest.terl) count=7 ;;
            */LibraryFileTest.terl) count=4 ;;
            */JsonMapTest.terl) count=8 ;;
            */JsonProjectionTest.terl) count=7 ;;
            */JsonPropertyTest.terl) count=1 ;;
            */RegexTest.terl) count=14 ;;
            */RegexEngineTest.terl) count=20 ;;
            */RegexPropertyTest.terl) count=1 ;;
            */PathTest.terl) count=11 ;;
            */Sha256Test.terl) count=13 ;;
            */PathPropertyTest.terl) count=1 ;;
            */StringRangeTest.terl) count=21 ;;
            */RangeTest.terl) count=24 ;;
            */ListTest.terl) count=23 ;;
            */MapTest.terl) count=15 ;;
            */SetTest.terl) count=9 ;;
            */EqualTest.terl) count=12 ;;
            */OrderingTraitTest.terl) count=3 ;;
            */FunctionalTest.terl) count=20 ;;
            */ObjectTest.terl) count=6 ;;
            */OptionTest.terl) count=29 ;;
            */ResultTest.terl) count=22 ;;
            */StringInterpolationTest.terl) count=5 ;;
            */UnitTest.terl) count=7 ;;
            */RangePropertyTest.terl|*/StatefulPropertyTest.terl) count=2 ;;
            */PropertyTest.terl) count=18 ;;
            */PropertyDistributionTest.terl) count=3 ;;
            */EnumerableTest.terl) count=15 ;;
            */BinaryProtocolHelperTest.terl|*/OptionLayoutTest.terl|*/TupleProjectionTest.terl) count=2 ;;
            */KeyedPatternTest.terl|*/ReceiverPositionTest.terl|*/ValuedProjectionTest.terl) count=3 ;;
        esac
        for mode in direct saved; do
            if [[ $suite == */LibraryFileTest.terl ]]; then
                grep -Eq '^setup_stages=[1-9][0-9]* .* setup_reads=1$' "$work/$mode"
            fi
            grep -q "^executed=$count failed=0 .* trapped_steps=0 .* unmetered=0$" "$work/$mode"
            awk '/ host_steps=.* ok=true$/ {print $(NF-6),$(NF-2),$(NF-1)}' \
                "$work/$mode" > "$work/$mode.charges"
            test "$(wc -l < "$work/$mode.charges")" = "$count"
        done
        cmp "$work/direct.charges" "$work/saved.charges"
        echo "Matched $count results and guest charges in $suite"
    done
}
check_programs() {
    # Compare manifest discovery to explicit roots. Keep alternate module
    # revisions and the substitute std outside both test source trees.
    local count mode
    env -i "$tools/Compile" --test --list --pending --profile --std ../../std ../programs \
        > "$work/direct" 2>&1 || { tail -30 "$work/direct"; return 1; }
    env -i "$tools/Compile" --build-tests --list --std ../../std "$work/programs.bin" \
        src ../vm/src ../programs/tests > "$work/explicit"
    env -i "$tools/RunImage" "$work/programs.bin" --profile \
        > "$work/saved" 2>&1 || { tail -30 "$work/saved"; return 1; }
    awk '$1 == "test" {print $2}' "$work/explicit" > "$work/entries"
    awk '$1 == "test" {print $2}' "$work/direct" | cmp - "$work/entries"
    count=$(wc -l < "$work/entries")
    test "$count" -gt 0
    for mode in direct saved; do
        grep -q "^executed=$count failed=0 .* trapped_steps=0 .* unmetered=0$" "$work/$mode"
        awk '/ = ok$/ {print $(NF-2)}' "$work/$mode" | cmp - "$work/entries"
        grep -q '^fixture=staged_aliases_retain_their_positions_across_slots reused=false stages=2 ' "$work/$mode"
        grep -q '^fixture=staged_literals_refer_to_the_original_instruction reused=true ' "$work/$mode"
        # Include the nested compiler invocations in the comparison.
        awk '/ host_steps=.* ok=true$/ {print $(NF-6),$(NF-2),$(NF-1)}' \
            "$work/$mode" > "$work/$mode.charges"
        test "$(wc -l < "$work/$mode.charges")" -ge "$count"
    done
    cmp "$work/direct.charges" "$work/saved.charges"
    echo "Matched $count compiler program tests and guest charges"
}
# The bootstrap script is a client of the ordinary build driver. Each
# fresh worker reads one file, including transitive platform imports.
check_staged_build() {
    local driver="$work/stage" planner="$work/discover.bin" image="$work/source.bin" path=../programs/inputs/prepared/CounterMain.terl
    local platform=../programs/inputs/platform source="$work/StageTest.terl" status=0
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
        "$driver" src ../vm/src ../programs/bootstrap/host ../programs/bootstrap/Stage.terls
    env -i "$tools/Compile" --build --std "$platform" "$work/control.bin" "$path"
    env -i "$driver" "$planner" "$image" --build --std "$platform" "$work/isolated.bin" "$path" "$path" > "$work/isolated.log"
    test "$(grep -c '^source=' "$work/isolated.log")" = 2
    test "$(grep -c '^probe_steps=' "$work/isolated.log")" = 1
    test "$(grep -c '^dependents_steps=' "$work/isolated.log")" = 1
    # Neither tiny module should pay for all eight preparation steps.
    # Each step still charges the capture graph before it can resume.
    test "$(grep -Ec '^source=.* stages=[1-8] inspected=[1-9][0-9]*$' "$work/isolated.log")" = 2
    cmp "$work/control.bin" "$work/isolated.bin"
    env -i "$tools/RunImage" "$work/isolated.bin" | grep -Fx 'main = true'
    printf 'module stage.StageTest. @test pub stage_ready(): Bool -> true.\n' > "$source"
    env -i "$tools/Compile" --build-tests "$work/control-tests.bin" "$source"
    env -i "$driver" "$planner" "$image" --build-tests "$work/isolated-tests.bin" "$source"
    cmp "$work/control-tests.bin" "$work/isolated-tests.bin"
    env -i "$tools/RunImage" "$work/isolated-tests.bin" | grep -Fx 'stage_ready = ok'
    # Force a complete declaration before a second window. References
    # in the suffix use the original declarations and long symbol IDs.
    local wide="$work/Wide.terl"
    awk 'BEGIN {
        print "module stage.Wide."
        print "first_declaration(): Int -> 42."
        for (i = 0; i < 360; i++) {
            printf "// %0150d π\n", i
            printf "item_%d(): Int -> %d.\n", i, i
        }
        print "pub main(): Int -> first_declaration() + item_0()."
    }' > "$wide"
    env -i "$tools/Compile" --build "$work/wide.bin" "$wide"
    env -i "$driver" "$planner" "$image" --build "$work/joined.bin" "$wide" > "$work/windows.log"
    test "$(grep -c '^source=' "$work/windows.log")" -gt 1
    cmp "$work/wide.bin" "$work/joined.bin"
    env -i "$tools/RunImage" "$work/joined.bin" | grep -Fx 'main = 42'
    # Each grouped import checks the parent module first. Wildcards
    # list the directory only after a confirmed miss.
    printf 'import std.sample.{*}. import std.scalars.{Counter}. module stage.Main. pub main(): Bool -> Counter.seed() == 7.\n' > "$work/Main.terl"
    env -i "$tools/Compile" --build --std "$platform" "$work/imports.bin" "$work/Main.terl"
    env -i "$driver" "$planner" "$image" --build --std "$platform" "$work/grouped.bin" "$work/Main.terl" > "$work/imports.log"
    test "$(grep -c '^probe_steps=' "$work/imports.log")" = 4
    test "$(grep -c '^index_steps=' "$work/imports.log")" = 1
    test "$(grep -c '^catalog_steps=' "$work/imports.log")" = 1
    test "$(grep -Ec '^imports_steps=[1-9][0-9]* .* host_steps=[1-9][0-9]*$' "$work/imports.log")" = 1
    test "$(grep -c '^dependents_steps=' "$work/imports.log")" = 1
    cmp "$work/imports.bin" "$work/grouped.bin"
    env -i "$tools/RunImage" "$work/grouped.bin" | grep -Fx 'main = true'
    # One grouped path crosses a request boundary. Its last member
    # must resolve under the same parent as its first member.
    local aliases="$work/Aliases.terl"
    awk 'BEGIN {
        printf "import std.scalars.{Counter as C0"
        for (i = 1; i <= 514; i++) printf ", Counter as C%d", i
        print "}. module stage.Aliases. pub main(): Bool -> C0.seed() == C514.seed()."
    }' > "$aliases"
    env -i "$tools/Compile" --build --std "$platform" "$work/alias-direct.bin" "$aliases"
    env -i "$driver" "$planner" "$image" --build --std "$platform" "$work/alias-worker.bin" "$aliases" > "$work/aliases.log"
    test "$(grep -c '^index_steps=' "$work/aliases.log")" = 1
    test "$(grep -c '^imports_steps=' "$work/aliases.log")" = 2
    cmp "$work/alias-direct.bin" "$work/alias-worker.bin"
    env -i "$tools/RunImage" "$work/alias-worker.bin" | grep -Fx 'main = true'
    # A parser rejection must carry the original span. A later bad
    # directory must not mask a diagnostic in an earlier file.
    local scenario
    local -a roots
    for scenario in syntax module empty ordered missing duplicate unresolved; do
        roots=("$source")
        case "$scenario" in
            unresolved) printf 'import absent.stage.Main. module stage.Main. pub main(): Int -> 3.\n' > "$source" ;;
            syntax) printf 'module stage.Main. // π\npub main(: Int -> 3.\n' > "$source" ;;
            module) printf 'pub main(): Int -> 3.\n' > "$source" ;;
            empty) : > "$source" ;;
            ordered)
                printf 'module stage.Main. pub main(: Int -> 3.\n' > "$source"
                roots+=("$work/missing") ;;
            duplicate)
                printf 'module stage.Main. pub main(): Int -> 3.\n' > "$source"
                roots+=("$work/Main.terl") ;;
            missing)
                printf 'module stage.Main. pub main(): Int -> 3.\n' > "$source"
                roots+=("$work/missing") ;;
        esac
        status=0
        env -i "$tools/Compile" --build "$work/rejected.bin" "${roots[@]}" > "$work/expected" 2>&1 || status=$?
        test "$status" = 80
        test ! -e "$work/rejected.bin"
        status=0
        env -i "$driver" "$planner" "$image" --build "$work/rejected.bin" "${roots[@]}" > "$work/rejection" 2>&1 || status=$?
        test "$status" = 80
        test ! -e "$work/rejected.bin"
        grep -F ' (bytes ' "$work/rejection" > "$work/diagnostic"
        grep -F ' (bytes ' "$work/expected" | cmp - "$work/diagnostic"
    done
    status=0
    # Never substitute a cold parse when the supplied worker fails.
    env -i "$driver" "$planner" "$work/control.bin" --build --std "$platform" "$work/invalid.bin" "$path" \
        > "$work/bad-worker" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[package.read]' "$work/bad-worker"
    test ! -e "$work/invalid.bin"
    status=0
    env -i "$driver" "$work/control.bin" "$image" --build --std "$platform" "$work/invalid.bin" "$path" \
        > "$work/bad-plan" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[package.read]' "$work/bad-plan"
    test ! -e "$work/invalid.bin"

    # Manifest roots retain namespaces, dependency order and test-only roots.
    local package="$work/example" library="$work/dependency"
    mkdir -p "$package/src/app" "$package/tests" "$library/src/lib"
    printf '[package]\nname = "app"\n[build]\nsource_roots = ["src"]\n[dependencies]\nlib = {path="../dependency"}\n' > "$package/terlan.toml"
    printf '[package]\nname = "lib"\n[build]\nsource_roots = ["src"]\n' > "$library/terlan.toml"
    printf 'module lib.Value. pub value(): Int -> 3.\n' > "$library/src/lib/Value.terl"
    printf 'import lib.Value. module app.Main. pub main(): Int -> Value.value().\n' > "$package/src/app/Main.terl"
    printf 'import app.Main. module app.Check. @test pub listed(): Bool -> Main.main() == 3.\n' > "$package/tests/Check.terl"
    env -i "$tools/Compile" --build-tests "$work/project.bin" "$package"
    env -i "$driver" "$planner" "$image" --build-tests "$work/listed.bin" "$package" > "$work/plan.log"
    grep -Eq '^plan_steps=[1-9][0-9]* .* manifest_reads=2 ' "$work/plan.log"
    test "$(grep -c '^source=' "$work/plan.log")" = 3
    cmp "$work/project.bin" "$work/listed.bin"
    env -i "$tools/RunImage" "$work/listed.bin" | grep -Fx 'listed = ok'
    printf '[package]\nname = π\n' > "$package/terlan.toml"
    status=0
    env -i "$driver" "$planner" "$image" --build "$work/rejected.bin" "$package" \
        > "$work/manifest.log" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq '[manifest.syntax]' "$work/manifest.log"
    test ! -e "$work/rejected.bin"
}

# Exercise the same three compiler stages under explicit, independently
# metered launches. Keep the uninterrupted guest tests above unchanged.
check_command_replay() {
    local caller=../programs/inputs/prepared/Caller.terl
    local source="$work/PreparedTests.terl"
    local output="$work/prepared-suite"
    cat > "$source" <<'TERLAN'
import app.Main.
module app.PreparedTests.
@test pub prepared_once(): Bool -> Main.main().
@test pub prepared_twice(): Bool -> Main.main() and Main.main().
TERLAN
    env -i "$tools/Compile" --build-tests --std ../../std "$output.reference" "$caller" "$source"
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
        "$work/command-replay" src ../vm/src tests/CommandReplay.terls
    local variant target
    local -a options
    for variant in direct paused; do
        options=()
        target=$output
        if [[ $variant == paused ]]; then
            options=(--pause)
            target=$output.paused
        fi
        env -i "$work/command-replay" "$source" "$target" "${options[@]}" 2> "$target.errors" || {
            cat "$target.errors" >&2
            return 1
        }
        grep -Fxq "$target.live Destination not granted" "$target.errors"
        grep -Fxq "$target.copy Destination not granted" "$target.errors"
        cmp "$output.reference" "$target.live"
        cmp "$output.reference" "$target.copy"
    done
    env -i "$tools/RunImage" "$output.copy" --profile > "$output.log" 2>&1
    grep -Fx 'prepared_once = ok' "$output.log"
    grep -Fx 'prepared_twice = ok' "$output.log"
    grep -E '^executed=2 failed=0 .* trapped_steps=0 .* unmetered=0$' "$output.log"
    # Resolve every constrained call even though only the first, middle
    # and final functions survive reachability analysis in this image.
    local large="$work/BoundCalls.terl" n
    cat > "$large" <<'TERLAN'
module app.BoundCalls.
trait Valid[T] { (x: T) valid(): Bool. }.
struct Flag {ok: Bool}.
impl Valid for Flag { (x: Flag) valid(): Bool -> x.ok. }.
check[T: Valid](x: T): Bool -> x.valid().
TERLAN
    for n in {1..120}; do
        printf 'f%d(): Bool -> check(Flag(true)).\n' "$n" >> "$large"
    done
    echo '@test pub selected(): Bool -> f1() and f60() and f120().' >> "$large"
    local count
    for count in 1 121; do
        target=$output.standalone.$count
        if [[ $count == 121 ]]; then
            # Keep the same calls, this time making every body reachable.
            sed -i 's/^f[0-9]/@test pub &/' "$large"
        fi
        env -i "$tools/Compile" --build-tests "$target.reference" "$large"
        env -i "$work/command-replay" "$large" "$target" --standalone 2> "$target.errors" || {
            cat "$target.errors" >&2
            return 1
        }
        for variant in live copy; do
            grep -Fxq "$target.$variant Destination not granted" "$target.errors"
            cmp "$target.reference" "$target.$variant"
        done
        env -i "$tools/RunImage" "$target.copy" --profile > "$target.log" 2>&1
        grep -Fx 'selected = ok' "$target.log"
        grep -E "^executed=$count failed=0 .* trapped_steps=0 .* unmetered=0$" "$target.log"
    done
}
check_library_reuse() {
    local dir variant status=0
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
        "$work/library-replay" src ../vm/src tests/LibraryReplay.terls
    env -i "$work/library-replay"
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
        "$work/prepared-replay" src ../vm/src tests/frontend/fixtures tests/frontend/linking/PackageTest.terl tests/PreparedReplay.terls
    env -i "$work/prepared-replay" --cold-packages
    printf original > "$work/sentinel"
    env -i "$work/prepared-replay" "$work/sentinel"
    env -i "$work/prepared-replay" --library
    mkdir "$work/immutable"
    env -i "$work/prepared-replay" --snapshot "$work/immutable"
    env -i "$tools/Compile" --build --std ../../std "$work/scalar-dependencies.bin" \
        src ../vm/src ../programs/inputs/prepared/Scalar.terl
    # Run the live and admitted workers in separate supervisors. The
    # native setup costs differ. Every guest charge and response must agree.
    env -i "$work/prepared-replay" --scalar | tee "$work/scalar.live"
    env -i "$work/prepared-replay" --scalar "$work/scalar-dependencies.bin" | tee "$work/scalar.saved"
    for variant in live saved; do
        sed -E 's/ host_remaining=[0-9]+$//' "$work/scalar.$variant" > "$work/scalar.$variant.charges"
    done
    cmp "$work/scalar.live.charges" "$work/scalar.saved.charges"
    # Run the same package assertions against independently prepared
    # snapshots in the live and decoded VMs. Check the same assertions cold above
    # and compare all setup and worker charges.
    local group image="$work/package-dependencies.bin"
    env -i "$tools/Compile" --build-tests --std ../../std "$image" \
        src ../vm/src tests/frontend/fixtures tests/frontend/linking/PackageTest.terl
    for group in scalar text map project; do
        env -i "$work/prepared-replay" --packages "$group" | tee "$work/package.live"
        env -i "$work/prepared-replay" --packages "$group" "$image" | tee "$work/package.saved"
        for variant in live saved; do
            sed -E 's/ host_remaining=[0-9]+$//' "$work/package.$variant" > "$work/package.$variant.charges"
        done
        cmp "$work/package.live.charges" "$work/package.saved.charges"
    done
    test "$(cat "$work/sentinel")" = updated

    for dir in left right invalid; do
        mkdir "$work/$dir"
        cat > "$work/$dir/Base.terl" <<'TERLAN'
import std.collections.Map.
module example.Base.
pub count(): Int -> Map({1, true}).size().
TERLAN
    done
    cat > "$work/left/Tests.terl" <<'TERLAN'
import example.Base.
import std.collections.Map.
module example.Left.
@test pub left(): Bool -> Base.count() == Map({1, true}).size().
TERLAN
    cat > "$work/right/Tests.terl" <<'TERLAN'
import example.Base.
import std.collections.Map as Index.
import std.core.Option.{Some}.
module example.Right.
@test pub right(): Bool -> Index({2, false}, {3, true}).get(3) == Some(true) and Base.count() == 1.
TERLAN
    sed 's/Index({/Map({/' "$work/right/Tests.terl" > "$work/invalid/Tests.terl"
    env -i "$tools/Compile" --session-tests --std ../../std "$work"/{left,right,left} \
        > "$work/shared" 2>&1
    test "$(grep -c '^project=.* scans=2 parses=2 resolved_modules=2 linked_modules=2$' "$work/shared")" = 2
    test "$(grep -c '^executed=1 failed=0 ' "$work/shared")" = 3
    env -i "$tools/Compile" --session-tests --std ../../std "$work/right" > "$work/cold" 2>&1
    # Compare every deterministic guest charge, excluding elapsed wall time.
    awk '/ right = ok$/{matched=1} matched && /^executed=/ {print $1,$2,$3,$5,$6,$7; exit}' \
        "$work/shared" > "$work/charges"
    test -s "$work/charges"
    awk '/^executed=/ {print $1,$2,$3,$5,$6,$7}' "$work/cold" | cmp - "$work/charges"
    env -i "$tools/Compile" --session-tests --std ../../std "$work"/{left,invalid} \
        > "$work/leak" 2>&1 || status=$?
    test "$status" = 80
    grep -F "$work/invalid/Tests.terl:" "$work/leak" | grep -Fq '[lower.call]'
    test "$(grep -c '^executed=' "$work/leak")" = 1
}
check_import_formatting() {
    local file="$work/Imported.terl" expected="$work/expected-imports"
    env -i "$tools/Compile" --fmt-check "${sources[@]}" ../../std
    cat > "$file" <<'TERLAN'
import std.collections.{Map, List}.
import std.collections.List.
module sample.Imported.
pub copy(xs: std.collections.List[Int]): std.collections.List[Int] -> xs.
@test pub calls_copy(): Bool -> copy([1]) == [1].
TERLAN
    cp "$file" "$work/before"
    if env -i "$tools/Compile" --fmt-check "$file" > "$work/changes" 2>&1; then return 1; fi
    grep -Fxq "$file" "$work/changes"
    cmp "$work/before" "$file"
    env -i "$tools/Compile" --fmt "$file"
    cat > "$expected" <<'TERLAN'
import std.collections.{List, Map}.
module sample.Imported.
pub copy(xs: List[Int]): List[Int] -> xs.
@test pub calls_copy(): Bool -> copy([1]) == [1].
TERLAN
    cmp "$expected" "$file"
    env -i "$tools/Compile" --fmt-check "$file"
    env -i "$tools/Compile" --test --std ../../std "$file"
    # A long, already ordered selection used to exhaust native call depth.
    local member
    {
        printf 'import sample.Binding.{m000'
        for ((member=1; member<512; member++)); do printf ', m%03d' "$member"; done
        printf '}.\nmodule sample.Imported.\n'
    } > "$expected"
    { printf 'import sample.Binding.{m511, m000}.\n'; cat "$expected"; } > "$file"
    env -i "$tools/Compile" --fmt "$file"
    cmp "$expected" "$file"
    env -i "$tools/Compile" --fmt-check "$file"
}

expect_date_error() {
    local platform=$1 expected=$2 status=0
    env -i "$tools/Compile" --build-tests --std "$platform" "$work/calendar.bin" \
        ../programs/tests/time > "$work/calendar-errors" 2>&1 || status=$?
    test "$status" = 80
    test ! -e "$work/calendar.bin"
    grep -Fq "$expected" "$work/calendar-errors"
}

check_date_provider_errors() {
    local platform="$work/calendar-std" source
    mkdir "$platform"
    cp -R ../../std/{collections,core,time} "$platform/"
    env -i "$tools/Compile" --test --std "$platform" ../programs/tests/time > "$work/calendar-ok" 2>&1
    grep -q '^executed=1 failed=0 ' "$work/calendar-ok"

    # Invalid UTF-8 gives a deterministic read failure even when running as root.
    source="$platform/time/Date.terl"
    printf '\377' > "$source"
    expect_date_error "$platform" "$source:1:1 [package.read]"
    printf 'module std.time.Date.\npub new(\n' > "$source"
    expect_date_error "$platform" "$source:3:1 [decl.close]"
    rm -- "$source"
    expect_date_error "$platform" '/Calendar.terl:2:23 [import.unresolved]'
}

check_project_replay() {
    local matrix count suite
    local project=../programs/inputs/edits
    env -i "$tools/Compile" --session --std ../programs/inputs/platform "$project" "$project" \
        > "$work/projects" 2>&1
    grep -Eq '^project=.* scans=0 parses=0 resolved_modules=0 linked_modules=0$' "$work/projects"
    for suite in "generics:$generic_test_count" "records:$record_test_count" traits:22 tasks:21 supervision:22 mail:51 overloads:23 branches:21 time:1; do
        matrix="../programs/tests/${suite%:*}"
        count=${suite#*:}
        env -i "$tools/Compile" --session-tests --std ../../std "$matrix" "$matrix" \
            > "$work/matrix" 2>&1
        grep -Eq ' scans=0 parses=0 resolved_modules=0 linked_modules=0$' "$work/matrix"
        grep -Eq ' lowered_bodies=0 reused_bodies=[1-9][0-9]* program_reused=true$' "$work/matrix"
        test "$(grep -c "^executed=$count failed=0 " "$work/matrix")" = 2
        # A cache hit must still run every entry and charge the same amount of work.
        awk '/^executed=/ {print $3, $5, $6, $7}' "$work/matrix" | uniq -c | grep -Eq '^ +2 completed_steps=[1-9]'
    done
    check_date_provider_errors
    # Exercise both generations under the release arena cap. Keep the
    # compiler work allowance unchanged for every revision.
    env -i "$tools/Compile" --build --target linux-x86_64-host --entry-bytes 268435456 --std ../../std \
        "$work/project-replay" src ../vm/src tests/ProjectReplay.terls
    env -i "$work/project-replay" "$work/revised.bin"
    env -i "$tools/Compile" --build-tests --std ../../std "$work/fresh.bin" src ../vm/src tests
    cmp "$work/revised.bin" "$work/fresh.bin"
    # Exercise growth without writing generated sources into a live checkout.
    # Preserve the relative project roots so a cold image must match exactly.
    (
        local compiler="$PWD/$tools/Compile" expanded="$work/expanded" i
        mkdir -p "$expanded/compiler/"{frontend,vm}
        ln -s "$PWD/../../std" "$expanded/std"
        cp -R src tests "$expanded/compiler/frontend/"
        cp -R ../vm/src ../vm/tests "$expanded/compiler/vm/"
        cd "$expanded/compiler/frontend"
        for count in 32 128; do
            {
                echo 'module frontend.StressTest.'
                for ((i=1; i<=count; i++)); do
                    echo "@test pub extra_$i(): Bool -> $i == $i."
                done
            } > tests/frontend/StressTest.terl
            env -i "$work/project-replay" "revised-$count.bin"
            env -i "$compiler" --build-tests --list --std ../../std "fresh-$count.bin" src ../vm/src tests > discovered
            test "$(grep -c '^test extra_[0-9][0-9]*$' discovered)" = "$count"
            cmp "fresh-$count.bin" "revised-$count.bin"
        done
    )
}

case "${1:-}" in
    c-bindings)
        check_c_bindings
        ;;
    work-stealing)
        check_work_stealing
        ;;
    syntax-contract)
        node ../../tree-sitter-terlan/scripts/syntax_contract.js > "$work/CorpusTest.terl"
        env -i "$tools/Compile" --build-tests --list --std ../../std \
            --target linux-x86_64-tests "$work/suite" src ../vm/src contract \
            "$work/CorpusTest.terl" > "$work/discovery"
        check_suite
        test "$(grep -c '^@test pub corpus_' "$work/CorpusTest.terl")" = "$(grep -c '^corpus_' "$work/passed")"
        ;;
    syntax)
        # Compare test discovery with execution of the handwritten frontend.
        env -i "$tools/Compile" --build-tests --list --std ../../std \
            --target linux-x86_64-tests "$work/suite" src ../vm/src tests/frontend/fixtures \
            tests/frontend/{lexing,syntax,parsing,annotations,formatting} > "$work/discovery"
        check_suite
        ;;
    sql-wasm)
        [[ $# == 3 && $2 == /* && -x $2 && $3 == /* && -f $3 ]] || exit 2
        check_pinned_package "$2" "$3"
        ;;
    properties)
        check_properties
        ;;
    release-manifest)
        check_release_manifest
        ;;
    release-package)
        check_release_package
        check_release_consumer
        ;;
    release-consumer)
        check_release_consumer
        ;;
    platform-matrix)
        check_platform_matrix
        ;;
    distribution)
        [[ $# == 2 && $2 == /* && -x $2/terlan-native-worker && -x $2/terlan-lsp ]] || exit 2
        check_distribution "$2"
        ;;
    preparation)
        [[ $# == 1 ]] || exit 2
        check_managed_lists
        check_multicore_measurements
        check_publication_bundle
        check_preparation_reports
        check_preparation_processes
        ;;
    handoff)
        [[ $# == 1 && $GITHUB_SHA =~ ^[0-9a-f]{40}$ && $TERLAN_CANDIDATE_PLAN_SHA256 =~ ^[0-9a-f]{64}$ ]] || exit 2
        check_handoff
        ;;
    capabilities)
        check_capabilities
        ;;
    tcp)
        check_tcp trace
        ;;
    cold-imports)
        check_cold_import
        check_cold_collections
        ;;
    self-host)
        # One interpreted invocation without staging, retries or AOT substitution.
        env -i "$tools/RunImage" --compiler-host "$tools/compiler.bin" --profile \
            --allow-create "$work/compiler.bin" -- --build --profile --std ../../std "$work/compiler.bin" ../programs
        cmp "$tools/compiler.bin" "$work/compiler.bin"
        ;;
    image)
        check_tool_versions
        check_compiler_policy
        check_nested_append
        check_file_templates
        check_cold_import
        check_interpreted_compiler
        check_conditionals
        check_long_conditions
        check_large_index
        check_guest_index
        check_source_execution
        check_isolation
        check_coverage_merge
        check_guest_replay
        check_work_stealing
        check_store_limits
        check_execution_traps
        check_json_expansion
        check_cell_updates
        check_postgres_rows
        check_candidate_plan
        check_managed_lists
        check_multicore_measurements
        check_publication_bundle
        check_preparation_reports
        check_preparation_processes
        check_compiler_workflow
        check_hosted_target
        check_std_suite 24 ../../std/encoding/Base64.terl -- \
            ../../std/encoding/{Base64,Base64Property}Test.terl ../programs/inputs/encoding/Base64ScaleTest.terl
        check_capabilities
        check_release_manifest
        check_release_archives
        check_release_inputs
        check_release_package
        check_release_consumer
        check_installer
        check_file_tree
        check_directory_links
        check_temporary_directories
        check_atomic_files
        check_temporary_publication
        check_temporary_deletion
        check_temporary_append
        check_checked_append
        check_recursive_fuel
        check_entry_fuel
        check_entry_resources
        check_native_entry_limits
        check_profile_samples
        check_process_context
        check_receiver_demand
        check_repository
        check_std_suite 4 ../../std/system/FrameReader.terl -- ../../std/system/FrameReaderTest.terl
        check_std_suite 2 ../../std/system/Environment.terl -- ../../std/system/EnvironmentTest.terl
        check_std_suite 46 ../../std/core/Int.terl -- ../../std/core/{Int,IntProperty,IntegerConversion}Test.terl
        check_std_suite 21 ../../std/core/StringSearch.terl -- ../../std/core/StringRangeTest.terl
        check_std_suite 24 ../../std/range/Range.terl -- ../../std/range/RangeTest.terl
        check_std_suite 23 ../../std/collections/List.terl -- ../../std/collections/ListTest.terl
        check_std_suite 10 ../../std/vm/BitString.terl -- ../../std/vm/BitStringTest.terl
        check_scalar_rejections
        check_discarded_assertions
        check_std_suite 15 ../../std/collections/Map.terl -- ../../std/collections/MapTest.terl
        check_std_suite 9 ../../std/collections/Set.terl -- ../../std/collections/SetTest.terl
        check_folded_coverage
        check_std_suite 35 ../../std/regex/{Regex,Pattern,Program,CharacterData}.terl -- \
            ../../std/regex/{Regex,RegexEngine,RegexProperty}Test.terl
        check_std_suite 12 ../../std/io/Path.terl -- ../../std/io/{Path,PathProperty}Test.terl
        check_std_suite 49 ../../std/random/{Random,Stream,Permutation,Word64}.terl ../../std/crypto/Entropy.terl -- \
            ../../std/random ../../std/crypto/EntropyTest.terl
        check_std_suite 21 ../../std/net/Uri.terl ../../std/net/uri/*.terl -- ../../std/net
        check_std_suite 37 ../../std/{service/Context,http/Sse,http/WebSocket}.terl -- \
            ../programs/tests/channels ../../std/http/{Sse,WebSocket,LiveChannel}Test.terl
        check_properties
        check_std_suite 48 ../../std/time/Date.terl ../../std/http/{Cookies,CookieError,CookieDate,HeaderSyntax,Response}.terl -- \
            ../programs/inputs/http/HeaderScaleTest.terl ../../std/time/DateTest.terl ../../std/http/{CookieDate,Cookies,Response}Test.terl
        check_std_suite 23 ../../std/template/Template.terl -- ../../std/template/{Template,TemplateInterpolationBackend}Test.terl
        check_script_receivers
        check_programs
        check_library_reuse
        check_command_replay
        check_import_formatting
        check_project_replay
        check_name_index
        check_package_selection
        check_package_namespaces
        check_pinned_package
        check_cpp_bindings
        check_adapter_package
        env -i "$tools/Compile" --build-tests --list --std ../../std \
            --coverage-source src --coverage-source ../vm/src --coverage-threshold 100 \
            "$work/suite.bin" "${sources[@]}" > "$work/discovery"
        env -i "$tools/RunImage" --emit-tests "$work/suite.bin" "$work/suite"
        check_suite
        record_suite image
        echo "Saved image AOT tests passed: $(wc -l < "$work/passed")"
        ;;
    native)
        run_native_suite "$tools/Compile"
        record_suite native
        check_application_status
        check_snapshot_matrix
        check_host_inputs
        check_native_locations
        check_native_failures
        check_native_persistence
        check_coverage_replay
        # Exercise image admission, publication and both typed command outcomes.
        source=../programs/tests/output/Fallible.terl
        env -i "$tools/Compile" --build --std ../../std "$work/command.bin" "$source"
        env -i "$tools/RunImage" --emit-host "$work/command.bin" "$work/command"
        env -i "$work/command" > "$work/out" 2> "$work/err"
        test ! -s "$work/out" && test ! -s "$work/err" || exit 1
        status=0
        env -i "$work/command" "failure λ" > "$work/out" 2> "$work/err" || status=$?
        test "$status" = 80
        test ! -s "$work/out"
        printf 'failure λ\n' | cmp - "$work/err"
        printf 'untouched' > "$work/occupied"
        if env -i "$tools/RunImage" --emit-host "$work/command.bin" "$work/occupied" 2> "$work/refused"; then exit 1; fi
        printf 'untouched' | cmp - "$work/occupied"
        test ! -x "$work/occupied"
        env -i "$tools/Compile" --build-tests "$work/tests.bin" "$work/Failures.terl" "$work/Recursive.terl"
        for invalid in "$work/tests.bin" "$work/occupied"; do
            if env -i "$tools/RunImage" --emit-host "$invalid" "$work/bad" 2> "$work/refused"; then exit 1; fi
            test ! -e "$work/bad"
        done
        if env -i "$tools/RunImage" --emit-tests "$work/command.bin" "$work/bad" 2> "$work/refused"; then exit 1; fi
        test ! -e "$work/bad"
        env -i "$tools/RunImage" --emit-tests "$work/tests.bin" "$work/replay"
        status=0
        env -i "$work/replay" > "$work/replayed" 2> "$work/replayed.err" || status=$?
        test "$status" = 80
        cmp "$work/probe" "$work/replayed"
        cmp "$work/probe.err" "$work/replayed.err"
        echo "Native tests passed: $(wc -l < "$work/passed")"
        ;;
    sources)
        env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
            "$work/source-replay" src ../vm/src ../programs/bootstrap/host tests/SourceReplay.terls
        env -i "$tools/Compile" --build --std ../../std "$work/discover.bin" \
            src ../vm/src ../programs/bootstrap/Discover.terl
        env -i "$tools/Compile" --build --std ../../std "$work/source.bin" \
            src ../vm/src ../programs/bootstrap/Parse.terl
        check_staged_build
        env -i "$work/source-replay" "$work/discover.bin" "$work/source.bin" "$work/compiler.bin"
        cmp "$tools/compiler.bin" "$work/compiler.bin"
        env -i "$tools/RunImage" --emit-host "$work/compiler.bin" "$work/Compile"
        cmp "$tools/Compile" "$work/Compile"
        env -i "$work/Compile" --build --target linux-x86_64-host --std ../../std \
            "$work/RunImage" ../vm/src ../vm/scripts/RunImage.terls
        cmp "$tools/RunImage" "$work/RunImage"
        env -i "$work/Compile" --build --std ../../std "$work/rebuilt.bin" ../programs
        cmp "$work/compiler.bin" "$work/rebuilt.bin"
        env -i "$work/RunImage" "$work/rebuilt.bin" -- --run ../programs/tests/output/MixedBinary.terl \
            | grep -F 'main = true'
        echo "Reproduced compiler, VM and portable image from staged source inputs"
        run_native_suite "$work/Compile"
        echo "Staged compiler native tests passed: $(wc -l < "$work/passed")"
        # Publication requires a fresh destination. The coverage executable
        # has already finished and its result is in the captured log.
        rm -- "$work/suite"
        # Replay the whole test graph, including files larger than one
        # worker can parse. Snapshot equality is checked before emission.
        env -i "$work/Compile" --build-tests --list --std ../../std \
            "$work/reference.bin" "${sources[@]}" > "$work/discovery"
        env -i "$work/source-replay" "$work/discover.bin" "$work/source.bin" "$work/staged.bin" "$work/reference.bin"
        cmp "$work/reference.bin" "$work/staged.bin"
        env -i "$work/RunImage" --emit-tests "$work/staged.bin" "$work/suite"
        check_suite
        echo "Staged test image passed: $(wc -l < "$work/passed")"
        ;;
    direct)
        interpret_suite direct "$tools/Compile" --test --profile --std ../../std --coverage-threshold 100 \
            --coverage-source src --coverage-source ../vm/src "${sources[@]}"
        ;;
    saved)
        env -i "$tools/Compile" --build-tests --std ../../std --coverage-threshold 100 \
            --coverage-source src --coverage-source ../vm/src "$work/suite.bin" "${sources[@]}"
        interpret_suite saved "$tools/RunImage" "$work/suite.bin" --profile
        ;;
    parity)
        test -d "${TERLAN_SUITE_REPORTS:?Expected the current suite reports}"
        env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
            "$work/parity" tests/SuiteParity.terls
        env -i "$work/parity" "$TERLAN_SUITE_REPORTS"
        ;;
    *) exit 2 ;;
esac
