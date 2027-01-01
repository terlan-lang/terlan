#!/usr/bin/env bash
# Generate from the authored files only. A stale parser must fail the check
# without overwriting the developer's checkout or seeding the next check.
set -euo pipefail
cd "$(dirname "$0")/../../tree-sitter-terlan"
root=$PWD
cli="$root/node_modules/.bin/tree-sitter"
version=$(node -p 'require("./package-lock.json").packages["node_modules/tree-sitter-cli"].version')
[[ $("$cli" --version) == "tree-sitter $version "* ]]
work=$(mktemp -d)
trap 'rm -r -- "$work"' EXIT
mkdir -p "$work/src" "$work/test"
cp grammar.js package.json "$work"
cp src/scanner.c "$work/src"
node scripts/sql_identifier_ranges.js > "$work/src/sql_identifier_ranges.h"
cp -R test/corpus "$work/test"
cd "$work"
export HOME="$work" XDG_CACHE_HOME="$work/cache"
"$cli" generate --no-bindings
diff -qr "$root/src" src
"$cli" test
