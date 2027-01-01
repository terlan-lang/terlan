#!/usr/bin/env bash
# Build the release controller, platform verifier and package consumer from the same toolchain.
# Running or exporting a tool must fail if either inputs or outputs drift.
set -euo pipefail
build=compiler/frontend/_build
tools=$build/native
base=scripts/self_validation
case ${1:-} in
    build|run)
        name=promotion
        dir=target/self-validation/release-promotion
        package=$base/release_promotion
        script=ReleasePromotion ;;
    build-matrix|run-matrix|export-matrix|verify-matrix)
        name=matrix
        dir=target/self-validation/tvm-aot-platform-matrix
        package=$base/tvm_aot_platform_matrix
        script=TvmAotPlatformMatrix ;;
    build-consumer|run-consumer|verify-consumer)
        name=consumer
        dir=target/self-validation/tvm-package-install-consumer ;;
    *) exit 2 ;;
esac
mode=${1%%-*}
shift
if [[ $name == consumer ]]; then
    sources=("$base"/TvmPackageInstallConsumer{.terls,Main.terl})
else
    sources=("$package/scripts/$script.terls" "$package/src" "$base/release_reports/src")
fi
exec 6< "$build/toolchain.lock"
flock -s 6
for path in target target/self-validation "$dir"; do
    [[ ! -L "$path" ]]
    if [[ $mode == build ]]; then mkdir -p "$path"; fi
    [[ -d "$path" ]]
done
exec 5< "$dir"
if [[ $mode == build ]]; then flock 5; else flock -s 5; fi

inputs() {
    sha256sum "$tools"/{Compile,RunImage,compiler.bin} scripts/ci/release_promotion.sh || return 1
    if [[ $name == consumer ]]; then
        sha256sum compiler/programs/inputs/release_validation/Main.terl || return 1
    fi
    find std "${sources[@]}" -type f \( -name '*.terl' -o -name '*.terls' \) -print0 |
        LC_ALL=C sort -z | xargs -0 sha256sum
}
current() {
    local observed recorded
    [[ -f $dir/receipt && ! -L $dir/receipt && -f $dir/$name && -x $dir/$name && ! -L $dir/$name &&
       -f $dir/$name.bin && -s $dir/$name.bin && ! -L $dir/$name.bin ]] || return 1
    observed=$({ inputs && (cd "$dir" && sha256sum "$name.bin" "$name"); } | sha256sum) || return 1
    recorded=$(sha256sum < "$dir/receipt") || return 1
    [[ $observed == "$recorded" ]]
}
if [[ $mode != build ]]; then
    current || { echo "release $name tools missing or stale" >&2; exit 1; }
    if [[ $mode == verify ]]; then exit 0; fi
    if [[ $mode == run ]]; then
        if [[ $name == consumer ]]; then
            exec env -i TERLAN_BOOTSTRAP_COMPILER="$PWD/$tools/Compile" TERLAN_BOOTSTRAP_VM="$PWD/$tools/RunImage" "$dir/$name" "$@"
        fi
        # A preparation owner may launch the saved image or the native
        # installer probe. Keep the corresponding verifier locked until exit.
        if [[ $name == promotion ]]; then
            matrix=target/self-validation/tvm-aot-platform-matrix
            case ${1:-} in
                prepare-staged-distribution|preparation-staged-distribution-self-test)
                    [[ ${2:-} == "$matrix/matrix" ]] ;;
                prepare-platform-contract|prepare-release-reports|prepare-local-reports|prepare-multicore-release-record|prepare-aot-release-record|preparation-contract-self-test)
                    [[ ${2:-} == "$tools/RunImage" && ${3:-} == "$matrix/matrix.bin" ]] ;;
                *) exec "$dir/$name" "$@" ;;
            esac
            exec 4< "$matrix"
            flock -s 4
            bash scripts/ci/release_promotion.sh verify-matrix
        fi
        exec "$dir/$name" "$@"
    fi
    # Keep both the toolchain and verifier locked until the copy is complete.
    [[ ! -L target/quality ]]
    mkdir -p target/quality
    prefix=target/quality/tvm-aot-platform-matrix-verifier
    install -m 0644 -T "$dir/matrix.bin" "$prefix.bin"
    install -m 0644 -T "$dir/receipt" "$prefix.bin.inputs.sha256"
    cmp "$dir/matrix.bin" "$prefix.bin"
    cmp "$dir/receipt" "$prefix.bin.inputs.sha256"
    exit 0
fi
if current; then exit 0; fi
work=$(mktemp -d "$dir/build.XXXXXXXX")
trap 'rm -r -- "$work"' EXIT
inputs > "$work/receipt"
env -i "$tools/Compile" --build --std std "$work/$name.bin" "${sources[@]}"
env -i "$tools/RunImage" --emit-host "$work/$name.bin" "$work/$name"
inputs | cmp - "$work/receipt"
(cd "$work" && sha256sum "$name.bin" "$name" >> receipt)
for file in "$name.bin" "$name" receipt; do mv -fT -- "$work/$file" "$dir/$file"; done
current
