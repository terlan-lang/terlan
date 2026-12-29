#!/usr/bin/env bash
# Native test discovery and entry selection belong to the compiler.
set -euo pipefail
cd compiler/frontend
exec 9> _build/toolchain.lock
flock -s 9
work=$(mktemp -d "$PWD/_build/tests.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
tools=_build/native
sources=(src ../vm/src tests ../vm/tests)
check_suite() {
    awk '$1 == "test" {print $2}' "$work/discovery" | sort > "$work/expected"
    test -s "$work/expected"
    env -i "$work/suite" | tee "$work/results"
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
    env -i "$tools/Compile" --build-tests --std "${standard:-../../std}" "$work/std.bin" "${roots[@]}"
    env -i "$tools/RunImage" --emit-tests "$work/std.bin" "$work/suite"
    check_suite
    rm -- "$work/suite" "$work/std.bin"
}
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
    for size in 0 55 56 63 64 65 16383 16384 16385; do
        truncate -s "$size" "$size"
    done
    truncate -s 33554433 large
    check_std_suite 18 "$standard"/crypto/{Sha256,Hash}.terl -- "$standard/crypto/Sha256Test.terl" "$source"
    env -i "$tools/Compile" --test --profile --std "$standard" "$source" > direct 2>&1
    env -i "$tools/Compile" --build-tests --std "$standard" saved.bin "$source"
    env -i "$tools/RunImage" saved.bin --profile > saved 2>&1
    for mode in direct saved; do
        grep -q '^executed=6 failed=0 .* trapped_steps=0 .* unmetered=0$' "$mode"
        grep -q 'larger_than_guest_heap .* allocated_bytes=112 ok=true$' "$mode"
        grep -q ' read_bytes=33554433 ' "$mode"
        awk '/ host_steps=.* ok=true$/ {print $(NF-6),$(NF-2),$(NF-1)}' "$mode" > "$mode.charges"
        test "$(wc -l < "$mode.charges")" = 6
    done
    cmp direct.charges saved.charges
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
    env -i TMPDIR="$root/missing" "$tools/RunImage" temp.bin --allow-temporary A.b-2_x \
        -- absent | grep -Fx 'main = true'
    test -z "$(ls -A "$root")"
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
    local runner=("$tools/RunImage" "$tools/compiler.bin")
    env -i TERLAN_CONTEXT=δ "${runner[@]}" "${grant[@]}" -- --run "${grant[@]}" --std "$standard" Main.terl | grep -Fx 'Main.terl main = true'
    env -i TERLAN_CONTEXT=δ "${runner[@]}" -- --run "${grant[@]}" --std "$standard" Main.terl | grep -Fx 'Main.terl main = false'
    env -i TERLAN_CONTEXT=δ "${runner[@]}" "${grant[@]}" -- --run --std "$standard" Main.terl | grep -Fx 'Main.terl main = false'
)
# Compile inside the VM under its normal instruction and allocation limits.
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
)
# Execute the same command sources in both interpreters and both emitted
# suites. Only the two interpreter invocations may acquire a launch grant.
check_child_commands() (
    local tools="$PWD/$tools" standard="$PWD/../../std"
    local source="$standard/system/CommandTest.terl" mode
    local vm="$PWD/../vm" flags outer inner
    mkdir "$work/children"
    cd "$work/children"
    env -i "$tools/Compile" --build-tests --list --std "$standard" \
        --target linux-x86_64-tests "$work/suite" "$source" > "$work/discovery"
    check_suite
    test "$(wc -l < "$work/passed")" = 19
    env -i "$tools/Compile" --build-tests --std "$standard" suite.bin "$source"
    env -i "$tools/RunImage" --emit-tests suite.bin replay
    cmp "$work/suite" replay
    mv replay "$work/suite"
    check_suite
    rm -- "$work/suite"
    env -i "$tools/Compile" --test --allow-process --std "$standard" "$source" > direct 2>&1
    env -i "$tools/RunImage" suite.bin --allow-process > saved 2>&1
    for mode in direct saved; do
        grep -q '^executed=19 failed=0 .* trapped_steps=0 .* unmetered=0$' "$mode"
        awk '/ = ok$/ {print $(NF-2)}' "$mode" | sort | cmp - "$work/expected"
    done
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
run_native_suite() {
    local compiler=$1
    env -i "$compiler" --build-tests --target linux-x86_64-tests --list \
        --coverage-source src --coverage-source ../vm/src --coverage-threshold 100 \
        --std ../../std "$work/suite" "${sources[@]}" > "$work/discovery"
    check_suite
    # Repeat the same assertions without a prepared standard library.
    env -i "$work/suite" --cold-library > "$work/cold"
    local name
    for name in scalar text map project list indexing reflection float bytes results booleans options units directories files \
        bit_strings generators ranges objects file_bytes file_digest effects task_mail mailboxes assertions \
        list_ranges arguments file_clock yielding_tasks yielding_json json_effects list_memory timed_tasks cancellation waiting processes conditions console list_files isolation; do
        grep -qx "cold_library=$name" "$work/cold"
    done
    awk '/^[0-9]+ [A-Za-z0-9_]+ = ok$/ {print $2}' "$work/cold" | sort | cmp - "$work/expected"
}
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
    env -i "$tools/Compile" --build-tests "$work/slices.bin" "$work/Slices.terl"
    for mode in direct saved; do
        status=0
        if [[ $mode == direct ]]; then
            env -i "$tools/Compile" --test --profile --coverage-threshold 100 "$work/Slices.terl" \
                > "$work/$mode.out" 2> "$work/$mode.err" || status=$?
            grep -Fxq 'coverage declarations=10 covered=10 percent=100 threshold=100' "$work/$mode.err"
        else
            env -i "$tools/RunImage" "$work/slices.bin" --profile \
                > "$work/$mode.out" 2> "$work/$mode.err" || status=$?
        fi
        test "$status" = 80
        test "$(grep -Fc '[exec.fuel]' "$work/$mode.err")" = 8
        test "$(grep -c ' host_steps=[1-9]' "$work/$mode.err")" = 9
        grep -q 'survived = ok$' "$work/$mode.out"
        grep -Eq '^executed=9 failed=8 completed_steps=1 execute_ns=[0-9]+ trapped_steps=8000000 allocated_bytes=0 unmetered=0$' "$work/$mode.out"
    done
}
check_coverage_merge() {
    # Insert 40 disjoint source namespaces, then repeatedly exercise the
    # last four. A flat pair search spends the host's collection allowance
    # scanning earlier modules even though the same hits are already known.
    local dir="$work/coverage" i j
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
        > "$work/merge.out" 2> "$work/merge.err"
    grep -Fxq 'coverage declarations=3665 covered=3665 percent=100 threshold=100' "$work/merge.err"
    grep -Eq '^executed=1064 failed=0 .* trapped_steps=0 .* unmetered=0$' "$work/merge.out"
}
# Exercise the saved compiler inside the rebuilt interpreter. Its only
# write grants are the exact destinations of the two build attempts.
check_interpreted_compiler() {
    local status=0
    local cases=("$work/Check.terl" "$work/Item.terl" "$work/Contract.terl")
    local guest=("$tools/RunImage" "$tools/compiler.bin")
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
    local src="$work/Conditional.terl" status target
    local guest=("$tools/RunImage" "$tools/compiler.bin")
    cat > "$src" <<'TERLAN'
module example.Conditional.
pub main(): Bool ->
    let first = if { true -> 7; true -> 8; _ -> 1 div 0 };
    let last = if { false -> 1 div 0; _ -> 9 };
    first == 7 and last == 9.
TERLAN
    env -i "$tools/Compile" --build "$work/choice.bin" "$src"
    env -i "${guest[@]}" --allow-create "$work/guest-choice.bin" -- --build "$work/guest-choice.bin" "$src"
    cmp "$work/choice.bin" "$work/guest-choice.bin"
    env -i "$tools/RunImage" "$work/choice.bin" | grep -Fx 'main = true'
    for guard in 'false -> 7' 'true -> 7' '_ -> 7; true -> 8' '_ -> 7; _ -> 8'; do
        printf 'module example.Conditional. pub main(): Int -> if { %s }.\n' "$guard" > "$src"
        for target in native guest; do
            status=0
            local command=("$tools/Compile")
            if [[ $target == guest ]]; then command=("${guest[@]}" --allow-create "$work/partial.bin" --); fi
            env -i "${command[@]}" --build "$work/partial.bin" "$src" > "$work/partial.log" 2>&1 || status=$?
            test "$status" = 80
            test ! -e "$work/partial.bin"
            grep -F '[lower.condition]' "$work/partial.log" > "$work/$target-condition"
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
    env -i "$tools/Compile" --test --profile "$src" > "$work/chain.direct" 2>&1
    env -i "$tools/Compile" --build-tests "$work/chain.bin" "$src"
    env -i "$tools/RunImage" "$work/chain.bin" --profile > "$work/chain.saved" 2>&1
    for mode in direct saved; do
        grep -q '^executed=2 failed=0 ' "$work/chain.$mode"
        awk '/ host_steps=.* ok=true$/ {print $(NF-6),$(NF-2),$(NF-1)}' "$work/chain.$mode" > "$work/chain.$mode.cost"
        test "$(wc -l < "$work/chain.$mode.cost")" = 2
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
    env -i "$work/project-roots" "$graph/app" "$work/joined.bin"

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
    env -i "$tools/Compile" --build --std ../../std "$work/rejected.bin" "$work/Negative.terl" \
        > "$work/rejected" 2>&1 || status=$?
    test "$status" = 80
    grep -Fq "[$expected]" "$work/rejected"
    test ! -e "$work/rejected.bin"
}
check_guest_replay() {
    # Semantic descriptors cannot be forged from their storage. The
    # operand must still resolve even if its descriptor is known.
    check_build_rejection lower.type '' 'pub main(): Bool -> type_of(1) == 1.'
    check_build_rejection lower.type '' 'pub main(): Bool -> type_of(1) == {0, 2}.'
    check_build_rejection lower.type '' 'pub main(): Bool -> is_type(1, Missing).'
    check_build_rejection lower.call '' 'pub main(): Bool -> type_of(unknown(1)) == Int.'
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
    check_build_rejection lower.type 'import std.test.Gen.{int_range}.' \
        'pub main(): Bool -> int_range(1, 3).for_all((value: String) -> value == "").'
    check_build_rejection lower.type 'import std.core.Task.' 'pub main(): Task[Bool] -> Task.spawn(() -> 7).'
    check_build_rejection lower.type 'import std.core.Task.' 'pub main(): Task[Bool] -> Task.deferred[Bool](() -> 7).'
    check_build_rejection lower.type 'import std.core.Task.' 'pub main(): Task[Int] -> Task.spawn((a: Int) -> a).'
    check_build_rejection effect.pure 'import std.core.Task.' '@pure pub main(): Task[Int] -> Task.spawn(() -> 7).'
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

    for suite in ../programs/tests/{tasks,mail} ../../std/core/TaskTest.terl \
        ../../std/encoding/{Base64,Base64Property}Test.terl \
        ../../std/data/{JsonParse,JsonProjection,JsonProperty}Test.terl \
        ../../std/regex/{Regex,RegexEngine,RegexProperty}Test.terl \
        ../../std/core/StringRangeTest.terl \
        ../../std/io/{Path,PathProperty}Test.terl \
        ../../std/crypto/Sha256Test.terl ../../std/range/RangeTest.terl ../../std/collections/ListTest.terl \
        ../../std/range/RangePropertyTest.terl ../../std/test/{Property,PropertyDistribution,StatefulProperty}Test.terl \
        ../../std/collections/EnumerableTest.terl ../../tests/binary/BinaryProtocolHelperTest.terl \
        ../../tests/types/{KeyedPatternTest,LocalOwnerTest,NumberTest,OptionLayoutTest,TupleProjectionTest,ReceiverPositionTest,UnionPatternTest,ValuedProjectionTest}.terl; do
        env -i "$tools/Compile" --test --profile --std ../../std "$suite" > "$work/direct" 2>&1 || { tail -30 "$work/direct"; return 1; }
        env -i "$tools/Compile" --build-tests --std ../../std "$work/scheduled.bin" "$suite"
        env -i "$tools/RunImage" "$work/scheduled.bin" --profile > "$work/saved" 2>&1 || { tail -30 "$work/saved"; return 1; }
        rm -- "$work/scheduled.bin"
        case "$suite" in
            */tasks) count=21 ;;
            */mail) count=28 ;;
            */TaskTest.terl) count=8 ;;
            */LocalOwnerTest.terl) count=1 ;;
            */NumberTest.terl) count=5 ;;
            */UnionPatternTest.terl) count=6 ;;
            */Base64Test.terl) count=18 ;;
            */Base64PropertyTest.terl) count=4 ;;
            */JsonParseTest.terl) count=7 ;;
            */JsonProjectionTest.terl) count=3 ;;
            */JsonPropertyTest.terl) count=1 ;;
            */RegexTest.terl) count=14 ;;
            */RegexEngineTest.terl) count=20 ;;
            */RegexPropertyTest.terl) count=1 ;;
            */PathTest.terl) count=11 ;;
            */Sha256Test.terl) count=12 ;;
            */PathPropertyTest.terl) count=1 ;;
            */StringRangeTest.terl) count=17 ;;
            */RangeTest.terl) count=24 ;;
            */ListTest.terl) count=21 ;;
            */RangePropertyTest.terl|*/StatefulPropertyTest.terl) count=2 ;;
            */PropertyTest.terl) count=18 ;;
            */PropertyDistributionTest.terl) count=3 ;;
            */EnumerableTest.terl) count=14 ;;
            */BinaryProtocolHelperTest.terl|*/OptionLayoutTest.terl|*/TupleProjectionTest.terl) count=2 ;;
            */KeyedPatternTest.terl|*/ReceiverPositionTest.terl|*/ValuedProjectionTest.terl) count=3 ;;
        esac
        for mode in direct saved; do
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

check_project_replay() {
    local matrix count suite
    local project=../programs/inputs/edits
    env -i "$tools/Compile" --session --std ../programs/inputs/platform "$project" "$project" \
        > "$work/projects" 2>&1
    grep -Eq '^project=.* scans=0 parses=0 resolved_modules=0 linked_modules=0$' "$work/projects"
    for suite in generics:94 records:9 traits:21 tasks:21 mail:28 overloads:23; do
        matrix="../programs/tests/${suite%:*}"
        count=${suite#*:}
        env -i "$tools/Compile" --session-tests --std ../../std "$matrix" "$matrix" \
            > "$work/matrix" 2>&1
        grep -Eq ' lowered_bodies=0 reused_bodies=[1-9][0-9]* program_reused=true$' "$work/matrix"
        test "$(grep -c "^executed=$count failed=0 " "$work/matrix")" = 2
        # A cache hit must still run every entry and charge the same amount of work.
        awk '/^executed=/ {print $3, $5, $6, $7}' "$work/matrix" | uniq -c | grep -Eq '^ +2 completed_steps=[1-9]'
    done
    env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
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
        {
            echo 'module frontend.StressTest.'
            for ((i=1; i<=128; i++)); do
                echo "@test pub extra_$i(): Bool -> $i == $i."
            done
        } > tests/frontend/StressTest.terl
        env -i "$work/project-replay" revised.bin
        env -i "$compiler" --build-tests --list --std ../../std fresh.bin src ../vm/src tests > discovered
        test "$(grep -c '^test extra_[0-9][0-9]*$' discovered)" = 128
        cmp fresh.bin revised.bin
    )
}

case "${1:-}" in
    image)
        check_interpreted_compiler
        check_conditionals
        check_long_conditions
        check_large_index
        check_isolation
        check_coverage_merge
        check_guest_replay
        check_std_suite 24 ../../std/encoding/Base64.terl -- \
            ../../std/encoding/{Base64,Base64Property}Test.terl ../programs/inputs/encoding/Base64ScaleTest.terl
        check_file_digests
        check_file_tree
        check_directory_links
        check_temporary_directories
        check_host_identity
        check_process_context
        check_receiver_demand
        check_repository
        check_child_commands
        check_std_suite 2 ../../std/system/Environment.terl -- ../../std/system/EnvironmentTest.terl
        check_std_suite 17 ../../std/core/StringSearch.terl -- ../../std/core/StringRangeTest.terl
        check_std_suite 24 ../../std/range/Range.terl -- ../../std/range/RangeTest.terl
        check_std_suite 21 ../../std/collections/List.terl -- ../../std/collections/ListTest.terl
        check_std_suite 35 ../../std/regex/{Regex,Pattern,Program,CharacterData}.terl -- \
            ../../std/regex/{Regex,RegexEngine,RegexProperty}Test.terl
        check_std_suite 12 ../../std/io/Path.terl -- ../../std/io/{Path,PathProperty}Test.terl
        check_programs
        check_library_reuse
        check_command_replay
        check_import_formatting
        check_project_replay
        check_package_namespaces
        env -i "$tools/Compile" --build-tests --list --std ../../std \
            "$work/suite.bin" "${sources[@]}" > "$work/discovery"
        env -i "$tools/RunImage" --emit-tests "$work/suite.bin" "$work/suite"
        check_suite
        echo "Saved image AOT tests passed: $(wc -l < "$work/passed")"
        ;;
    native)
        run_native_suite "$tools/Compile"
        # Check that a trap cannot suppress the following test or yield a green suite.
        cat > "$work/Failures.terl" <<'TERLAN'
module probe.Failures.
@test pub rejected(): Bool -> false.
@test pub trapped(): Bool -> 1 div 0 == 1.
@test pub survived(): Bool -> true.
TERLAN
        env -i "$tools/Compile" --build-tests --target linux-x86_64-tests "$work/fail" "$work/Failures.terl"
        status=0
        env -i "$work/fail" > "$work/probe" || status=$?
        test "$status" = 80
        printf '0 rejected = failed\n0 trapped = failed\n0 survived = ok\n' | cmp - "$work/probe"
        # Duplicate calls count once. Unreachable bodies still count in the denominator.
        cat > "$work/Trial.terl" <<'TERLAN'
module probe.Trial.
shared(): Bool -> true.
unused(): Bool -> false.
@test pub first(): Bool -> shared().
@test pub second(): Bool -> shared().
TERLAN
        for threshold in 75 76; do
            env -i "$tools/Compile" --build-tests --target linux-x86_64-tests \
                --coverage-threshold "$threshold" "$work/trial$threshold" "$work/Trial.terl"
            status=0
            env -i "$work/trial$threshold" > "$work/out" 2> "$work/err" || status=$?
            if [[ "$threshold" == 75 ]]; then test "$status" = 0; else test "$status" = 80; fi
            grep -Fxq "coverage declarations=4 threshold=$threshold covered=3" "$work/out"
            grep -Fq ' name=unused ' "$work/err"
        done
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
        env -i "$tools/Compile" --build-tests "$work/tests.bin" "$work/Failures.terl"
        for invalid in "$work/tests.bin" "$work/occupied"; do
            if env -i "$tools/RunImage" --emit-host "$invalid" "$work/bad" 2> "$work/refused"; then exit 1; fi
            test ! -e "$work/bad"
        done
        if env -i "$tools/RunImage" --emit-tests "$work/command.bin" "$work/bad" 2> "$work/refused"; then exit 1; fi
        test ! -e "$work/bad"
        env -i "$tools/RunImage" --emit-tests "$work/tests.bin" "$work/replay"
        status=0
        env -i "$work/replay" > "$work/replayed" || status=$?
        test "$status" = 80
        cmp "$work/probe" "$work/replayed"
        echo "Native tests passed: $(wc -l < "$work/passed")"
        ;;
    sources)
        env -i "$tools/Compile" --build --target linux-x86_64-host --std ../../std \
            "$work/source-replay" src ../vm/src tests/SourceReplay.terls
        env -i "$tools/Compile" --build --std ../../std "$work/source.bin" \
            src ../vm/src ../programs/inputs/prepared/Source.terl
        env -i "$work/source-replay" "$work/source.bin" "$work/compiler.bin"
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
        env -i "$work/source-replay" "$work/source.bin" "$work/staged.bin" "$work/reference.bin"
        cmp "$work/reference.bin" "$work/staged.bin"
        env -i "$work/RunImage" --emit-tests "$work/staged.bin" "$work/suite"
        check_suite
        echo "Staged test image passed: $(wc -l < "$work/passed")"
        ;;
    direct)
        env -i "$tools/Compile" --test --std ../../std --coverage-threshold 100 \
            --coverage-source src --coverage-source ../vm/src "${sources[@]}"
        ;;
    saved)
        env -i "$tools/Compile" --build-tests --std ../../std "$work/suite.bin" "${sources[@]}"
        env -i "$tools/RunImage" "$work/suite.bin"
        ;;
    *) exit 2 ;;
esac
