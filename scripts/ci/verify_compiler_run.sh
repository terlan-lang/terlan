#!/usr/bin/env bash
# Bind the release to a completed attempt. A concurrent rerun must never
# substitute the jobs of a different attempt or a different bootstrap seed.
set -euo pipefail
[[ $EXPECTED_REVISION =~ ^[0-9a-f]{40}$ && $RUN_ID =~ ^[1-9][0-9]*$ ]]
[[ $TERLAN_SEED_SHA256 =~ ^[[:xdigit:]]{64}$ ]]
test "$(git rev-parse HEAD)" = "$EXPECTED_REVISION"
endpoint="/repos/$GITHUB_REPOSITORY/actions/runs/$RUN_ID"
attempt=$(gh api "$endpoint" | jq -ser '
    select(length == 1) | .[0] |
    select((.id | tostring) == env.RUN_ID
        and .head_sha == env.EXPECTED_REVISION
        and .path == ".github/workflows/ci.yml"
        and .head_repository.full_name == env.GITHUB_REPOSITORY
        and (.event == "push" or .event == "workflow_dispatch")
        and .status == "completed" and .conclusion == "success") |
    .run_attempt')
[[ $attempt =~ ^[1-9][0-9]*$ ]]
gh api "$endpoint/attempts/$attempt/jobs?per_page=100" | jq -se --arg attempt "$attempt" '
    def passed: .status == "completed" and .conclusion == "success";
    def completed_step($name):
        [.steps[] | select(.name == $name)] | length == 1 and (.[0] | passed);
    length == 1 and (.[0] |
        .total_count == (.jobs | length) and
        ([.jobs[] | select(.name == "Compiler check and test")] |
            length == 1 and .[0].conclusion == "success" and .[0].status == "completed"
            and (.[0].run_id | tostring) == env.RUN_ID
            and (.[0].run_attempt | tostring) == $attempt
            and .[0].head_sha == env.EXPECTED_REVISION
            and (.[0] | completed_step("Verify self-hosted seed " + env.TERLAN_SEED_SHA256)
                and completed_step("Build the plan and test native and saved-image execution")
                and completed_step("Require the tested plan to be unchanged")
                and completed_step("Retain the exact compiler candidate plan"))))' >/dev/null
printf 'seed_digest=%s\ncompiler_attempt=%s\n' "$TERLAN_SEED_SHA256" "$attempt" >> "$GITHUB_OUTPUT"
printf 'Verified compiler run %s, attempt %s, revision %s, seed %s\n' \
    "$RUN_ID" "$attempt" "$EXPECTED_REVISION" "$TERLAN_SEED_SHA256" >> "$GITHUB_STEP_SUMMARY"
