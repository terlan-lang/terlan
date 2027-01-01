#!/usr/bin/env bash
# The read-only workflow token belongs to this transfer step alone.
set -euo pipefail
[[ $GITHUB_RUN_ID =~ ^[1-9][0-9]*$ && $GITHUB_RUN_ATTEMPT =~ ^[1-9][0-9]*$ ]]
[[ ! -L target && ! -L target/quality && ! -e target/quality/incoming && ! -L target/quality/incoming ]]
mkdir -p target/quality
stage=$(mktemp -d target/quality/transfer.XXXXXXXX)
trap 'rm -r -- "$stage"' EXIT
attempt="$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT"
gh run download "$GITHUB_RUN_ID" --name "verified-compiler-linux-x86_64-$attempt" --dir "$stage/tools"
gh run download "$GITHUB_RUN_ID" --name "verified-candidate-plan-$attempt" --dir "$stage/plan"
for path in tools/compiler.tar.gz tools/compiler.tar.gz.sha256 plan/release-candidate-plan.json; do
    [[ -f $stage/$path && ! -L $stage/$path && -s $stage/$path ]]
done
[[ ! -L $stage/tools && ! -L $stage/plan ]]
test "$(find "$stage" -mindepth 1 -printf x)" = xxxxx
mv -T -- "$stage" target/quality/incoming
trap - EXIT
