#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
    printf 'usage: %s <terlc> <output-directory>\n' "$0" >&2
    exit 2
fi

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
compiler=$(realpath "$1")
output=$(realpath -m "$2")
cache="${output}.cache"
stage="${output}.source"

mkdir -p "$cache"
rm -rf -- "$stage"
mkdir -p "$stage/src/self_host"
cp "$root/compiler/self_host/terlan.toml" "$stage/"
cp "$root"/compiler/self_host/src/self_host/*.terl "$stage/src/self_host/"
cp "$root/compiler/self_host/entry/SemanticDevelopmentMain.terl" "$stage/src/self_host/Main.terl"

cd "$root"
"$compiler" --incremental build "$stage" --target terlan-vm --out-dir "$output" --cache-dir "$cache"
