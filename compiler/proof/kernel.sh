#!/usr/bin/env bash
set -euo pipefail
source compiler/proof/execution.sh
tools=compiler/frontend/_build/native
exec 9<compiler/frontend/_build/toolchain.lock
flock -s 9
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
# Discovery and coverage both shrink if a whole test is deleted. Keep a
# separate inventory of the required propositions, kernel checks and rules.
propositions=(
    negation_has_one_representation biconditional_expands_both_directions
    syntax_preserves_order_and_connective substitution_replaces_only_the_selected_variable
    substitution_does_not_rewrite_its_own_replacement equality_and_identity
    repeated_substitution_preserves_free_occurrences
)
required=(
    "${propositions[@]}" substitution_over_small_ids
    bounded_operations_agree_over_small_ids
    substitution_charges_shared_replacements_before_expansion
    insertion_counts_the_depth_at_the_replaced_variable

    application_and_discharge assumptions_are_scoped_by_id
    cases_check_both_branches_and_discharge_only_locals reject_invalid_application_and_falsehood
    limits_and_symbol_tables_fail_closed symbol_keys_are_bounded_on_both_sides_in_bytes
    context_and_goal_share_the_proof_budget repeated_formula_is_charged_at_each_occurrence
    formula_and_proof_depth_have_independent_limits

    application left_projection right_projection pair left_injection right_injection
    tollens negative_tollens chain eliminate_negative_left eliminate_positive_left
    eliminate_negative_right eliminate_positive_right resolve_left_left resolve_left_right
    resolve_right_left resolve_right_right constructive_dilemma contradictory_premises
    constructive_clavius clavius_requires_decidability
)
coverage=(--coverage-threshold 100 --coverage-source std/proof)
"$tools/Compile" --build-tests --target linux-x86_64-tests --list --std std "${coverage[@]}" \
    "$tmp/native" std/proof > "$tmp/discovery"
printf '%s\n' "${required[@]}" | LC_ALL=C sort > "$tmp/expected"
awk '$1 == "test" {print $2}' "$tmp/discovery" | LC_ALL=C sort | diff -u "$tmp/expected" -
count=$(awk '/^@test$/ {n++} END {print n+0}' std/proof/*Test.terl)
[[ $count -gt 0 && ${#required[@]} == "$count" ]]

"$tools/Compile" --test --std std "${coverage[@]}" std/proof | tee "$tmp/direct"
"$tmp/native" | tee "$tmp/host"
"$tools/Compile" --build-tests --std std "$tmp/suite.bin" std/proof
"$tools/RunImage" "$tmp/suite.bin" | tee "$tmp/saved"
[[ $(grep -c '^std/proof/RulesTest.terl .* = ok$' "$tmp/direct") == 21 ]]
for log in direct host saved; do
    awk '/ = ok$/ {print $(NF-2)}' "$tmp/$log" | LC_ALL=C sort | diff -u "$tmp/expected" -
    if [[ $log != host ]]; then
        require_execution "$tmp/$log" "kernel/$log" "$count"
    fi
done
echo "proof library tests=$count paths=3"

# Compile each formula client from source in a fresh guest launch. Check
# the compiler entry and the names and count in the resulting image.
cold_suite() {
    local name=$1 source=$2
    shift 2
    local image="$tmp/$name.bin"
    timeout 90s "$tools/RunImage" "$tools/compiler.bin" --allow-create "$image" -- \
        --build-tests --std std "$image" "$source" | tee "$tmp/$name-build"
    require_execution "$tmp/$name-build" "formula/$name/build"
    "$tools/RunImage" "$image" | tee "$tmp/$name"
    require_execution "$tmp/$name" "formula/$name" "$#"
    printf '%s = ok\n' "$@" | LC_ALL=C sort > "$tmp/$name-expected"
    awk '/ = ok$/' "$tmp/$name" | LC_ALL=C sort | diff -u "$tmp/$name-expected" -
}
cold_suite property std/proof/PropositionPropertyTest.terl substitution_over_small_ids
echo "cold formula property passed"
cold_suite propositions std/proof/PropositionTest.terl "${propositions[@]}"
echo "cold proposition tests=${#propositions[@]}"

rc=0
"$tools/Compile" --test --std std tests/fixtures/proof/Forge.terl >"$tmp/forge" 2>&1 || rc=$?
cat "$tmp/forge"
[[ $rc == 80 ]]
grep -Fq 'Forge.terl:6:25 [lower.call]' "$tmp/forge"
