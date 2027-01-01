#!/usr/bin/env bash
# Read-only admission on the publishing host, which has no compiler.
set -euo pipefail

root=$1
plan=$2
candidate=$3
revision=$4
version=$5
[[ $revision =~ ^[0-9a-f]{40}$ && -d "$root/dist" && ! -L "$root/dist" ]]
for path in "$plan" "$candidate" "$root/dist/release-candidate.json"; do
    [[ -f $path && ! -L $path ]]
done
digest=$(sha256sum < "$candidate" | cut -d' ' -f1)
jq -es --arg revision "$revision" --arg version "$version" --arg digest "sha256:$digest" \
    --slurpfile candidate "$candidate" --slurpfile manifest "$root/dist/release-candidate.json" '
    length == 1 and ($candidate | length == 1) and ($manifest | length == 1)
    and (.[0] as $plan | $candidate[0] as $input | $manifest[0] as $sealed |
        $plan.schema == "terlan.publication-plan"
        and $plan.source_revision == $revision
        and ($plan.version | test("^(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)$"))
        and ($version == "" or $version == $plan.version)
        and $input.schema == "terlan.release-candidate-plan"
        and $input.version == $plan.version and $input.revision == $revision
        and $plan.candidate_plan_sha256 == $digest
        and $sealed.schema == "terlan.release-candidate"
        and $sealed.version == $plan.version and $sealed.source_revision == $revision
        and $sealed.seal.algorithm == "sha256" and $sealed.seal.digest == $plan.candidate_seal
        and ($plan.candidate_seal | test("^sha256:[0-9a-f]{64}$"))
        and ([$sealed.gate_reports[] | select(.path == "target/quality/release-candidate-plan.json") | .sha256] == [$digest])
        and ($plan.artifacts | type == "array" and length > 1)
        and $plan.artifacts[-1].path == "dist/release-candidate.json"
        and $plan.artifacts[:-1] == $sealed.artifacts
        and ([$plan.artifacts[].path] | length == (unique | length))
        and all($plan.artifacts[];
            (.path | test("^dist/[A-Za-z0-9][A-Za-z0-9._+-]*\\z") and (contains("..") | not))
            and (.size_bytes | type == "number" and . > 0 and . == floor)
            and (.sha256 | test("^sha256:[0-9a-f]{64}$"))))
' "$plan" >/dev/null

rows=$(jq -r '.artifacts[] | [.path, .size_bytes, .sha256] | @tsv' "$plan")
while IFS=$'\t' read -r path size hash; do
    file="$root/$path"
    [[ -f $file && ! -L $file && $(stat -c %s -- "$file") == "$size" ]]
    [[ "sha256:$(sha256sum < "$file" | cut -d' ' -f1)" == "$hash" ]]
done <<<"$rows"
