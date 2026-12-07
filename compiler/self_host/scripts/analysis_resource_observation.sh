#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 5 ]]; then
    echo "usage: analysis_resource_observation.sh SOURCE_CLOSURE PHASE4_EVIDENCE ACTOR_EVIDENCE STAGE2_ROOT OUTPUT" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
SOURCE_CLOSURE=$1
PHASE4=$2
ACTOR=$3
STAGE2=$4
OUTPUT=$5
LIMITS="$ROOT/compiler/self_host/phase/ANALYSIS_RESOURCE_LIMITS.tsv"

test -s "$SOURCE_CLOSURE"
test -s "$LIMITS"
test -d "$PHASE4/tokens"
test -d "$PHASE4/syntax"
test -d "$PHASE4/semantic-common"
test -d "$PHASE4/semantic-supplemental"
test -s "$ACTOR/application.o"
test -s "$STAGE2/package/units.tsv"

limit() {
    local metric=$1
    local value
    value=$(awk -F '\t' -v metric="$metric" '$1 == metric { print $2; found += 1 } END { if (found != 1) exit 1 }' "$LIMITS")
    [[ $value =~ ^[1-9][0-9]*$ ]]
    printf '%s\n' "$value"
}

records() {
    find "$@" -type f -print0 \
        | xargs -0 -r awk 'NF && $0 !~ /^schema([[:space:]]|$)/ { count += 1 } END { print count + 0 }' \
        | awk '{ total += $1 } END { print total + 0 }'
}

json_objects_with() {
    local directory=$1
    local key=$2
    local total=0 value file
    while IFS= read -r -d '' file; do
        value=$(jq --arg key "$key" '[.. | objects | select(has($key))] | length' "$file")
        total=$((total + value))
    done < <(find "$directory" -type f -name '*.json' -print0 | sort -z)
    printf '%s\n' "$total"
}

modules=$(awk 'NF && $1 !~ /^#/ { count += 1 } END { print count + 0 }' "$SOURCE_CLOSURE")
tokens=$(records "$PHASE4/tokens")
syntax_nodes=$(records "$PHASE4/syntax")
type_constraints=$(records "$PHASE4/semantic-common" "$PHASE4/semantic-supplemental")
core_instructions=$(json_objects_with "$ACTOR/core" opcode)
actor_continuations=$(json_objects_with "$ACTOR/actors" continuation_identity)
native_bytes=$(stat -c '%s' "$ACTOR/application.o")

for value in "$modules" "$tokens" "$syntax_nodes" "$type_constraints" \
    "$core_instructions" "$actor_continuations" "$native_bytes"; do
    [[ $value =~ ^[0-9]+$ ]]
done
test "$modules" -gt 0
test "$tokens" -gt 0
test "$syntax_nodes" -gt 0
test "$type_constraints" -gt 0
test "$core_instructions" -gt 0
test "$actor_continuations" -gt 0
test "$native_bytes" -gt 0

mkdir -p "$(dirname "$OUTPUT")"
temporary="$OUTPUT.tmp.$$"
{
    printf 'schema\tterlan.self-host.analysis-resources-observation/v1\n'
    printf 'modules\t%s\t%s\n' "$modules" "$(limit modules)"
    printf 'tokens\t%s\t%s\n' "$tokens" "$(limit tokens)"
    printf 'syntax-nodes\t%s\t%s\n' "$syntax_nodes" "$(limit syntax-nodes)"
    printf 'type-constraints\t%s\t%s\n' "$type_constraints" "$(limit type-constraints)"
    printf 'core-instructions\t%s\t%s\n' "$core_instructions" "$(limit core-instructions)"
    printf 'actor-continuations\t%s\t%s\n' "$actor_continuations" "$(limit actor-continuations)"
    printf 'native-bytes\t%s\t%s\n' "$native_bytes" "$(limit native-bytes)"
} > "$temporary"
mv "$temporary" "$OUTPUT"
