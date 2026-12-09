#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
  echo 'usage: hook_policy.sh <terlc> <receipt-directory>' >&2
  exit 2
fi

compiler=$1
receipt_directory=$2
schema=terlan-hook-policy-v1
key=$({
  printf '%s\n' "$schema"
  git ls-files -s -z -- \
    .cargo \
    .githooks \
    Cargo.lock \
    Cargo.toml \
    Makefile \
    mk \
    rust-toolchain.toml \
    scripts/ci \
    scripts/git_hooks \
    scripts/git_commit_message_test.sh \
    scripts/git_hooks_formatting_test.sh \
    scripts/git_hooks_test.sh \
    scripts/publication_process_preflight_test.sh
  sha256sum "$compiler" | awk '{print $1}'
  node --version
} | git hash-object --stdin)
receipt="$receipt_directory/$key.passed"

if [[ ${TERLAN_TEST_FORCE_RERUN:-0} != 1 \
  && -f "$receipt" \
  && $(wc -l < "$receipt") == 2 \
  && $(sed -n '1p' "$receipt") == "$schema" \
  && $(sed -n '2p' "$receipt") == "$key" ]]; then
  echo "pre-commit: reuse hook policy ($key)"
  exit 0
fi

echo 'pre-commit: hook policy and snapshot regression tests'
"$compiler" test scripts/git_hooks/src/git_hooks/PlanTest.terl scripts/ci \
  --coverage --coverage-threshold 100

status=0
"$compiler" run scripts/ci/scripts/CheckRustFormatting.terls -- \
  --revisions HEAD HEAD false &
formatting_pid=$!
bash scripts/git_hooks_test.sh &
hook_regression_pid=$!
bash scripts/git_commit_message_test.sh &
commit_message_pid=$!
bash scripts/publication_process_preflight_test.sh &
publication_preflight_pid=$!
node scripts/git_hooks/cache_test.cjs &
cache_test_pid=$!
node --test scripts/git_hooks/filter_version_changes_test.cjs &
version_filter_pid=$!
TERLC="$compiler" bash scripts/git_hooks_formatting_test.sh &
formatting_test_pid=$!

wait "$formatting_pid" || status=1
wait "$hook_regression_pid" || status=1
wait "$commit_message_pid" || status=1
wait "$publication_preflight_pid" || status=1
wait "$cache_test_pid" || status=1
wait "$version_filter_pid" || status=1
wait "$formatting_test_pid" || status=1
[[ "$status" == 0 ]]

test ! -L "$receipt_directory"
mkdir -p "$receipt_directory"
temporary=$(mktemp "$receipt_directory/.hook-policy.XXXXXX")
printf '%s\n%s\n' "$schema" "$key" > "$temporary"
mv "$temporary" "$receipt"
