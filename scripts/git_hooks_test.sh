#!/usr/bin/env bash
# Real local commits and pushes, including partially staged files.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
while IFS= read -r name; do unset "$name"; done < <(git rev-parse --local-env-vars)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
git init -q --bare --initial-branch=main "$tmp/remote"
git init -q --initial-branch=main "$tmp/repo"
cd "$tmp/repo"
git config user.name 'Hook tests'
git config user.email 'hooks@example.invalid'
git remote add origin "$tmp/remote"
mkdir -p scripts/git_hooks "$tmp/unavailable"
cp -R "$root/.githooks" .
cp "$root/scripts/git_hooks.sh" scripts/
cp "$root"/scripts/git_hooks/{check,pre_push}.sh scripts/git_hooks/
for tool in cargo rustc terlc terlan-vm; do
  printf '#!/bin/sh\ntouch "%s"\nexit 9\n' "$tmp/unexpected" > "$tmp/unavailable/$tool"
  chmod +x "$tmp/unavailable/$tool"
done
export PATH="$tmp/unavailable:$PATH"
expect_failure() {
  local required=$1
  shift
  if "$@" > "$tmp/log" 2>&1 || ! grep -Fq "$required" "$tmp/log"; then
    cat "$tmp/log" >&2
    echo "Expected failure containing $required" >&2
    exit 1
  fi
}
git config core.hooksPath user-hooks
expect_failure 'Existing core.hooksPath' bash scripts/git_hooks.sh install
test "$(git config core.hooksPath)" = user-hooks
git config --unset core.hooksPath
bash scripts/git_hooks.sh install
printf 'echo valid\n' > 'with space.sh'
git add -- .
printf 'if broken\n' > 'with space.sh'
printf 'exit 9\n' > scripts/git_hooks/check.sh
git commit -qm 'Check the index only'
git restore scripts/git_hooks/check.sh
git push -q origin main
first=$(git rev-parse HEAD)
test "$(git --git-dir="$tmp/remote" rev-parse main)" = "$first"
git add 'with space.sh'
git restore --source=HEAD --worktree 'with space.sh'
expect_failure 'Invalid shell script: with space.sh' git commit -qm 'Invalid staged file'
git restore --staged 'with space.sh'
printf 'trailing space \n' > note
git add note
expect_failure 'trailing whitespace' git commit -qm 'Invalid whitespace'
printf 'second\n' > note
git add note
(
  exec 9>>"$(git rev-parse --git-common-dir)/terlan-publication.lock"
  flock --exclusive 9
  expect_failure 'publication owns main' git commit -qm 'Concurrent publication'
)
git commit -q --no-verify -m 'Simulate an unchecked commit'
git tag -a v1.2.3 -m 'Version test'
expect_failure 'has not passed' git push -q origin main
expect_failure 'has not passed' git push -q origin v1.2.3
test "$(git --git-dir="$tmp/remote" rev-parse main)" = "$first"
bash scripts/git_hooks.sh check
git push -q origin main v1.2.3
test "$(git --git-dir="$tmp/remote" rev-parse main)" = "$(git rev-parse HEAD)"
test ! -e "$tmp/unexpected"
echo 'Verified staged contents, whitespace, locking, compiler isolation and exact push trees'
