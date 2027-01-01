#!/usr/bin/env bash
# Only this step needs the read-only workflow token. Never run downloaded code.
set -euo pipefail
[[ $RUN_ID =~ ^[1-9][0-9]*$ && $RUN_ATTEMPT =~ ^[1-9][0-9]*$ ]]
[[ ! -L target && ! -L target/quality ]]
mkdir -p target/quality
stage=$(mktemp -d target/quality/plan.XXXXXXXX)
trap 'rm -r -- "$stage"' EXIT
gh run download "$RUN_ID" --name "release-candidate-plan-$RUN_ID-$RUN_ATTEMPT" --dir "$stage"
plan=release-candidate-plan.json
[[ -f $stage/$plan && ! -L $stage/$plan && -s $stage/$plan ]]
[[ $(find "$stage" -mindepth 1 -printf x) == x ]]
ln -T -- "$stage/$plan" "target/quality/$plan"
