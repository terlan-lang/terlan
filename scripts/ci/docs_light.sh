#!/usr/bin/env bash
# Keep the Markdown checks runnable without a compiler bootstrap.
set -euo pipefail
shopt -s globstar nullglob
files=(README.md CHANGELOG.md docs/**/*.md)
(( ${#files[@]} > 2 ))
if grep -nHE $'\t|[[:space:]]$' -- "${files[@]}"; then
    echo 'Remove tabs and trailing whitespace from Markdown files.' >&2
    exit 1
else
    status=$?
    if (( status != 1 )); then exit "$status"; fi
fi
printf 'Checked %d Markdown files\n' "${#files[@]}"
