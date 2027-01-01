#!/usr/bin/env bash
# Keep the fixture and all negative controls in separate source trees.
set -euo pipefail
source compiler/proof/inputs.sh
modules+=(compiler/proof/OwnerTest.terls)
forge=tests/fixtures/proof/ForgeOwner.terl
rc=0
"$tools/Compile" --test --std std compiler/frontend/src compiler/vm/src compiler/proof/src "$forge" \
    >"$tmp/forge" 2>&1 || rc=$?
cat "$tmp/forge"
[[ $rc == 80 ]]
grep -Fq 'ForgeOwner.terl:5:31 [lower.call]' "$tmp/forge"

"$tools/Compile" --build --target linux-x86_64-host --std std "$tmp/check" "${modules[@]}"
"$tools/Compile" --build --std std "$tmp/check.bin" "${modules[@]}"
vm=$(digest "$tools/RunImage")
sha256sum "$tools"/{Compile,compiler.bin,RunImage} "$tmp/check" "$tmp/check.bin"

for variant in dead dead_nested unused spare helper forward shadow dependency threshold payload raw nested; do
    cp -R "$fixture" "$tmp/$variant"
    owner=$tmp/$variant/admission/Positive.terl
    client=$tmp/$variant/admission/PositiveTest.terl
    case $variant in
        dead|raw) method='pub unchecked(value: Int): Positive -> value.' ;;
        unused) method='hidden(value: Int): Int -> value.' ;;
        spare|forward) method='pub unchecked(value: Int): Result[Positive, Int] -> Positive(value).' ;;
        helper) method='pub unchecked(value: Int): Result[Positive, Int] -> admit(value).' ;;
        dead_nested|nested) method='pub unchecked(value: Int): Result[Positive, Int] -> Ok(0).' ;;
        dependency)
            printf 'module admission.Extra.\npub type Token.\n' >"$tmp/$variant/admission/Extra.terl"
            sed -i '1iimport admission.Extra.{Token}.' "$owner"
            continue ;;
        shadow)
            sed -i '/value <= 0 -> Err(value);/a\            value < 0 -> Ok(Positive(0));' "$owner"
            continue ;;
        threshold)
            sed -i 's/value <= 0/value < 1/' "$owner"
            continue ;;
        payload)
            sed -i 's/Ok(Positive(value))/Ok(Positive(0))/' "$owner"
            continue ;;
    esac
    printf '\n%s\n' "$method" >>"$owner"
    case $variant in
        forward|helper|raw|nested)
            sed -i 's/{Positive, admit}/{Positive, admit, unchecked}/' "$client"
            result='unchecked(1)'
            if [[ $variant == raw ]]; then result='Ok(unchecked(0))'; fi
            printf '\n@test\npub new_path(): Bool -> %s == admit(1).\n' "$result" >>"$client" ;;
    esac
done

completed=()
check_sites() {
    local mode=$1 root=$2 image=$3
    local sources before binary=$tmp/check
    sources=$(snapshot "$root")
    before=$(digest "$image")
    local -a command=("$binary")
    if [[ $runner == image ]]; then
        binary=$tmp/check.bin
        command=("$tools/RunImage" "$binary" --)
    fi
    echo "owner producer=$runner mode=$mode sources=$sources image=$before"
    if ! timeout 90s "${command[@]}" "$mode" "$root" std "$image" "$producer" \
        "$(digest "$binary")" "$vm" "$sources" "$import_id" "$before" >"$tmp/out" 2>&1 ||
        [[ $(grep -Fxc 'owner checks passed' "$tmp/out") != 1 ]]; then
        cat "$tmp/out" >&2
        exit 1
    fi
    cat "$tmp/out"
    if [[ $runner == image ]]; then
        require_execution "$tmp/out" "owner/$mode"
    fi
    if [[ $mode == damage ]]; then grep -Fxq 'unchecked route input=0 payload=0 rejected' "$tmp/out"; fi
    [[ "$before" == "$(digest "$image")" && "$sources" == "$(snapshot "$root")" ]]
    completed+=("$runner/$mode")
}

for runner in native image; do
    if [[ $runner == native ]]; then producer=$(digest "$tools/Compile")
    else producer=$(digest "$tools/compiler.bin"); fi
    original=$tmp/$runner-original.bin
    for mode in original unused spare helper forward shadow dependency threshold payload; do
        root=$tmp/$mode
        if [[ $mode == original ]]; then root=$fixture; fi
        artifact=$tmp/$runner-$mode.bin
        build_image "$root" std "$artifact"
        case $mode in
            unused|spare) cmp "$original" "$artifact" ;;
            helper|forward|shadow|threshold|payload) if cmp -s "$original" "$artifact"; then exit 1; fi ;;
        esac
        if [[ $mode != payload ]]; then
            count=2
            if [[ $mode == forward || $mode == helper ]]; then count=3; fi
            "$tools/RunImage" "$artifact" >"$tmp/runtime" 2>&1
            require_execution "$tmp/runtime" "owner/$runner/$mode" "$count"
            grep '^executed=' "$tmp/runtime"
        fi
        check_sites "$mode" "$root" "$artifact"
    done
    check_sites damage "$fixture" "$original"
    # A raw value is rejected at link time even if the body would never
    # appear in the image. Compare both producer and reachability pairs.
    for mode in dead dead_nested raw nested; do
        rejected=$tmp/$runner-$mode.bin
        rc=0
        # Run the compiler directly to distinguish a rejected build from
        # a missing file or an unexpected process exit.
        command=("$tools/Compile")
        if [[ $runner == image ]]; then
            command=("$tools/RunImage" "$tools/compiler.bin" --allow-create "$rejected" --)
        fi
        timeout 90s "${command[@]}" --build-tests --std std "$rejected" "$tmp/$mode" \
            >"$tmp/diagnostic" 2>&1 || rc=$?
        cat "$tmp/diagnostic"
        if [[ $rc != 80 || -e $rejected ]]; then
            echo "owner/$runner/$mode expected rejection without an image, got exit $rc" >&2
            exit 1
        fi
        if [[ $runner == image ]]; then require_execution "$tmp/diagnostic" "owner/$mode" 1 rejection; fi
        line=$(wc -l <"$tmp/$mode/admission/Positive.terl")
        issue=$tmp/$runner-$mode.issue
        grep -F "Positive.terl:$line:" "$tmp/diagnostic" | grep -F '[lower.type]' |
            sed 's|^.*/admission/Positive\.terl:|Positive.terl:|' >"$issue"
        [[ $(wc -l <"$issue") == 1 ]]
        if [[ $runner == image ]]; then cmp "$tmp/native-$mode.issue" "$issue"; fi
        completed+=("$runner/$mode")
    done
    cmp "$tmp/$runner-dead.issue" "$tmp/$runner-raw.issue"
    cmp "$tmp/$runner-dead_nested.issue" "$tmp/$runner-nested.issue"
done
[[ "$source_id" == "$(snapshot "$fixture")" && "$import_id" == "$(snapshot std)" ]]
[[ "$inputs" == "$(checker_inputs)" ]]
printf '%s\n' {native,image}/{original,unused,spare,helper,forward,shadow,dependency,threshold,payload,damage,dead,dead_nested,raw,nested} >"$tmp/required"
printf '%s\n' "${completed[@]}" | diff -u "$tmp/required" -
echo "owner cases=${#completed[@]}"
