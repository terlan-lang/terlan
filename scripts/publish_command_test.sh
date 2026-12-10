#!/usr/bin/env bash
# Execute the production Make entry point in private Git fixtures; never push.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
make_sources=("$root/Makefile")
while IFS= read -r source; do make_sources+=("$source"); done < <(
  find "$root/mk" -maxdepth 1 -type f -name '*.mk' -print | sort
)
make_rule() {
  local target=$1
  awk -v target="$target" '
    $0 ~ "^" target ":" { active=1 }
    active && seen && /^$/ { exit }
    active { print; seen=1 }
  ' "${make_sources[@]}"
}
mkdir -p "$root/target"
temporary=$(mktemp -d "$root/target/publish-command-test.XXXXXX")
trap 'status=$?; if (( status != 0 )); then cat "$temporary"/*.log >&2; fi; rm -rf "$temporary"' EXIT
while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)
for mode in ready failed dirty staged untracked drift head-drift version dry-run locked shared-locked; do
  fixture="$temporary/$mode"
  git init --quiet --initial-branch=main "$fixture"
  (
    cd "$fixture"
    git config user.name 'Publication test'
    git config user.email 'publication@example.invalid'
    git config core.hooksPath /dev/null
    git config commit.gpgsign false
    printf '/target/\n' > .gitignore
    printf '[workspace.package]\nversion = "0.0.9"\n' > Cargo.toml
    printf 'SHELL := /bin/bash\nRELEASE_VERSION := 0.0.9\nTERLAN_RELEASE_CONTROL := bash submit.sh\n' > Makefile
    mkdir -p scripts
    cp "$root/scripts/publication_process_preflight.sh" scripts/
    printf '.PHONY: publish publish-local publish-source-preflight\n' >> Makefile
    make_rule publish-source-preflight >> Makefile
    make_rule publish >> Makefile
    make_rule publish-local >> Makefile
    cat >> Makefile <<'MAKE'
.PHONY: release-plan publish-local-check terlan-release-control-bootstrap
release-plan:
	@:
publish-local-check:
	@mkdir -p target
	@echo validate >> target/operations
	@test "$$PUBLISH_TEST_MODE" != failed
	@if test "$$PUBLISH_TEST_MODE" = drift; then echo changed >> Cargo.toml; fi
	@if test "$$PUBLISH_TEST_MODE" = head-drift; then git commit --quiet --allow-empty -m Changed; fi
terlan-release-control-bootstrap:
	@echo bootstrap >> target/operations
MAKE
    cat > submit.sh <<'SH'
set -eu
case "$1" in
  wait) printf 'wait\n' >> target/operations ;;
  submit)
    test "$3" = "$(git rev-parse HEAD)"
    test "$(git branch --show-current)" = main
    test -z "$(git status --porcelain --untracked-files=normal)"
    printf 'submit\n' >> target/operations
    ;;
  *) exit 91 ;;
esac
SH
    git add .
    git commit --quiet -m Fixture
    version=0.0.9
    case "$mode" in
      dirty) echo changed >> Cargo.toml ;;
      staged) echo changed >> Cargo.toml; git add Cargo.toml ;;
      untracked) touch keep.txt ;;
      version) version=0.0.8 ;;
      locked) mkdir -p target/quality; exec 8>target/quality/release-control.lock; flock 8 ;;
      shared-locked) exec 9>.git/terlan-publication.lock; flock 9 ;;
    esac
    arguments=(--no-print-directory publish "VERSION=$version")
    if [[ "$mode" == dry-run ]]; then arguments=(-n "${arguments[@]}"); fi
    status=0
    PUBLISH_TEST_MODE="$mode" make "${arguments[@]}" > "$temporary/$mode.log" 2>&1 || status=$?
    operations=$(cat target/operations 2>/dev/null || true)
    case "$mode" in
      ready) test "$status" = 0; test "$operations" = $'validate\nbootstrap\nwait\nsubmit' ;;
      dry-run) test "$status" = 0; test -z "$operations"; test ! -e target/quality/release-control.lock ;;
      failed) test "$status" != 0; test "$operations" = validate ;;
      drift|head-drift) test "$status" != 0; test "$operations" = $'validate\nbootstrap\nwait' ;;
      *) test "$status" != 0; test -z "$operations" ;;
    esac
    if [[ "$mode" == untracked ]]; then test -f keep.txt; fi
  )
done
echo 'Publication command regressions passed (11 scenarios).'

# The public entry point owns the clean-tree preflight once. The Terlan
# controller guards the source again before dispatch and submission, so the
# recursive publish-local graph must not replay the Make preflight.
grep -Fxq 'publish: release-plan publish-source-preflight' "${make_sources[@]}"
grep -Fxq 'publish-local:' "${make_sources[@]}"
workspace_version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$root/Cargo.toml")
release_plan_dry_run=$(make --no-print-directory -n release-plan)
grep -Fq "plan \"$workspace_version\"" <<<"$release_plan_dry_run"
if grep -Fq 'Preparing Terlan' <<<"$release_plan_dry_run"; then
  echo 'release-plan redundantly replays publish-source-preflight.' >&2
  exit 1
fi
release_status=$(make_rule release-status)
grep -Fq '$(TERLAN_RELEASE_CONTROL_SOURCE) status "$(VERSION)"' <<<"$release_status"
grep -Fq 'vm="$(abspath $(TERLAN_BOOTSTRAP_VM))"' <<<"$release_status"
grep -Fq 'TERLAN_VM_RUNNER="$$vm"' <<<"$release_status"
grep -Fq 'if test -x "$$vm" && test -x "$(TERLAN_BOOTSTRAP_COMPILER)"; then' <<<"$release_status"
grep -Fq 'elif test -x "$$vm" && test -s "$(TERLAN_RELEASE_CONTROL_IMAGE)"; then' <<<"$release_status"
if grep -Fq 'terlan-release-control-bootstrap' <<<"$release_status"; then
  echo 'release-status must not compile unchanged release-control tooling.' >&2
  exit 1
fi
publish_local=$(make_rule publish-local)
if printf '%s\n' "$publish_local" | grep -Eq 'publish-source-preflight'; then
  echo 'publish-local redundantly replays publish-source-preflight.' >&2
  exit 1
fi
publish=$(make_rule publish)
if printf '%s\n' "$publish" | grep -Eq 'publication_process_preflight'; then
  echo 'make publish blocks harmless parallel validation before hosted checks finish.' >&2
  exit 1
fi
publish_prepare=$(make_rule publish-prepare)
grep -Fq 'publication_process_preflight.sh' <<<"$publish_prepare"

# Publication must not replay the compiler, AOT, sanitizer, or browser suites.
# The exact hosted release workflow owns those gates and the sealed bundle.
publish_local_check=$(make_rule publish-local-check)
if printf '%s\n' "$publish_local_check" | grep -Eq 'release-candidate-check|browser-release-check|thread-sanitizer-check|tvm-aot-platform-target-check'; then
  echo 'make publish still replays an expensive validation gate.' >&2
  exit 1
fi
grep -Fq 'CARGO_TARGET_DIR="$(CURDIR)/target" bash scripts/git_hooks/js_browser.sh' "${make_sources[@]}"
if grep -Eq 'scripts/git_hooks/js_browser\.sh' "$root/scripts/git_hooks/check.sh"; then
  echo 'The complete browser matrix must run once at publication, not per commit.' >&2
  exit 1
fi

# Exercise the hosted tag guard itself, including retries from a newer main.
# Checkout must use the named tag: the implicit event SHA flattens annotations.
grep -Fxq '          ref: refs/tags/${{ inputs.tag || github.ref_name }}' "$root/.github/workflows/publish.yml"
grep -Fxq 'TERLAN_PUBLICATION_INPUT_TIMEOUT_SECONDS ?= 3600' "${make_sources[@]}"
grep -Fq 'timeout --kill-after=10s "$(TERLAN_PUBLICATION_INPUT_TIMEOUT_SECONDS)s"' "${make_sources[@]}"
prewarm_line=$(grep -n -F '      - name: Restore the sealed publication bundle' "$root/.github/workflows/publish.yml" | cut -d: -f1)
publish_line=$(grep -n -F '      - name: Publish the existing sealed tag' "$root/.github/workflows/publish.yml" | cut -d: -f1)
test -n "$prewarm_line" && test -n "$publish_line" && test "$prewarm_line" -lt "$publish_line"
grep -Fq 'run: bash scripts/download_publication_bundle.sh "$(git rev-parse HEAD)"' "$root/.github/workflows/publish.yml"
grep -Fq 'TERLAN_PUBLICATION_PLAN:' "$root/.github/workflows/publish.yml"
grep -Fq 'and (.source_revision | test("^[0-9a-f]{12,40}$"))' \
  "$root/scripts/publish_release_from_dist.sh"
if grep -Fq 'startswith($plan.source_revision)' "$root/scripts/publish_release_from_dist.sh"; then
  echo 'Tag publication still rejects validated ancestor compiler artifacts.' >&2
  exit 1
fi
awk '/^      - name: Require an annotated version tag$/ { guard=1; next }
  guard && /^        run: \|$/ { body=1; next }
  body && /^          / { sub(/^          /, ""); print; next }
  body { exit }' "$root/.github/workflows/publish.yml" > "$temporary/tag-guard.sh"
test -s "$temporary/tag-guard.sh"
mkdir "$temporary/tag-bin"
cat > "$temporary/tag-bin/gh" <<'SH'
#!/bin/sh
test "$*" = 'auth setup-git --hostname github.com'
SH
chmod 700 "$temporary/tag-bin/gh"
for mode in annotated retry lightweight wrong-head wrong-event outside-main invalid-version; do
  fixture="$temporary/tag-$mode"
  git init --quiet --initial-branch=main "$fixture"
  (
    cd "$fixture"
    git config user.name 'Publication test'
    git config user.email 'publication@example.invalid'
    git config core.hooksPath /dev/null
    git config commit.gpgsign false
    git config tag.gpgsign false
    git commit --quiet --allow-empty -m Initial
    initial=$(git rev-parse HEAD)
    git commit --quiet --allow-empty -m Candidate
    revision=$(git rev-parse HEAD)
    git update-ref refs/remotes/origin/main "$revision"
    export RELEASE_TAG=v0.0.9 GITHUB_EVENT_NAME=push GITHUB_SHA="$revision" GITHUB_ENV="$fixture/environment"
    if [[ "$mode" == lightweight ]]; then git tag "$RELEASE_TAG";
    else git tag --annotate "$RELEASE_TAG" --message Release; fi
    case "$mode" in
      retry)
        git commit --quiet --allow-empty -m Workflow
        git update-ref refs/remotes/origin/main HEAD
        export GITHUB_EVENT_NAME=workflow_dispatch GITHUB_SHA="$(git rev-parse HEAD)"
        git checkout --quiet --detach "refs/tags/$RELEASE_TAG"
        ;;
      wrong-head) git checkout --quiet --detach "$initial" ;;
      wrong-event) export GITHUB_SHA="$initial" ;;
      outside-main) git update-ref refs/remotes/origin/main "$initial" ;;
      invalid-version) export RELEASE_TAG=v0.0.09 ;;
    esac
    status=0
    PATH="$temporary/tag-bin:$PATH" bash -euo pipefail "$temporary/tag-guard.sh" > "$temporary/tag-$mode.log" 2>&1 || status=$?
    case "$mode" in
      annotated|retry) test "$status" = 0; test "$(cat "$GITHUB_ENV")" = VERSION=0.0.9 ;;
      *) test "$status" != 0; test ! -e "$GITHUB_ENV" ;;
    esac
  )
done
echo 'Hosted tag guard regressions passed (7 scenarios).'

# With the built controller, also verify exact atomic ref updates using real Git.
if (( $# == 2 )); then
  vm=$1
  image=$2
  git init --bare --quiet --initial-branch=main "$temporary/remote.git"
  git init --quiet --initial-branch=main "$temporary/submission"
  (
    cd "$temporary/submission"
    git config user.name 'Publication test'
    git config user.email 'publication@example.invalid'
    git config core.hooksPath /dev/null
    git config commit.gpgsign false
    git config tag.gpgsign false
    printf '[workspace.package]\nversion = "0.0.9"\n' > Cargo.toml
    printf '/target/\n' > .gitignore
    git add .
    git commit --quiet -m Initial
    git remote add origin "$temporary/remote.git"
    git push --quiet origin main
    git commit --quiet --allow-empty -m Candidate
    revision=$(git rev-parse HEAD)
    mkdir "$temporary/bin"
    cat > "$temporary/bin/gh" <<'SH'
#!/bin/sh
case "$1 $2" in
  'auth status') exit 0 ;;
  'api repos/{owner}/{repo}/releases?per_page=100')
    echo '[{"tag_name":"v0.0.9","draft":false,"html_url":"https://github.com/fixture/repository/releases/tag/v0.0.9"}]' ;;
  *) exit 91 ;;
esac
SH
    chmod 700 "$temporary/bin/gh"
    PATH="$temporary/bin:$PATH" "$vm" run "$image" --script-eval -- submit 0.0.9 "$revision"
    test "$(git --git-dir="$temporary/remote.git" cat-file -t refs/tags/v0.0.9)" = tag
    test "$(git --git-dir="$temporary/remote.git" rev-parse 'refs/tags/v0.0.9^{commit}')" = "$revision"
    test "$(git --git-dir="$temporary/remote.git" rev-parse refs/heads/main)" = "$revision"
    tag_object=$(git rev-parse refs/tags/v0.0.9)
    PATH="$temporary/bin:$PATH" "$vm" run "$image" --script-eval -- submit 0.0.9 "$revision"
    test "$(git --git-dir="$temporary/remote.git" rev-parse refs/tags/v0.0.9)" = "$tag_object"
  )
  echo 'Real Git atomic submission and retry passed.'
fi
