#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
script="$root/compiler/self_host/scripts/fast_native_seed_image.sh"
help_output="$root/--help"
unknown_output="$root/--unknown-option"
trace_output="$root/target/quality/self-host-trace-option-test.txt"

test ! -e "$help_output"
test ! -e "$unknown_output"

help_text=$("$script" --help)
test "$help_text" = 'usage: fast_native_seed_image.sh [output-directory]'
test ! -e "$help_output"

status=0
"$script" --unknown-option >/dev/null 2>&1 || status=$?
test "$status" = 2
test ! -e "$unknown_output"

status=0
TERLAN_SELF_HOST_TRACE=invalid "$script" >"$trace_output" 2>&1 || status=$?
test "$status" = 2
grep -Fxq 'TERLAN_SELF_HOST_TRACE must be 0 or 1' "$trace_output"
rm -f "$trace_output"

printf '%s\n' 'Fast self-host seed-image CLI regression passed.'
