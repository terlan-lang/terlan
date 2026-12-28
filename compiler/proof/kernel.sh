#!/usr/bin/env bash
set -euo pipefail
tools=compiler/frontend/_build/native
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
"$tools/Compile" --test --std std std/proof | tee "$tmp/tests"
count=$(grep -h '^@test$' std/proof/*Test.terl | wc -l)
[[ $count -gt 0 ]]
[[ $(grep -c '^std/proof/RulesTest.terl .* = ok$' "$tmp/tests") == 21 ]]
for test in application_and_discharge assumptions_are_scoped_by_id limits_and_symbol_tables_fail_closed clavius_requires_decidability; do
    grep -Fq " $test = ok" "$tmp/tests"
done
grep -q "^executed=$count failed=0 " "$tmp/tests"
rc=0
"$tools/Compile" --test --std std tests/fixtures/proof/Forge.terl >"$tmp/forge" 2>&1 || rc=$?
cat "$tmp/forge"
[[ $rc == 80 ]]
grep -Fq 'Forge.terl:6:25 [lower.call]' "$tmp/forge"
