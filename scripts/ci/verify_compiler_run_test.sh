#!/usr/bin/env bash
# Exercise the actual admission script without a GitHub token or network.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
export GITHUB_STEP_SUMMARY="$tmp/summary"
export PATH="$tmp:$PATH" GITHUB_OUTPUT="$tmp/output" GITHUB_REPOSITORY=example/terlan RUN_ID=73
export EXPECTED_REVISION=1234567890123456789012345678901234567890
export TERLAN_SEED_SHA256=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
cat > git <<'STUB'
#!/usr/bin/env bash
[[ $* == 'rev-parse HEAD' ]] || exit 1
echo 1234567890123456789012345678901234567890
STUB
cat > gh <<'STUB'
#!/usr/bin/env bash
case "$*" in
    'api /repos/example/terlan/actions/runs/73') cat run ;;
    'api /repos/example/terlan/actions/runs/73/attempts/2/jobs?per_page=100') cat jobs.json ;;
    *) exit 1 ;;
esac
STUB
chmod +x git gh
jq -n '{id:73, run_attempt:2, head_sha:env.EXPECTED_REVISION, path:".github/workflows/ci.yml",
        head_repository:{full_name:env.GITHUB_REPOSITORY}, event:"push",
        status:"completed", conclusion:"success"}' > good-run
jq -n '{total_count:2, jobs:[{name:"Source preflight"},
        {name:"Compiler check and test", status:"completed", conclusion:"success",
         run_id:73, run_attempt:2, head_sha:env.EXPECTED_REVISION,
         steps:[("Verify self-hosted seed " + env.TERLAN_SEED_SHA256),
                "Build the plan and test native and saved-image execution",
                "Require the tested plan to be unchanged",
                "Retain the exact compiler candidate plan"] |
               map({name:., status:"completed", conclusion:"success"})}]}' > good-jobs

verify() {
    : > "$GITHUB_OUTPUT"
    : > "$GITHUB_STEP_SUMMARY"
    bash "$root/scripts/ci/verify_compiler_run.sh"
}
accept() {
    verify
    printf 'seed_digest=%s\ncompiler_attempt=2\n' "$TERLAN_SEED_SHA256" | cmp - "$GITHUB_OUTPUT"
    grep -Fxq "Verified compiler run 73, attempt 2, revision $EXPECTED_REVISION, seed $TERLAN_SEED_SHA256" "$GITHUB_STEP_SUMMARY"
}
reject() {
    if verify || [[ -s $GITHUB_OUTPUT || -s $GITHUB_STEP_SUMMARY ]]; then
        echo "Incorrectly admitted $1" >&2
        exit 1
    fi
}
cp good-run run
cp good-jobs jobs.json
accept
EXPECTED_REVISION=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa reject checkout
RUN_ID=73/attempts reject malformed-id
TERLAN_SEED_SHA256=bad reject malformed-digest
jq '.event="workflow_dispatch"' good-run > run
accept
for change in '.id=74' '.event="pull_request"' '.status="in_progress"' '.conclusion="failure"' \
    '.head_sha="other"' '.head_repository.full_name="fork/terlan"' '.path="other"' \
    '.run_attempt=1' 'del(.run_attempt)' '.,.'; do
    jq "$change" good-run > run
    reject "$change"
done
cp good-run run
for change in '.total_count=3' '.jobs=[] | .total_count=0' '.jobs[0]=.jobs[1]' \
    '.jobs[1].run_id=72' '.jobs[1].run_attempt=1' '.jobs[1].head_sha="other"' \
    '.jobs[1].status="queued"' '.jobs[1].conclusion="skipped"' '.jobs[1].conclusion="failure"' \
    '.jobs[1].steps=[]' '.jobs[1].steps[0].name+="different"' '.jobs[1].steps += .jobs[1].steps' \
    '.jobs[1].steps[0].conclusion="skipped"' '.jobs[1].steps[0].status="queued"' \
    'del(.jobs[1].steps[3])' '.jobs[1].steps[3].conclusion="skipped"' \
    'del(.jobs[1].steps[2])' '.jobs[1].steps[2].conclusion="skipped"' \
    '.jobs[1].steps[1].status="queued"' 'del(.jobs[1].steps[1])' '.,.'; do
    jq "$change" good-jobs > jobs.json
    reject "$change"
done
