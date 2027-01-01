#!/usr/bin/env bash
# Use only the selected seed or the last verified VM and compiler image.
# All stages use the same relative source paths for reproducible bytes.
set -euo pipefail
staged=false
pack=false
for option in "$@"; do
    case "$option" in
        --staged) staged=true ;;
        --seed) pack=true ;;
        *) echo "Use compiler/build.sh [--staged] [--seed]" >&2; exit 2 ;;
    esac
done
seed=${TERLAN_SEED:-}
digest=${TERLAN_SEED_SHA256:-}
if [[ -n "$seed" ]]; then
    [[ -d "$seed" || -f "$seed" ]] || { echo "Invalid TERLAN_SEED" >&2; exit 2; }
    seed=$(realpath -- "$seed")
fi
cd compiler/frontend
mkdir -p _build/native
exec 9> _build/toolchain.lock
flock 9
stage=$(mktemp -d "$PWD/_build/build.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

# Stream members to fixed paths. The archive cannot choose paths or modes.
unpack_pair() {
    local file=$1 dir=$2 name
    mkdir "$dir"
    if ! tar -tzf "$file" | cmp -s <(printf '%s\n' RunImage compiler.bin) -; then
        echo "Expected exactly RunImage and compiler.bin in the seed archive." >&2
        exit 2
    fi
    for name in RunImage compiler.bin; do
        tar -xOzf "$file" -- "$name" > "$dir/$name"
        test -s "$dir/$name"
    done
    chmod 700 "$dir/RunImage"
}

# Verify the same private snapshot we will read.
if [[ -f "$seed" && "$seed" == *.tar.gz ]]; then
    if [[ ! "$digest" =~ ^[[:xdigit:]]{64}$ ]]; then
        echo "Set TERLAN_SEED_SHA256 to the trusted digest of the seed archive." >&2
        exit 2
    fi
    cp -- "$seed" "$stage/seed.tar.gz"
    (
        cd "$stage"
        printf '%s  seed.tar.gz\n' "$digest" | sha256sum --check --status || {
            echo "Seed archive SHA-256 mismatch." >&2
            exit 2
        }
        unpack_pair seed.tar.gz pair
    )
    seed="$stage/pair"
elif [[ -n "$digest" ]]; then
    echo "TERLAN_SEED_SHA256 requires a .tar.gz seed archive." >&2
    exit 2
elif [[ -f "$seed" && ! -x "$seed" ]]; then
    echo "Expected a native compiler executable or .tar.gz seed archive." >&2
    exit 2
fi

if [[ -z "$seed" || -d "$seed" ]]; then
    pair=${seed:-_build/native}
    if [[ ! -f "$pair/RunImage" || ! -x "$pair/RunImage" || ! -f "$pair/compiler.bin" ]]; then
        echo "Expected a trusted RunImage and compiler.bin in $pair or a native TERLAN_SEED executable." >&2
        exit 2
    fi
    seed="$stage/seed"
    env -i "$pair/RunImage" --emit-host "$pair/compiler.bin" "$seed"
fi

compile() {
    env -i "$1" --build --target linux-x86_64-host --std ../../std "$2" ../programs
}
# Use only the freshly built second generation to produce the trusted
# workers and their supervisor. All are private to this build. An error
# aborts the stage without falling back to an in-process parse.
compile_staged() {
    local compiler=$1 destination=$2 bootstrap=../programs/bootstrap
    env -i "$compiler" --build --std ../../std "$stage/discover.bin" \
        src ../vm/src "$bootstrap/Discover.terl"
    env -i "$compiler" --build --std ../../std "$stage/parser.bin" \
        src ../vm/src "$bootstrap/Parse.terl"
    env -i "$compiler" --build --target linux-x86_64-host --std ../../std \
        "$stage/driver" src ../vm/src "$bootstrap/host" "$bootstrap/Stage.terls"
    env -i "$stage/driver" "$stage/discover.bin" "$stage/parser.bin" --build --profile --target linux-x86_64-host --std ../../std \
        "$destination/RunImage" ../vm/src ../vm/scripts/RunImage.terls
    env -i "$stage/driver" "$stage/discover.bin" "$stage/parser.bin" --build --profile --std ../../std \
        "$destination/compiler.bin" ../programs
    rm -- "$stage/driver" "$stage/discover.bin" "$stage/parser.bin"
}
build_stage() {
    mkdir "$2"
    if [[ ${3:-false} == true ]]; then
        compile_staged "$1" "$2"
    else
        env -i "$1" --build --target linux-x86_64-host --std ../../std \
            "$2/RunImage" ../vm/src ../vm/scripts/RunImage.terls
        env -i "$1" --build --std ../../std "$2/compiler.bin" ../programs
    fi
    env -i "$2/RunImage" --emit-host "$2/compiler.bin" "$2/Compile"
}

# The transition compiler reads the new source with the old toolchain.
# After that, each generation loads its own image with its own rebuilt VM.
env -i "$seed" --build --target linux-x86_64-host --std ../../std \
    "$stage/transition" src ../vm/src ../programs/bootstrap/Build.terl
build_stage "$stage/transition" "$stage/second"
build_stage "$stage/second/Compile" "$stage/third" "$staged"
compile "$stage/third/Compile" "$stage/direct"
cmp "$stage/direct" "$stage/third/Compile"
for tool in Compile RunImage compiler.bin; do
    cmp "$stage/second/$tool" "$stage/third/$tool"
done
for tool in Compile RunImage; do
    readelf -lW "$stage/third/$tool" > "$stage/segments"
    readelf -dW "$stage/third/$tool" > "$stage/dynamic"
    if grep -Eq 'INTERP|RWE' "$stage/segments" || grep -q NEEDED "$stage/dynamic"; then
        echo "Unexpected interpreter, dependency or writable code in $tool" >&2
        exit 1
    fi
done
(
    cd "$stage/third"
    sha256sum Compile RunImage compiler.bin
    printf 'module smoke.Main. pub main(): Int -> 37.\n' > Main.terl
    env -i ./Compile --build --target linux-x86_64 direct Main.terl
    env -i ./RunImage --compiler-host compiler.bin --allow-create nested --allow-metadata nested -- \
        --build --target linux-x86_64 nested Main.terl
    cmp direct nested
    env -i ./direct | grep -qx 37
    env -i ./Compile --build portable Main.terl
    # Let the VM finish writing its summary before checking the result.
    env -i ./RunImage portable > portable.log
    grep -Fxq 'main = 37' portable.log
)
# Exercise the same archive consumer as a first-time build. The fresh
# source tree has no installed tools, previous outputs or Git metadata.
verify_seed() {
    local file=$1 clean="$stage/recovery" digest tool
    digest=$(sha256sum < "$file")
    mkdir "$clean"
    tar -C ../.. --exclude=_build --exclude=.terlan -cf - compiler/{build,pack_seed}.sh \
        compiler/{frontend,vm,programs}/{src,terlan.toml} compiler/vm/scripts/RunImage.terls \
        compiler/programs/bootstrap std |
        tar -C "$clean" -xf -
    (
        cd "$clean"
        env -i PATH="$PATH" TERLAN_SEED="$file" TERLAN_SEED_SHA256="${digest%% *}" \
            bash compiler/build.sh
    )
    local rebuilt="$clean/compiler/frontend/_build/native"
    for tool in Compile RunImage compiler.bin; do
        cmp "$stage/third/$tool" "$rebuilt/$tool"
    done
    bash ../pack_seed.sh "$rebuilt" > "$clean/rebuilt.tar.gz"
    cmp "$file" "$clean/rebuilt.tar.gz"
    echo "Verified clean recovery of the compiler, VM, image and seed archive"
}

archive=terlan-seed-linux-x86_64.tar.gz
if [[ $pack == true ]]; then
    bash ../pack_seed.sh "$stage/third" > "$stage/$archive"
    verify_seed "$stage/$archive"
elif [[ -e "_build/$archive" ]] && { ! cmp -s "$stage/third/RunImage" _build/native/RunImage ||
        ! cmp -s "$stage/third/compiler.bin" _build/native/compiler.bin; }; then
    rm -f -- "_build/$archive"
fi
for tool in RunImage compiler.bin Compile; do
    mv -fT "$stage/third/$tool" "_build/native/$tool"
done
if [[ $pack == true ]]; then
    mv -fT "$stage/$archive" "_build/$archive"
    (cd _build && sha256sum "$archive")
fi
