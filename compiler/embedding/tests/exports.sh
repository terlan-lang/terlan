#!/usr/bin/env bash
set -euo pipefail
compiler=$1
tmp=$(mktemp -d _build/rejected.XXXXXX)
trap 'rm -r -- "$tmp"' EXIT

reject() {
    local expected=$1
    shift
    if "$compiler" --build --std ../../std "$@" "$tmp/unexpected" examples/Stock.terl tests/Scalars.terl > "$tmp/log" 2>&1; then
        echo "Unexpected library build success for $*" >&2
        exit 1
    fi
    grep -Fq "$expected" "$tmp/log" || { cat "$tmp/log" >&2; exit 1; }
    test ! -e "$tmp/unexpected"
}

reject "Unknown public library export" --export inventory.Stock.shortfall
reject "Unknown public library export" --export missing.no_such_function
reject "Duplicate library export" --export inventory.Stock.label --export inventory.Stock.label
reject "concrete scalar signature" --export test.Scalars.generic
reject "concrete scalar signature" --export test.Scalars.tuple
# Reject --export outside portable builds before opening any output path.
for action in --run --package --build-tests; do
    if "$compiler" "$action" --export inventory.Stock.reorder --std ../../std examples/Stock.terl > "$tmp/log" 2>&1; then
        echo "Unexpected --export success for $action" >&2
        exit 1
    fi
    grep -Fq 'Expected --fmt' "$tmp/log"
done
reject "Expected --fmt" --target linux-x86_64-host --export inventory.Stock.label
echo "Invalid library exports rejected"
