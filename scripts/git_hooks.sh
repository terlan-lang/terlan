#!/usr/bin/env bash
# Check exactly the tree Git will commit. No compiler bootstrap is required.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
cd "$root"

case "${1:-check}" in
  install)
    previous=$(git config --get core.hooksPath || true)
    if [[ -n "$previous" && "$previous" != .githooks ]]; then
      echo "Existing core.hooksPath=$previous; integrate its hooks before installing." >&2
      exit 1
    fi
    if [[ -z "$previous" && -f $(git rev-parse --git-path hooks/pre-commit) ]]; then
      echo 'An existing pre-commit hook must be integrated before installing.' >&2
      exit 1
    fi
    test -x .githooks/pre-commit
    test -x .githooks/pre-push
    test -x .githooks/commit-msg
    git config --local core.hooksPath .githooks
    echo 'Installed staged-source, push, and short-message checks for this checkout.'
    exit 0
    ;;
  check) ;;
  *) echo 'Usage: bash scripts/git_hooks.sh [install|check]' >&2; exit 2 ;;
esac

# Publication validation is tied to one exact main revision. Share the final
# publication lease with every worktree so a commit cannot silently invalidate
# an hours-long candidate while `make publish` is waiting for hosted evidence.
git_common=$(git rev-parse --path-format=absolute --git-common-dir)
publication_lock="$git_common/terlan-publication.lock"
if [[ ! -d "$git_common" || -L "$git_common"
  || -L "$publication_lock"
  || ( -e "$publication_lock" && ! -f "$publication_lock" ) ]]; then
  echo 'pre-commit: invalid shared publication lease path' >&2
  exit 1
fi
exec 7>>"$publication_lock"
if ! flock --exclusive --nonblock 7; then
  echo 'pre-commit: publication owns main; wait for it to finish' >&2
  exit 1
fi
[[ /dev/fd/7 -ef "$publication_lock" ]] || exit 1

git diff --cached --check
tree=$(git write-tree)
base=$(git rev-parse --verify HEAD 2>/dev/null || true)
# The working copy of the checker can contain unrelated, unstaged edits.
git cat-file blob "$tree:scripts/git_hooks/check.sh" | bash -s -- "$tree"
if [[ $(git write-tree) != "$tree" || $(git rev-parse --verify HEAD 2>/dev/null || true) != "$base" ]]; then
  echo 'The index or HEAD changed during validation. Retry the commit.' >&2
  exit 1
fi
# A source check is independent of compiler, test and release evidence.
git update-ref refs/terlan/precommit-source-v1 "$tree"
echo "pre-commit: checked staged sources $tree"
