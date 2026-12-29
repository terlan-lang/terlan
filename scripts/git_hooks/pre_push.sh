#!/usr/bin/env bash
# Git plumbing stays here; candidate admission belongs to pre-commit.
set -euo pipefail

zero=0000000000000000000000000000000000000000
validated_ref=refs/terlan/precommit-source-v1
validated_tree=$(git rev-parse --verify "$validated_ref^{tree}" 2>/dev/null || true)

while read -r local_ref local_sha remote_ref remote_sha; do
  if [[ "$local_sha" == "$zero" ]]; then
    continue
  fi
  case "$remote_ref" in
    refs/heads/main|refs/tags/v*) ;;
    *) continue ;;
  esac
  commit=$(git rev-parse --verify "$local_sha^{commit}" 2>/dev/null || true)
  if [[ -z "$commit" ]]; then
    echo "pre-push: $local_ref does not resolve to a commit" >&2
    exit 1
  fi
  candidate_tree=$(git rev-parse "$commit^{tree}")
  if [[ -z "$validated_tree" || "$candidate_tree" != "$validated_tree" ]]; then
    echo "pre-push: $remote_ref has not passed the staged source checks" >&2
    echo 'Run bash scripts/git_hooks.sh check on the exact candidate before pushing.' >&2
    exit 1
  fi
done
