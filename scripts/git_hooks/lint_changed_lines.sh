#!/usr/bin/env bash
# Admit readability findings only when their diagnostic line changed.
set -euo pipefail

base=$1
compiler=$2
shift 2
(( $# > 0 )) || exit 0

ranges=$(mktemp "${TMPDIR:-/tmp}/terlan-lint-ranges.XXXXXX")
diagnostics=$(mktemp "${TMPDIR:-/tmp}/terlan-lint-diagnostics.XXXXXX")
cleanup() {
  rm -f -- "$ranges" "$diagnostics"
}
trap cleanup EXIT

if git rev-parse --verify --quiet "$base^{commit}" >/dev/null; then
  git -c core.quotePath=false diff --no-ext-diff --no-renames --no-prefix --unified=0 \
    "$base" -- "$@"
else
  for path in "$@"; do
    awk -v path="$path" '{ print path "\t" NR }' "$path"
  done
fi | awk -v output="$ranges" '
    index($0, "\t") > 0 {
      print $0 > output
      next
    }
    /^\+\+\+ / {
      path = substr($0, 5)
      next
    }
    /^@@ / && path != "/dev/null" {
      split($0, header, " ")
      added = header[3]
      sub(/^\+/, "", added)
      split(added, range, ",")
      start = range[1] + 0
      count = range[2] == "" ? 1 : range[2] + 0
      for (offset = 0; offset < count; offset += 1) {
        print path "\t" start + offset > output
      }
    }
  '

status=0
"$compiler" lint --only TL0009 --only TL0010 "$@" >"$diagnostics" 2>&1 || status=$?
if (( status == 0 )); then
  cat "$diagnostics"
  exit 0
fi

if [[ ! -s "$diagnostics" ]]; then
  echo "pre-commit: readability linter failed without diagnostics" >&2
  exit "$status"
fi

if awk -F '\t' '
  NR == FNR {
    changed[$1 SUBSEP $2] = 1
    next
  }
  {
    diagnostic = $0
    if (match(diagnostic, /:[0-9]+:[0-9]+: /) == 0) {
      print diagnostic
      relevant = 1
      next
    }
    path = substr(diagnostic, 1, RSTART - 1)
    coordinates = substr(diagnostic, RSTART + 1, RLENGTH - 3)
    split(coordinates, position, ":")
    if (changed[path SUBSEP position[1]]) {
      print diagnostic
      relevant = 1
    } else {
      suppressed += 1
    }
  }
  END {
    if (suppressed > 0) {
      print "pre-commit: ignored " suppressed " readability finding(s) outside changed lines" > "/dev/stderr"
    }
    exit relevant ? 1 : 0
  }
' "$ranges" "$diagnostics"; then
  exit 0
fi
exit 1
