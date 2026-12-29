#!/usr/bin/env bash
# Parse shell sources from Git blobs, without executing the candidate scripts.
set -euo pipefail
tree=$(git rev-parse --verify "${1:-HEAD}^{tree}")
inventory=$(mktemp)
trap 'rm -f -- "$inventory"' EXIT
git ls-tree -r -z "$tree" > "$inventory"
checked=0
while IFS= read -r -d '' entry; do
  path=${entry#*$'\t'}
  case "$path" in
    .githooks/*|*.sh) ;;
    *) continue ;;
  esac
  case "$entry" in
    "100755 blob "*) ;;
    "100644 blob "*) [[ $path != .githooks/* ]] || { echo "Hook is not executable: $path" >&2; exit 1; } ;;
    *) echo "Expected a regular script: $path" >&2; exit 1 ;;
  esac
  if ! git cat-file blob "$tree:$path" | bash -n; then
    echo "Invalid shell script: $path" >&2
    exit 1
  fi
  checked=$((checked + 1))
done < "$inventory"
test "$checked" -gt 0
echo "Checked $checked shell scripts"
