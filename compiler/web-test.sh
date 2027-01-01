#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
tools=compiler/frontend/_build/native
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
work=$(mktemp -d compiler/frontend/_build/web.XXXXXXXX)
trap 'rm -r -- "$work"' EXIT
web=compiler/programs/inputs/web
driver=tools/web-toolchain/build-page.mjs
env -i "$tools/Compile" --build --std std "$work/page.bin" "$web/Page.terl"
env -i "$tools/RunImage" --emit-host "$work/page.bin" "$work/render"
env -i "$tools/Compile" --build --std std --target linux-x86_64-host "$work/direct" "$web/Page.terl"
cmp "$work/direct" "$work/render"
locale='en GB&v=wrong/%20λ'
build_page() {
    node "$driver" --asset "$web/hello.txt" "$work/render" "$web/app.ts" "$1" "$work/$2" "$locale"
}
build_page "$web/site.css" first
build_page "$web/site.css" second
diff -qr "$work/first" "$work/second"
cmp "$web/hello.txt" "$work/first/assets/hello.txt"
env -i "$tools/Compile" --build --std std "$work/site.bin" "$web/Site.terl"
env -i "$tools/RunImage" --emit-host "$work/site.bin" "$work/site"
(
    runner="$PWD/$tools/RunImage"
    cd "$work/second"
    env -i ../site | grep -Fxq true
    env -i "$runner" ../site.bin | grep -Fxq 'main = true'
    printf 'changed\n' > assets/hello.txt
    env -i "$runner" ../site.bin | grep -Fxq 'main = false'
    cp ../first/assets/hello.txt assets/hello.txt
    mv assets/site.css ../removed.css
    env -i ../site | grep -Fxq false
    mv ../removed.css assets/site.css
)
# A static input must never replace a bundle or another named asset.
for collision in "$web/site.css" "$web/hello.txt"; do
    if node "$driver" --asset "$web/hello.txt" --asset "$collision" \
            "$work/render" "$web/app.ts" "$web/site.css" "$work/collision" "$locale" 2> "$work/error"; then exit 1; fi
    grep -Fq 'EEXIST' "$work/error"
    test ! -e "$work/collision"
done
page="$work/first/index.html"
version=$(sed -nE 's|.*site\.js\?v=([a-f0-9]{64}).*|\1|p' "$page")
test "${#version}" = 64
grep -Fq "href=\"/assets/site.css?v=$version&amp;lang=en%20GB%26v%3Dwrong%2F%2520%CE%BB\"" "$page"
grep -Fq "src='/assets/site.js?v=$version' defer></script>" "$page"
grep -Fq 'data-locale="en GB&amp;v=wrong/%20λ"' "$page"
node "$work/first/assets/site.js" | grep -Fxq Terlan
grep -Eq 'body *\{ *margin: *0' "$work/first/assets/site.css"
grep -Eq 'main *\{ *display: *grid' "$work/first/assets/site.css"
printf 'body { margin: 1px; }\n' > "$work/changed.css"
build_page "$work/changed.css" changed
if grep -Fq "$version" "$work/changed/index.html"; then exit 1; fi
grep -Fq 'margin:1px' "$work/changed/assets/site.css"
printf 'const value: number = 42; console.log(value);\n' > "$work/changed.ts"
node "$driver" "$work/render" "$work/changed.ts" "$web/site.css" "$work/script" "$locale"
if grep -Fq "$version" "$work/script/index.html"; then exit 1; fi
node "$work/script/assets/site.js" | grep -Fxq 42
if node "$driver" "$work/render" "$web/app.ts" "$web/site.css" "$work/missing" 2> "$work/error"; then exit 1; fi
grep -Fq 'Empty page' "$work/error"
test ! -e "$work/missing"
if node "$driver" "$work/render" "$web/app.ts" "$work/changed.css" "$work/first" "$locale" 2> "$work/error"; then exit 1; fi
diff -qr "$work/first" "$work/second"
echo "Verified typed page, script and stylesheet for $version"
