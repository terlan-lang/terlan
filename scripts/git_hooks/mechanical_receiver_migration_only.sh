#!/usr/bin/env bash
# Recognize exact constructor receiver migrations without hiding semantic edits.
set -euo pipefail
base=$1
path=$2
terlc=$3
case "$path" in
  *.terl|*.terli|*.terls) ;;
  *) exit 1 ;;
esac
test -f "$path"
mkdir -p target
temporary=$(mktemp -d "$PWD/target/git-hooks-mechanical.XXXXXX")
original="$temporary/original.${path##*.}"
current="$temporary/current.${path##*.}"
normalized_original="$temporary/original-normalized.${path##*.}"
normalized_current="$temporary/current-normalized.${path##*.}"
trap 'rm -f -- "$original" "$current" "$normalized_original" "$normalized_current"; rmdir -- "$temporary"' EXIT
git show "$base:$path" > "$original" 2>/dev/null || exit 1
cp -- "$path" "$current"
grep -Eq 'List\.new\[|Map\.new\[' "$original" || exit 1
sed -e 's/List\.new\[/List[/g' -e 's/Map\.new\[/Map[/g' "$original" > "$normalized_original"
sed -e 's/List\.new\[/List[/g' -e 's/Map\.new\[/Map[/g' "$current" > "$normalized_current"
"$terlc" fmt --write "$normalized_original" >/dev/null 2>&1 || exit 1
"$terlc" fmt --write "$normalized_current" >/dev/null 2>&1 || exit 1
cmp -s -- "$normalized_original" "$normalized_current"
