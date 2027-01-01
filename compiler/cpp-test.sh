#!/usr/bin/env bash
# Only this adapter test uses rustc. The standalone compiler emits all sources.
set -euo pipefail
cd "$(dirname "$0")/.."
tools=${1:-"$PWD/compiler/frontend/_build/native"}
if [[ "$tools" -ef compiler/frontend/_build/native ]]; then
    exec 9<compiler/frontend/_build/toolchain.lock
    flock -s 9
fi
work=$(mktemp -d "${TMPDIR:-/tmp}/terlan-cpp.XXXXXXXX")
trap 'rm -r -- "$work"' EXIT
inputs=compiler/programs/inputs/bindings
manifest=$inputs/Nullable.json
dest=$work/generated
guest=$work/guest
env -i "$tools/Compile" bind cpp --manifest "$manifest" --out "$dest"
allow=()
for path in src/demo/Api.terl terlan.toml native/terlan-vm.catalog native/rust/src/null_failure.rs; do
    allow+=(--allow-create "$guest/$path")
done
env -i "$tools/RunImage" --compiler-host "$tools/compiler.bin" "${allow[@]}" -- \
    bind cpp --manifest "$manifest" --out "$guest"
diff -r "$dest" "$guest"
cp "$inputs/NullableWorker.rs" "$dest/native/rust/src/main.rs"
rustc --edition 2021 -D warnings "$dest/native/rust/src/main.rs" -o "$work/helper"
cat > "$work/Main.terl" <<'TERLAN'
import demo.Api.
import std.core.Result.{Err, Ok}.
module app.Main.
pub main(): Bool ->
    when {
        Err(first) <- Api.make(0);
        true <- first.message == "Empty frame";
        Err(second) <- Api.make(0);
        true <- second.message == "Bad \"frame\"";
        Err(last) <- Api.make(0);
        true <- last.message == "Unknown failure";
        Ok(frame) <- Api.make(1)
    } else { _ -> false };
    let changed = frame.adjust(1.5);
    let _release = frame.dispose();
    changed.
TERLAN
sources=("$work/Main.terl" "$dest/src")
grant=(--allow-native "$dest/native/terlan-vm.catalog" "$work/helper")
env -i "$tools/Compile" --run --std std "${grant[@]}" "${sources[@]}" | grep -F 'main = true'
env -i "$tools/Compile" --build --std std "$work/main.bin" "${sources[@]}"
env -i "$tools/RunImage" "$work/main.bin" "${grant[@]}" | grep -Fx 'main = true'
env -i "$tools/Compile" --build --std std --target linux-x86_64-host --native-runtime compiler/vm/src \
    "${grant[@]}" "$work/app" "${sources[@]}"
env -i "$work/app" "${grant[@]}" -- | grep -Fx true
