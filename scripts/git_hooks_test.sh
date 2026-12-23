#!/usr/bin/env bash
# Exercise the Git boundary with tiny repositories and a staged fixture checker.
set -euo pipefail
trap 'status=$?; line=$LINENO; trap - ERR; echo "Git hook regression failed at line $line (status $status)" >&2; exit "$status"' ERR
unset TERLAN_HOOK_SHARED_TARGET TERLAN_HOOK_TERLAN_CACHE_DIR
unset TERLAN_HOOK_VALIDATION_RECEIPT_DIR TERLAN_TEST_FORCE_RERUN
unset CARGO_TARGET_DIR
# Exercise the default first. The override case below sets its own value.
unset CARGO_INCREMENTAL
export TERLAN_HOOK_TIMINGS=0
driver="$(cd "$(dirname "$0")" && pwd)/git_hooks.sh"
push_driver="$(cd "$(dirname "$0")" && pwd)/git_hooks/pre_push.sh"
version_filter="$(cd "$(dirname "$0")" && pwd)/git_hooks/filter_version_changes.cjs"
exact_cargo_test="$(cd "$(dirname "$0")" && pwd)/run_exact_cargo_test.sh"
mkdir -p target
temporary=$(mktemp -d "$(pwd)/target/git-hooks-test.XXXXXX")
trap 'result=$?; if (( result != 0 )); then cat "$temporary"/*.log >&2; fi; rm -rf "$temporary"' EXIT
while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)
# The authored grammar lives outside compiler package roots but must invalidate
# the staged compiler key; unrelated documentation must not invalidate it.
grammar_fixture="$temporary/grammar-input"
mkdir -p "$grammar_fixture/crates/terlan/src" "$grammar_fixture/docs/grammar"
cat > "$grammar_fixture/Cargo.toml" <<'TOML'
[workspace]
members = ["crates/terlan"]
resolver = "2"
TOML
cat > "$grammar_fixture/crates/terlan/Cargo.toml" <<'TOML'
[package]
name = "terlan"
version = "0.0.0"
edition = "2021"
TOML
printf 'pub fn fixture() {}\n' > "$grammar_fixture/crates/terlan/src/lib.rs"
printf 'Start ::= "one" .\n' > "$grammar_fixture/docs/grammar/TERLAN_SYNTAX_SPEC.ebnf"
cargo generate-lockfile --offline --manifest-path "$grammar_fixture/Cargo.toml" > "$temporary/grammar-input.log" 2>&1
git init --quiet --initial-branch=main "$grammar_fixture"
git -C "$grammar_fixture" add .
grammar_key_before=$(bash "$(dirname "$driver")/git_hooks/compiler_input_key.sh" "$grammar_fixture")
printf 'Start ::= "two" .\n' > "$grammar_fixture/docs/grammar/TERLAN_SYNTAX_SPEC.ebnf"
git -C "$grammar_fixture" add docs/grammar/TERLAN_SYNTAX_SPEC.ebnf
grammar_key_after=$(bash "$(dirname "$driver")/git_hooks/compiler_input_key.sh" "$grammar_fixture")
[[ "$grammar_key_before" != "$grammar_key_after" ]]
printf 'Unrelated documentation.\n' > "$grammar_fixture/docs/notes.md"
git -C "$grammar_fixture" add docs/notes.md
[[ "$grammar_key_after" == "$(bash "$(dirname "$driver")/git_hooks/compiler_input_key.sh" "$grammar_fixture")" ]]

git init --quiet --initial-branch=main "$temporary/unborn"
(
  cd "$temporary/unborn"
  mkdir -p scripts/git_hooks
  cp "$version_filter" scripts/git_hooks/
  printf 'test -f new.txt\n' > scripts/git_hooks/check.sh
  touch new.txt
  git add .
  bash "$driver" check > "$temporary/unborn.log" 2>&1
)
git init --quiet --initial-branch=main "$temporary/repo"
cd "$temporary/repo"
git config user.name 'Hook regression test'
git config user.email 'hooks@example.invalid'
git config core.hooksPath /dev/null
mkdir -p scripts/git_hooks
cp "$version_filter" scripts/git_hooks/
cat > scripts/git_hooks/check.sh <<'CHECK'
set -eu
test "$(cat tracked.txt)" = good
test -z "${GIT_INDEX_FILE:-}"
test "$2" = "$(git -C "$(git remote get-url origin)" rev-parse HEAD)"
test -L target/debug
test "$(readlink target/debug)" = "$CARGO_TARGET_DIR/debug"
if test -n "${EXPECTED_HOOK_CARGO_HOME:-}"; then
  if test "$EXPECTED_HOOK_CARGO_HOME" = unset; then
    test -z "${CARGO_HOME:-}"
  else
    test "$CARGO_HOME" = "$EXPECTED_HOOK_CARGO_HOME"
  fi
fi
if test -n "${EXPECTED_HOOK_TARGET_DIR:-}"; then
  test "$CARGO_TARGET_DIR" = "$EXPECTED_HOOK_TARGET_DIR"
fi
test "$CARGO_INCREMENTAL" = "${EXPECTED_HOOK_CARGO_INCREMENTAL:-0}"
if test -n "${EXPECTED_HOOK_CARGO_PROFILE_DEV_DEBUG:-}"; then
  test "${CARGO_PROFILE_DEV_DEBUG:-unset}" = "$EXPECTED_HOOK_CARGO_PROFILE_DEV_DEBUG"
fi
for descriptor in /proc/$$/fd/*; do
  target=$(readlink "$descriptor" 2>/dev/null || true)
  case "$target" in
    */terlan-publication.lock|*/validation.lock)
      echo "Validation child inherited hook lease: $target" >&2
      exit 1
      ;;
  esac
done
CHECK
printf 'initial\n' > tracked.txt
printf 'original\n' > marker.txt
git add .
git commit --quiet -m Initial

# A bypassed commit cannot advance the validated-tree ref. The next ordinary
# hook therefore includes its Terlan paths in the cumulative style input.
git init --quiet --initial-branch=main "$temporary/cumulative"
(
  cd "$temporary/cumulative"
  git config user.name 'Hook regression test'
  git config user.email 'hooks@example.invalid'
  git config core.hooksPath /dev/null
  mkdir -p scripts/git_hooks
  cp "$version_filter" scripts/git_hooks/
  cat > scripts/git_hooks/check.sh <<'CHECK'
set -eu
if grep -Fxq trigger.txt "$1"; then
  # The clone already exists. Its revision must follow the parent even
  # when the previous commit bypassed validation.
  test "$(git rev-parse HEAD)" = "$2"
  test "$(git diff --cached --name-only)" = trigger.txt
  grep -Fxq bypassed.terl "$1"
  test "${TERLAN_HOSTED_TERLAN_SCOPE:-complete}" = complete
  grep -Fxq bypassed.terl "$3"
  grep -Fxq trigger.txt "$3"
  test -n "$4"
  test "$(git cat-file -t "$4")" = tree
fi
CHECK
  printf 'initial\n' > seed.txt
  git add .
  git commit --quiet -m Initial
  printf 'validated\n' > seed.txt
  git add seed.txt
  bash "$driver" check > "$temporary/cumulative-first.log" 2>&1
  git commit --quiet -m Validated
  head=$(git rev-parse HEAD)
  printf 'refs/heads/main %s refs/heads/main %s\n' "$head" "$head" \
    | bash "$push_driver" origin unused
  printf 'module bypassed.\n' > bypassed.terl
  git add bypassed.terl
  git commit --quiet -m Bypassed
  head=$(git rev-parse HEAD)
  # A receipt from the retired partial check must never authorize this tree.
  git update-ref refs/terlan/precommit-validated-tree "$(git rev-parse HEAD^{tree})"
  if printf 'refs/heads/main %s refs/heads/main %s\n' "$head" "$head" \
    | bash "$push_driver" origin unused > "$temporary/cumulative-push.log" 2>&1; then
    echo 'Pre-push accepted a tree from a bypassed commit' >&2
    exit 1
  fi
  grep -q 'has not passed the full pre-commit hook' "$temporary/cumulative-push.log"
  printf 'trigger\n' > trigger.txt
  git add trigger.txt
  TERLAN_HOSTED_TERLAN_SCOPE=checks bash "$driver" check > "$temporary/cumulative-second.log" 2>&1
)

# Partially staged files: validate the good index, preserve the bad working copy.
printf 'good\n' > tracked.txt
git add tracked.txt
printf 'unstaged\n' > tracked.txt
printf 'untracked\n' > keep.txt
bash "$driver" check > "$temporary/pass.log" 2>&1
test "$(cat tracked.txt)" = unstaged
test "$(cat keep.txt)" = untracked
test "$(git show :tracked.txt)" = good

# A publication wait owns one exact main revision across every worktree. The
# hook must reject a concurrent commit before starting staged validation.
exec 7>>.git/terlan-publication.lock
flock --exclusive 7
if bash "$driver" check > "$temporary/publication-lock.log" 2>&1; then
  echo 'Hook ignored the active shared publication lease' >&2; exit 1
fi
grep -q 'publication owns main' "$temporary/publication-lock.log"
flock --unlock 7
exec 7>&-

# Default Cargo artifacts are isolated; explicit relative overrides remain supported.
env -u CARGO_HOME EXPECTED_HOOK_CARGO_HOME=unset \
  EXPECTED_HOOK_TARGET_DIR="$PWD/target/git-hooks/build" \
  bash "$driver" check > "$temporary/cargo-default.log" 2>&1
CARGO_HOME=custom-cache EXPECTED_HOOK_CARGO_HOME="$PWD/custom-cache" \
  bash "$driver" check > "$temporary/cargo-explicit.log" 2>&1
env -u CARGO_INCREMENTAL EXPECTED_HOOK_CARGO_INCREMENTAL=0 \
  bash "$driver" check > "$temporary/incremental-default.log" 2>&1
CARGO_INCREMENTAL=1 EXPECTED_HOOK_CARGO_INCREMENTAL=1 \
  bash "$driver" check > "$temporary/incremental-explicit.log" 2>&1
env -u CARGO_PROFILE_DEV_DEBUG EXPECTED_HOOK_CARGO_PROFILE_DEV_DEBUG=unset \
  bash "$driver" check > "$temporary/debug-default.log" 2>&1
CARGO_PROFILE_DEV_DEBUG=1 EXPECTED_HOOK_CARGO_PROFILE_DEV_DEBUG=1 \
  bash "$driver" check > "$temporary/debug-explicit.log" 2>&1

# Changing the worker budget must reach the staged checker even after a hit.
(
  unset TERLAN_TEST_THREADS TERLAN_BUILD_JOBS RUST_TEST_THREADS
  export TERLAN_TEST_THREADS=1 TERLAN_BUILD_JOBS=1 RUST_TEST_THREADS=1
  bash "$driver" check > "$temporary/serial.log" 2>&1
  bash "$driver" check > "$temporary/serial-retry.log" 2>&1
  grep -Fq 'reuse passed staged tree' "$temporary/serial-retry.log"
  for setting in TERLAN_TEST_THREADS TERLAN_BUILD_JOBS RUST_TEST_THREADS; do
    env "$setting=3" bash "$driver" check > "$temporary/$setting.log" 2>&1
    grep -Fq 'validating staged tree' "$temporary/$setting.log"
  done
)

# A good working copy cannot hide a broken staged candidate.
printf 'bad\n' > tracked.txt
git add tracked.txt
printf 'good\n' > tracked.txt
if bash "$driver" check > "$temporary/fail.log" 2>&1; then
  echo 'Hook accepted broken staged content' >&2; exit 1
fi
test "$(git show :tracked.txt)" = bad
test "$(cat tracked.txt)" = good

# `git commit --only` uses an alternate index; it must not leak into the clone.
cp .git/index "$temporary/alternate-index"
GIT_INDEX_FILE="$temporary/alternate-index" git add tracked.txt
GIT_INDEX_FILE="$temporary/alternate-index" bash "$driver" check > "$temporary/alternate.log" 2>&1
test "$(git show :tracked.txt)" = bad
test "$(GIT_INDEX_FILE="$temporary/alternate-index" git show :tracked.txt)" = good

# Concurrent checks cannot reset a snapshot that is currently being validated.
mkdir -p target/git-hooks
lock_ready="$temporary/validation-lock.ready"
lock_wait="$temporary/validation-lock.wait"
mkfifo "$lock_wait"
(
  exec 9>target/git-hooks/validation.lock
  flock --exclusive 9
  touch "$lock_ready"
  read -r _ < "$lock_wait"
) &
lock_owner=$!
while [[ ! -f "$lock_ready" ]]; do sleep 0.01; done
if bash "$driver" check > "$temporary/locked.log" 2>&1; then
  echo 'Hook ignored the active snapshot lock' >&2; exit 1
fi
kill "$lock_owner"
wait "$lock_owner" 2>/dev/null || true
rm -f "$lock_ready" "$lock_wait"

# Kernel locks are released automatically when a killed owner exits.
GIT_INDEX_FILE="$temporary/alternate-index" \
  bash "$driver" check > "$temporary/recovered-lock.log" 2>&1

# Stage a checker that changes the real index while it runs: approval must fail.
cat > scripts/git_hooks/check.sh <<'CHECK'
set -eu
original=$(git remote get-url origin)
printf 'changed-during-validation\n' > "$original/tracked.txt"
git -C "$original" add tracked.txt
CHECK
git add tracked.txt scripts/git_hooks/check.sh
if bash "$driver" check > "$temporary/race.log" 2>&1; then
  echo 'Hook accepted an index changed during validation' >&2; exit 1
fi
grep -q 'index or HEAD changed' "$temporary/race.log"

# Deleted paths stay in the plan, and snapshot-side repairs cannot pass.
cat > scripts/git_hooks/check.sh <<'CHECK'
set -eu
grep -Fx tracked.txt "$1"
test ! -e tracked.txt
printf 'repair\n' >> marker.txt
CHECK
git rm --quiet --force tracked.txt
git add scripts/git_hooks/check.sh
if bash "$driver" check > "$temporary/repair.log" 2>&1; then
  echo 'Hook accepted a checker that repaired staged source' >&2; exit 1
fi
grep -q '^+repair' "$temporary/repair.log"

# Installation preserves custom hook configurations.
if bash "$driver" install > "$temporary/install.log" 2>&1; then
  echo 'Hook installer replaced custom hooks' >&2; exit 1
fi
test "$(git config --get core.hooksPath)" = /dev/null

# Grammar and generated binding drift must stop documentation-only commits
# before the optimized build, using the real checker with bounded stand-ins.
mkdir -p "$temporary/early-bindings/bin" "$temporary/early-bindings/cache/debug" \
  "$temporary/early-bindings/scripts"

cat > "$temporary/early-bindings/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
case "$*" in
  'check --locked -p terlan --lib --bin terlc --bin terlan-vm') exit 0 ;;
  *'--release'*) exit 99 ;;
  *) exit 97 ;;
esac
CARGO
printf '#!/usr/bin/env bash\nexit 0\n' > "$temporary/early-bindings/bin/make"
printf 'exit 0\n' > "$temporary/early-bindings/scripts/build_artifact_bootstrap_test.sh"
# Readability must check unchanged tracked Terlan files and fail before
# release-profile work. The release build sentinel makes ordering observable.
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
if [[ "$*" == 'run scripts/git_hooks/scripts/Plan.terls -- changes.txt' ]]; then
  printf 'preflight:release-manifest\npreflight:terlan-format\nshell\n'
  exit 0
fi
if [[ "$*" == 'run scripts/ci/scripts/CheckRustFormatting.terls -- --paths-file changes.txt' ]]; then
  exit 0
fi
if [[ "$*" == 'lint --only TL0009 --only TL0010 std/core/Int.terl' ]]; then exit 35; fi
exit 96
TERLC
chmod +x "$temporary/early-bindings/bin/"* "$temporary/early-bindings/cache/debug/terlc"
for companion in terlan-vm terlan-native-worker terlan-quality; do
  printf '#!/usr/bin/env bash\nexit 0\n' \
    > "$temporary/early-bindings/cache/debug/$companion"
  chmod +x "$temporary/early-bindings/cache/debug/$companion"
done
refresh_early_toolchain() {
  bash "$(dirname "$driver")/git_hooks/toolchain_digest.sh" \
    "$temporary/early-bindings/cache/debug" \
    > "$temporary/early-bindings/cache/.terlan-compiler-binaries"
}
mkdir -p "$temporary/early-bindings/std/core"
printf 'module std.core.Int.\n' > "$temporary/early-bindings/std/core/Int.terl"
git init --quiet --initial-branch=main "$temporary/early-bindings"
git -C "$temporary/early-bindings" add std/core/Int.terl
printf 'README.md\n' > "$temporary/early-bindings/changes.txt"
(
  cd "$temporary/early-bindings"
  bash "$(dirname "$driver")/git_hooks/compiler_input_key.sh" "$PWD" > cache/.terlan-compiler-input
  refresh_early_toolchain
)
(
  cd "$temporary/early-bindings"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-readability.log" 2>&1 || status=$?
  test "$status" = 35
)
git -C "$temporary/early-bindings" rm --cached -q std/core/Int.terl
# A broad formatter lane may be selected for a non-Terlan hook change. The
# driver must not invoke lint or fmt with an empty path list.
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
if [[ "$*" == 'run scripts/git_hooks/scripts/Plan.terls -- changes.txt' ]]; then
  printf 'preflight:terlan-format\nshell\n'
  exit 0
fi
case "$1" in lint|fmt) exit 41 ;; esac
exit 0
TERLC
chmod +x "$temporary/early-bindings/cache/debug/terlc"
refresh_early_toolchain
printf 'scripts/git_hooks/check.sh\n' > "$temporary/early-bindings/changes.txt"
(
  cd "$temporary/early-bindings"
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/empty-terlan-format.log" 2>&1
)
printf '#!/usr/bin/env bash\nexit 0\n' > "$temporary/early-bindings/bin/make"
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
if [[ "$*" == 'run scripts/git_hooks/scripts/Plan.terls -- changes.txt' ]]; then
  printf 'preflight:grammar\nshell\n'
  exit 0
fi
test "$TERLAN_EBNF_ROOT" = "$PWD"
test "$TERLAN_EBNF_COMPILER" = "$0"
test "$*" = 'run scripts/self_validation/EbnfValidator.terls'
exit 39
TERLC
chmod +x "$temporary/early-bindings/bin/"* "$temporary/early-bindings/cache/debug/terlc"
refresh_early_toolchain
printf 'README.md\n' > "$temporary/early-bindings/changes.txt"
(
  cd "$temporary/early-bindings"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-grammar.log" 2>&1 || status=$?
  test "$status" = 39
)
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
if [[ "$*" == 'run scripts/git_hooks/scripts/Plan.terls -- changes.txt' ]]; then
  printf 'preflight:grammar\npreflight:js-bindings\nshell\n'
  exit 0
fi
if [[ "$*" == 'run scripts/self_validation/EbnfValidator.terls' ]]; then exit 0; fi
if [[ "$*" == 'run scripts/ci/scripts/SyncSyntaxContractArtifacts.terls -- --check' ]]; then
  test "$TERLAN_SYNTAX_ARTIFACT_ROOT" = "$PWD"
  test "$TERLAN_SYNTAX_ARTIFACT_COMPILER" = "$0"
  exit 0
fi
test "$TERLAN_JS_BINDINGS_ROOT" = "$PWD"
test "$TERLAN_JS_BINDINGS_TERLC" = "$0"
test "$*" = 'test scripts/self_validation/JsBindingsDriftTest.terl'
exit 37
TERLC
chmod +x "$temporary/early-bindings/bin/"* "$temporary/early-bindings/cache/debug/terlc"
refresh_early_toolchain
printf 'README.md\n' > "$temporary/early-bindings/changes.txt"
(
  cd "$temporary/early-bindings"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-bindings.log" 2>&1 || status=$?
  test "$status" = 37
)
# The local planner owns both checks. A failed entry point must stop
# before the plan test, and a failed round trip must also block admission.
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
case "$*" in
  'run scripts/git_hooks/scripts/Plan.terls -- changes.txt')
    printf 'preflight:release-control\nshell\n' ;;
  'run scripts/release_control/scripts/Release.terls -- self-test')
    echo entry >> release.calls
    exit "$ENTRY_STATUS" ;;
  'test scripts/release_control/src/release_control/CandidatePlanTest.terl')
    echo plan >> release.calls
    exit 48 ;;
  *) exit 99 ;;
esac
TERLC
refresh_early_toolchain
(
  cd "$temporary/early-bindings"
  for entry in 47 0; do
    : > release.calls
    status=0
    ENTRY_STATUS=$entry PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
      bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
      > "$temporary/early-release-$entry.log" 2>&1 || status=$?
    if [[ "$entry" = 47 ]]; then
      test "$status" = 47
      printf '%s\n' entry | cmp - release.calls
    else
      test "$status" = 48
      printf '%s\n' entry plan | cmp - release.calls
    fi
  done
)
# Both negative API contracts must run before the optimized compiler build.
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
if [[ "$*" == 'run scripts/git_hooks/scripts/Plan.terls -- changes.txt' ]]; then
  printf 'preflight:grammar\npreflight:js-bindings\npreflight:negative-api\nshell\n'
  exit 0
fi
if [[ "$*" == 'run scripts/self_validation/EbnfValidator.terls' ]]; then exit 0; fi
if [[ "$*" == 'run scripts/ci/scripts/SyncSyntaxContractArtifacts.terls -- --check' ]]; then
  test "$TERLAN_SYNTAX_ARTIFACT_ROOT" = "$PWD"
  test "$TERLAN_SYNTAX_ARTIFACT_COMPILER" = "$0"
  exit 0
fi
if [[ "$*" == 'test scripts/self_validation/JsBindingsDriftTest.terl' ]]; then
  exit 0
fi
test "$TERLAN_REPOSITORY_ROOT" = "$PWD"
test "$TERLAN_STDLIB_VALIDATION_TERLC" = "$0"
test "$1" = run
test "$2" = scripts/self_validation/StdlibValidationMain.terl
test "$3" = --
case "$4" in negative-api|io-negative-api) ;; *) exit 98 ;; esac
if [[ "$4" == "$HOOK_NEGATIVE_FAIL" ]]; then exit 38; fi
TERLC
refresh_early_toolchain
for contract in negative-api io-negative-api; do
  (
    cd "$temporary/early-bindings"
    status=0
    PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_NEGATIVE_FAIL="$contract" \
      bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
      > "$temporary/early-$contract.log" 2>&1 || status=$?
    test "$status" = 38
  )
done
# A selected Rust lane must fail before broad preflight gates, and its failure
# must propagate without executing the later gate.
cp "$exact_cargo_test" "$temporary/early-bindings/scripts/run_exact_cargo_test.sh"
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
case "$*" in
  'run scripts/git_hooks/scripts/Plan.terls -- changes.txt')
    printf 'preflight:negative-api\n%s\nshell\n' "${HOOK_TEST_LANE:-commands-doctor}"
    ;;
  'test '*)
    printf 'late-contract\n' >> "$HOOK_ORDER_CALLS"
    exit 0
    ;;
  'run scripts/self_validation/StdlibValidationMain.terl -- negative-api')
    printf 'late-negative-api\n' >> "$HOOK_ORDER_CALLS"
    exit 43
    ;;
  *) exit 98 ;;
esac
TERLC
cat > "$temporary/early-bindings/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
if [[ "${1:-}" == -Vv ]]; then printf 'cargo fixture 1\n'; exit 0; fi
printf 'cargo:%s\n' "$*" >> "$HOOK_ORDER_CALLS"
exit "${HOOK_CARGO_STATUS:-42}"
CARGO
chmod +x "$temporary/early-bindings/cache/debug/terlc" \
  "$temporary/early-bindings/bin/cargo" \
  "$temporary/early-bindings/scripts/run_exact_cargo_test.sh"
refresh_early_toolchain
(
  cd "$temporary/early-bindings"
  calls="$temporary/early-rust-order.calls"
  : > "$calls"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_ORDER_CALLS="$calls" \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-rust-order.log" 2>&1 || status=$?
  test "$status" = 42
  grep -Fq 'cargo:test --profile dev --locked -p terlan --lib --features validation-union commands::doctor::doctor_test' "$calls"
  test "$(wc -l < "$calls")" = 1
  grep -Fq 'early affected Rust lane failed: commands-doctor' \
    "$temporary/early-rust-order.log"
)
# Exit status 2 is a normal command failure, not an unsupported-lane marker.
# It must stop immediately instead of deferring the lane to the broad plan.
(
  cd "$temporary/early-bindings"
  calls="$temporary/early-rust-status-two.calls"
  : > "$calls"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
    HOOK_ORDER_CALLS="$calls" HOOK_CARGO_STATUS=2 \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-rust-status-two.log" 2>&1 || status=$?
  test "$status" = 2
  test "$(wc -l < "$calls")" = 1
  grep -Fq 'early affected Rust lane failed: commands-doctor' \
    "$temporary/early-rust-status-two.log"
)
# The compiler lane covers the command consumers in one libtest process.
(
  cd "$temporary/early-bindings"
  calls="$temporary/early-compiler.calls"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_TEST_LANE=compiler \
    HOOK_ORDER_CALLS="$calls" HOOK_CARGO_STATUS=101 \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-compiler.log" 2>&1 || status=$?
  test "$status" = 101
  test "$(wc -l < "$calls")" = 1
  grep -Fq -- '-- compiler::' "$calls"
  grep -Fq 'tests::check_target_profile_progression_test::' "$calls"
  grep -Fq 'tests::emit_js_test::' "$calls"
  grep -Fq 'commands::doc::validation::' "$calls"
  grep -Fq 'commands::emit_js::direct_ast_test::' "$calls"
  grep -Fq 'commands::test::test_command_test::execution_cases::closure::' "$calls"
  grep -Fq 'early affected Rust lane failed: compiler' "$temporary/early-compiler.log"
)
# Later successful Terlan tests must never mask a failed Rust suite.
(
  cd "$temporary/early-bindings"
  calls="$temporary/early-native-ir.calls"
  : > "$calls"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_TEST_LANE=native-ir \
    HOOK_ORDER_CALLS="$calls" HOOK_CARGO_STATUS=101 \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-native-ir.log" 2>&1 || status=$?
  test "$status" = 101
  grep -Fq 'compiler::native_ir::' "$calls"
  grep -Fq 'runtime::vm::pure_native::effect_execution_test::' "$calls"
  test "$(wc -l < "$calls")" = 1
  grep -Fq 'early affected Rust lane failed: native-ir' "$temporary/early-native-ir.log"
  test -z "$(find cache -name 'native-ir-*.passed' -print -quit)"
)
# Successful affected Rust lanes are sealed by their admitted inputs. A retry
# reuses that result, while an explicit forced run executes it again.
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
case "$*" in
  'run scripts/git_hooks/scripts/Plan.terls -- changes.txt')
    printf 'commands-doctor\n'
    ;;
  *) exit 98 ;;
esac
TERLC
cat > "$temporary/early-bindings/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
if [[ "${1:-}" == -Vv ]]; then printf 'cargo fixture 1\n'; exit 0; fi
printf 'cargo:%s\n' "$*" >> "$HOOK_ORDER_CALLS"
printf 'running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n'
CARGO
chmod +x "$temporary/early-bindings/cache/debug/terlc" \
  "$temporary/early-bindings/bin/cargo"
refresh_early_toolchain
(
  cd "$temporary/early-bindings"
  unset TERLAN_TEST_THREADS
  calls="$temporary/early-rust-cache.calls"
  : > "$calls"
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_ORDER_CALLS="$calls" \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-rust-cache-first.log" 2>&1
  test "$(wc -l < "$calls")" = 1
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_ORDER_CALLS="$calls" \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-rust-cache-reused.log" 2>&1
  test "$(wc -l < "$calls")" = 1
  grep -Fq 'reuse affected Rust lane commands-doctor' \
    "$temporary/early-rust-cache-reused.log"
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_ORDER_CALLS="$calls" \
    TERLAN_TEST_FORCE_RERUN=1 \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-rust-cache-forced.log" 2>&1
  test "$(wc -l < "$calls")" = 2
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_ORDER_CALLS="$calls" \
    TERLAN_TEST_THREADS=2 \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/early-rust-cache-thread-change.log" 2>&1
  test "$(wc -l < "$calls")" = 3
)
# Hosted compiler CI builds the candidate once, then lets the canonical
# disjoint suites own Rust execution without replaying focused lanes.
(
  cd "$temporary/early-bindings"
  calls="$temporary/hosted-affected-rust.calls"
  : > "$calls"
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_ORDER_CALLS="$calls" \
    TERLAN_HOSTED_AFFECTED_RUST_LANES=skip \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/hosted-affected-rust.log" 2>&1
  test ! -s "$calls"
  grep -Fq 'canonical hosted suites own affected Rust lane: commands-doctor' \
    "$temporary/hosted-affected-rust.log"
)
# A skipped hosted workspace lane still owns proof runtime-oracle coverage.
# Proof validation must not launch the complete canonical Rust suite again.
mkdir -p "$temporary/early-bindings/scripts/git_hooks"
cat > "$temporary/early-bindings/scripts/git_hooks/proof_evidence.sh" <<'PROOF'
#!/usr/bin/env bash
exit "${PROOF_PREFLIGHT_STATUS:-0}"
PROOF
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
case "$*" in
  'run scripts/git_hooks/scripts/Plan.terls -- changes.txt')
    printf 'workspace\nproofs\n'
    ;;
  *) exit 98 ;;
esac
TERLC
cat > "$temporary/early-bindings/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
if [[ "${1:-}" == -Vv ]]; then printf 'cargo fixture 1\n'; exit 0; fi
exit 42
CARGO
chmod +x "$temporary/early-bindings/cache/debug/terlc" \
  "$temporary/early-bindings/bin/cargo"
refresh_early_toolchain
(
  cd "$temporary/early-bindings"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
    TERLAN_HOSTED_AFFECTED_RUST_LANES=skip \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/hosted-proof-owner.log" 2>&1 || status=$?
  test "$status" != 0
  grep -Fq 'pre-commit: early proof evidence' "$temporary/hosted-proof-owner.log"
  grep -Fq 'canonical hosted suites own affected Rust lane: workspace' \
    "$temporary/hosted-proof-owner.log"
  if grep -Fq 'canonical Rust suite required by proof runtime oracles' \
    "$temporary/hosted-proof-owner.log"; then
    echo 'Hosted proof validation replayed the canonical Rust suite' >&2
    exit 1
  fi
)
# A failed proof preflight stops before any affected Rust lane is selected.
(
  cd "$temporary/early-bindings"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
    TERLAN_HOSTED_AFFECTED_RUST_LANES=skip PROOF_PREFLIGHT_STATUS=9 \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/failed-proof-preflight.log" 2>&1 || status=$?
  test "$status" = 9
  grep -Fq 'pre-commit: early proof evidence' "$temporary/failed-proof-preflight.log"
  if grep -Fq 'canonical hosted suites own affected Rust lane:' \
    "$temporary/failed-proof-preflight.log"; then
    echo 'Rust lane ran after failed proof preflight' >&2
    exit 1
  fi
)
# Compiler-heavy Rust lanes must divide host capacity between the Rust test
# harness and each test's bounded compiler workers instead of multiplying both.
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
case "$*" in
  'run scripts/git_hooks/scripts/Plan.terls -- changes.txt')
    printf 'commands-vm-artifact\n'
    ;;
  *) exit 98 ;;
esac
TERLC
cat > "$temporary/early-bindings/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
if [[ "${1:-}" == -Vv ]]; then printf 'cargo fixture 1\n'; exit 0; fi
printf 'cargo:%s:tests=%s:builds=%s\n' "$*" \
  "${RUST_TEST_THREADS:-unset}" "${TERLAN_BUILD_JOBS:-unset}" >> "$HOOK_ORDER_CALLS"
if [[ "${1:-}" == test ]]; then printf 'running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n'; fi
CARGO
chmod +x "$temporary/early-bindings/cache/debug/terlc" \
  "$temporary/early-bindings/bin/cargo"
refresh_early_toolchain
(
  cd "$temporary/early-bindings"
  calls="$temporary/compiler-heavy-rust.calls"
  : > "$calls"
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_ORDER_CALLS="$calls" \
    RUST_TEST_THREADS=2 TERLAN_BUILD_JOBS=3 TERLAN_TEST_FORCE_RERUN=1 \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/compiler-heavy-rust.log" 2>&1
  grep -Fq 'cargo:test --profile dev --locked -p terlan --lib --features validation-union commands::build::vm_artifact:::tests=2:builds=3' "$calls"
  grep -Fq 'cargo:test --profile dev --locked -p terlan --lib --features validation-union commands::build::build_test::tests::artifact_test::vm_artifacts:::tests=2:builds=3' "$calls"
  grep -Fq 'compiler-heavy Rust shape: tests=2 builds=3' \
    "$temporary/compiler-heavy-rust.log"
)
# Run-command changes own their focused Rust tests instead of the catch-all
# commands suite.
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
case "$*" in
  'run scripts/git_hooks/scripts/Plan.terls -- changes.txt')
    printf 'commands-run\n'
    ;;
  *) exit 98 ;;
esac
TERLC
cat > "$temporary/early-bindings/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
if [[ "${1:-}" == -Vv ]]; then printf 'cargo fixture 1\n'; exit 0; fi
printf 'cargo:%s\n' "$*" >> "$HOOK_ORDER_CALLS"
if [[ "${1:-}" == test ]]; then printf 'running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n'; fi
CARGO
chmod +x "$temporary/early-bindings/cache/debug/terlc" \
  "$temporary/early-bindings/bin/cargo"
refresh_early_toolchain
(
  cd "$temporary/early-bindings"
  calls="$temporary/commands-run.calls"
  : > "$calls"
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" HOOK_ORDER_CALLS="$calls" \
    TERLAN_TEST_FORCE_RERUN=1 \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/commands-run.log" 2>&1
  grep -Fqx 'cargo:test --profile dev --locked -p terlan --lib --features validation-union commands::run::' "$calls"
  grep -Fq 'early affected Rust lane passed: commands-run' \
    "$temporary/commands-run.log"
)
# Native generation drift must stop before optimized builds. The real planner
# separately tests the changed-path classification; this checks execution order
# and failure propagation through the actual hook checker.
cat > "$temporary/early-bindings/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
set -eu
case "$*" in
  'run scripts/git_hooks/scripts/Plan.terls -- changes.txt')
    printf 'shell\n'
    if [[ "$HOOK_NATIVE_SELECTED" == yes ]]; then printf 'native-bindings\n'; fi
    ;;
  *) exit 98 ;;
esac
TERLC
cat > "$temporary/early-bindings/bin/make" <<'MAKE'
#!/usr/bin/env bash
if [[ "$*" == '--no-print-directory native-binding-consistency-check' ]]; then
  printf '%s\n' "$*" >> "$HOOK_NATIVE_CALLS"
  exit "${HOOK_NATIVE_FAILURE:-0}"
fi
exit 0
MAKE
chmod +x "$temporary/early-bindings/cache/debug/terlc" "$temporary/early-bindings/bin/make"
refresh_early_toolchain
for scenario in failure success unrelated; do
  (
    cd "$temporary/early-bindings"
    selected=yes
    failure=0
    expected=0 # Unselected optimized artifacts must not be built.
    if [[ "$scenario" == failure ]]; then failure=41; expected=41; fi
    if [[ "$scenario" == unrelated ]]; then selected=no; fi
    calls="$temporary/native-$scenario.calls"
    : > "$calls"
    status=0
    PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
      HOOK_NATIVE_SELECTED="$selected" HOOK_NATIVE_FAILURE="$failure" HOOK_NATIVE_CALLS="$calls" \
      bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
      > "$temporary/native-$scenario.log" 2>&1 || status=$?
    test "$status" = "$expected"
    if [[ "$selected" == yes ]]; then
      test "$(wc -l < "$calls")" = 1
    else
      test ! -s "$calls"
    fi
  )
done

# Release-facing source changes must execute the concrete installer validator
# before the broader repository contract. This would have caught stale getter
# spellings during the struct-field migration rather than at publication time.
release_install_line=$(grep -n -F 'make --no-print-directory vm-release-install-validation-check' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
test -n "$release_install_line"
release_contract_body=$(sed -n '/^run_release_contract_lane() {/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
bootstrap_body=$(sed -n '/^    bootstrap)/,/^      ;;/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
publication_test_pattern='cargo '
publication_test_pattern+='test --profile dev --locked -p terlan-test-orchestrator --test integration publish_preflight::'
grep -Fq "$publication_test_pattern" <<< "$bootstrap_body"
grep -Fq 'ensure_quality_tools' <<< "$release_contract_body"
grep -Fq 'reuse latest validation quality tool' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq '"$quality_path" rust-docs' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'link the exact staged test orchestrator' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq 'ensure_optimized_compiler' <<< "$release_contract_body" \
  || grep -Fq 'run_artifact_budget' <<< "$release_contract_body"; then
  echo 'Release contract rebuilt optimized compiler tools unnecessarily' >&2; exit 1
fi
grep -Fq 'TERLAN_VALIDATION_BOOTSTRAPPED=1' <<< "$release_contract_body"
grep -Fq 'TERLAN_QUALITY=$quality_path' <<< "$release_contract_body"
if grep -Eq 'repository-build-release-contract-check|build_typed_validator|ensure_orchestrator' \
  <<< "$release_contract_body"; then
  echo 'Release contract still executes broad inventory validation' >&2
  exit 1
fi
early_release_contract_line=$(grep -n -F "echo 'pre-commit: early release and install contract'" \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
early_artifact_bootstrap_line=$(grep -n -F \
  "echo 'pre-commit: early artifact bootstrap ownership'" \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
affected_rust_loop_line=$(grep -n -F 'run_cached_affected_rust_lane "$lane"' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
test -n "$early_release_contract_line"
test -n "$early_artifact_bootstrap_line"
test -n "$affected_rust_loop_line"
test "$early_release_contract_line" -lt "$affected_rust_loop_line"
test "$early_artifact_bootstrap_line" -lt "$affected_rust_loop_line"
test "$(grep -Fc 'bash scripts/build_artifact_bootstrap_test.sh' \
  "$(dirname "$driver")/git_hooks/check.sh")" = 1
repository_contract_recipe=$(awk '
  /^repository-build-release-contract-check:/ { active=1 }
  active && !/^repository-build-release-contract-check:/ \
    && /^[^[:space:]#][^=]*:/ { exit }
  active { print }
' "$(dirname "$driver")/../Makefile")
test "$(grep -Fc '$(TERLAN_REPOSITORY_VALIDATION)' <<< "$repository_contract_recipe")" = 1
if grep -Fq '$(TERLAN_REPOSITORY_VALIDATION) build-plan-report' <<< "$repository_contract_recipe"; then
  echo 'Repository build-plan report was validated in a second compiler process' >&2; exit 1
fi

# Formatting follows changed source inputs. A commit must not silently restore
# the former whole-workspace Rust style pass.
grep -Fq 'CheckRustFormatting.terls -- --paths-file "$changes"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq "echo 'pre-commit: early changed Rust file headroom'" \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq -- '-- file-headroom-changed-check "$validated_tree" "$candidate_commit"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq '"$changes" "$base" "$cumulative_changes" "$validated_tree"' \
  "$driver"
grep -Fq 'awk '\''/\.rs$/ { found = 1 } END { exit found ? 0 : 1 }'\'' "$cumulative_changes"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'run_cached_terlan_script.sh' \
  "$(dirname "$driver")/git_hooks/check.sh"
headroom_line=$(grep -n -F 'run_changed_rust_headroom "$terlc"' \
  "$(dirname "$driver")/git_hooks/check.sh" | head -1 | cut -d: -f1)
deferred_headroom_line=$(grep -n -F 'run_changed_rust_headroom "$terlc"' \
  "$(dirname "$driver")/git_hooks/check.sh" | tail -1 | cut -d: -f1)
candidate_build_line=$(grep -n -F 'if [[ "$compiler_build" == true ]]; then' \
  "$(dirname "$driver")/git_hooks/check.sh" | tail -1 | cut -d: -f1)
test -n "$headroom_line"
test -n "$deferred_headroom_line"
test -n "$candidate_build_line"
test "$headroom_line" -lt "$candidate_build_line"
test "$deferred_headroom_line" -gt "$candidate_build_line"
grep -Fq 'reuse hosted changed Rust file headroom' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq '"$exact_compiler_inputs" == true' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'defer changed Rust headroom until exact compiler bootstrap' \
  "$(dirname "$driver")/git_hooks/check.sh"

# Compiled Terlan policy scripts are reused until either their source closure
# or one of the executing binaries changes. Policy arguments do not invalidate
# the image because they are runtime inputs.
mkdir -p "$temporary/cached-script/bin" "$temporary/cached-script/project"
printf '%s\n' 'module fixture.Policy.' \
  > "$temporary/cached-script/project/Policy.terls"
printf '%s\n' \
  '#!/usr/bin/env bash' \
  'set -eu' \
  'printf "compiler:%s\n" "$*" >> "$CACHED_SCRIPT_CALLS"' \
  'mkdir -p "$CACHED_SCRIPT_OUT/vm"' \
  ': > "$CACHED_SCRIPT_OUT/vm/${CACHED_SCRIPT_IMAGE:-fixture_Policy.tvm}"' \
  > "$temporary/cached-script/bin/terlc"
printf '%s\n' \
  '#!/usr/bin/env bash' \
  'printf "runner:%s\n" "$*" >> "$CACHED_SCRIPT_CALLS"' \
  'if [[ ${CACHED_SCRIPT_FAILURE:-} == "${!#}" ]]; then exit 23; fi' \
  > "$temporary/cached-script/bin/terlan-vm"
chmod +x "$temporary/cached-script/bin/terlc" \
  "$temporary/cached-script/bin/terlan-vm"
: > "$temporary/cached-script.calls"
for argument in first second; do
  CACHED_SCRIPT_CALLS="$temporary/cached-script.calls" \
    CACHED_SCRIPT_OUT="$temporary/cached-script/out" \
    bash "$(dirname "$driver")/git_hooks/run_cached_terlan_script.sh" \
      "$temporary/cached-script/bin/terlc" \
      "$temporary/cached-script/bin/terlan-vm" \
      "$temporary/cached-script/project/Policy.terls" \
      "$temporary/cached-script/out/vm/fixture_Policy.tvm" \
      "$temporary/cached-script/out" \
      "$temporary/cached-script/cache" \
      source-identity \
      -- "$argument"
done
test "$(grep -c '^compiler:' "$temporary/cached-script.calls")" = 1
test "$(grep -c '^runner:' "$temporary/cached-script.calls")" = 1
grep -Fq 'runner:run ' "$temporary/cached-script.calls"
printf '\n# changed\n' >> "$temporary/cached-script/bin/terlc"
CACHED_SCRIPT_CALLS="$temporary/cached-script.calls" \
  CACHED_SCRIPT_OUT="$temporary/cached-script/out" \
  bash "$(dirname "$driver")/git_hooks/run_cached_terlan_script.sh" \
    "$temporary/cached-script/bin/terlc" \
    "$temporary/cached-script/bin/terlan-vm" \
    "$temporary/cached-script/project/Policy.terls" \
    "$temporary/cached-script/out/vm/fixture_Policy.tvm" \
    "$temporary/cached-script/out" \
    "$temporary/cached-script/cache" \
    source-identity \
    -- third
test "$(grep -c '^compiler:' "$temporary/cached-script.calls")" = 2
# Headroom and lint policies share one image, while every invocation still
# executes its own arguments. A changed standard-library input rebuilds it.
sed -n '/^run_rust_quality_policy() {/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh" > "$temporary/rust-quality-policy.sh"
test -s "$temporary/rust-quality-policy.sh"
quality_fixture="$temporary/shared-rust-quality"
mkdir -p "$quality_fixture/scripts/self_validation/rust_quality" \
  "$quality_fixture/scripts/git_hooks" "$quality_fixture/std"
cp "$(dirname "$driver")/git_hooks/run_cached_terlan_script.sh" \
  "$quality_fixture/scripts/git_hooks/"
printf 'policy source\n' > "$quality_fixture/scripts/self_validation/rust_quality/source"
printf 'standard source\n' > "$quality_fixture/std/source"
git init --quiet --initial-branch=main "$quality_fixture"
git -C "$quality_fixture" add .
: > "$temporary/shared-rust-quality.calls"
(
  cd "$quality_fixture"
  source "$temporary/rust-quality-policy.sh"
  export CARGO_TARGET_DIR="$quality_fixture/target"
  export CACHED_SCRIPT_OUT="$CARGO_TARGET_DIR/terlan-cache/rust-headroom/build"
  export CACHED_SCRIPT_IMAGE=scripts_RustQuality.tvm
  export CACHED_SCRIPT_CALLS="$temporary/shared-rust-quality.calls"
  for policy in file-headroom-changed-check lint-allowance-check; do
    run_rust_quality_policy "$temporary/cached-script/bin/terlc" \
      "$temporary/cached-script/bin/terlan-vm" "$(git write-tree)" -- "$policy"
  done
  test "$(grep -c '^compiler:' "$CACHED_SCRIPT_CALLS")" = 1
  test "$(grep -c '^runner:' "$CACHED_SCRIPT_CALLS")" = 1
  grep -Fq -- '-- lint-allowance-check' "$CACHED_SCRIPT_CALLS"
  if CACHED_SCRIPT_FAILURE=lint-allowance-check \
    run_rust_quality_policy "$temporary/cached-script/bin/terlc" \
      "$temporary/cached-script/bin/terlan-vm" "$(git write-tree)" -- lint-allowance-check; then
    echo 'Cached policy failure was suppressed' >&2
    exit 1
  else
    test "$?" = 23
  fi
  test "$(grep -c '^compiler:' "$CACHED_SCRIPT_CALLS")" = 1
  test "$(grep -c '^runner:' "$CACHED_SCRIPT_CALLS")" = 2
  printf 'changed standard source\n' > std/source
  git add std/source
  run_rust_quality_policy "$temporary/cached-script/bin/terlc" \
    "$temporary/cached-script/bin/terlan-vm" "$(git write-tree)" -- lint-allowance-check
  test "$(grep -c '^compiler:' "$CACHED_SCRIPT_CALLS")" = 2
)
grep -Fq '"$compiler" test scripts/git_hooks/src/git_hooks/PlanTest.terl scripts/ci' \
  "$(dirname "$driver")/git_hooks/hook_policy.sh"
grep -Fq 'git ls-files -s -z -- "std/summaries/$module.typi"' \
  "$(dirname "$driver")/git_hooks/compiler_input_key.sh"
grep -Fq 'compiler_source_is_terlan_language_input' \
  "$(dirname "$driver")/git_hooks/compiler_input_key.sh"
grep -Fq '*.terl|*.terli|*.terls|*.typi|*.typi.deps' \
  "$(dirname "$driver")/git_hooks/compiler_input_key.sh"
mkdir -p "$temporary/toolchain-digest"
for executable in terlc terlan-vm terlan-native-worker terlan-quality; do
  printf '#!/usr/bin/env bash\nexit 0\n' > "$temporary/toolchain-digest/$executable"
  chmod +x "$temporary/toolchain-digest/$executable"
done
toolchain_digest=$(bash "$(dirname "$driver")/git_hooks/toolchain_digest.sh" \
  "$temporary/toolchain-digest")
printf '# changed\n' >> "$temporary/toolchain-digest/terlan-quality"
changed_quality_digest=$(bash "$(dirname "$driver")/git_hooks/toolchain_digest.sh" \
  "$temporary/toolchain-digest")
test "$toolchain_digest" != "$changed_quality_digest"
printf '#!/usr/bin/env bash\nexit 0\n' \
  > "$temporary/toolchain-digest/terlan-quality"
printf '# changed\n' >> "$temporary/toolchain-digest/terlc"
changed_toolchain_digest=$(bash "$(dirname "$driver")/git_hooks/toolchain_digest.sh" \
  "$temporary/toolchain-digest")
test "$toolchain_digest" != "$changed_toolchain_digest"
grep -Fq 'compiler_binary_receipt="$CARGO_TARGET_DIR/.terlan-compiler-binaries"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq '"$compiler_binary_receipt") == "$candidate_toolchain_digest"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'defer full Rust inventories to release validation' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq 'run_rust_reports_lane' "$(dirname "$driver")/git_hooks/check.sh"; then
  echo 'Pre-commit still executes full-repository Rust inventories' >&2; exit 1
fi
grep -Fq 'if (( default_report_jobs > 6 ))' \
  "$(dirname "$driver")/git_hooks/rust_reports.sh"
grep -Fq 'default_report_jobs=${#checks_to_run[@]}' \
  "$(dirname "$driver")/git_hooks/rust_reports.sh"
grep -Fq 'terlan-rust-lint-allowance-result-v1' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'reuse Rust lint allowance policy' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq '$root/target/debug/terlc' "$(dirname "$driver")/git_hooks.sh"; then
  echo 'Pre-commit still borrows the mutable checkout compiler' >&2; exit 1
fi
grep -Fq 'candidate compiler produced an empty validation plan' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'pre-commit: exact release component feature sets' \
  "$(dirname "$driver")/git_hooks/check.sh"
release_component_hook_block=$(sed -n \
  '/^if .*lane_has clippy; then$/,/^fi$/p' \
  "$(dirname "$driver")/git_hooks/check.sh" | head -5)
grep -Fq 'make --no-print-directory release-component-feature-check' \
  <<< "$release_component_hook_block"
grep -Fq 'make --no-print-directory release-component-feature-check' \
  "$(dirname "$driver")/git_hooks/check.sh"
release_component_feature_block=$(sed -n \
  '/^release-component-feature-check:/,/^[^[:space:]#][^=]*:/p' \
  "$(dirname "$driver")/../mk/vm-checks.mk")
grep -Fq -- '--features native-codegen' <<< "$release_component_feature_block"
grep -Fq -- '--features editor-lsp,serve-runtime-bin --bin terlan-lsp' \
  <<< "$release_component_feature_block"
grep -Fq 'name: Exact release component features' \
  "$(dirname "$driver")/../.github/workflows/ci.yml"
grep -Fq 'run: make release-component-feature-check' \
  "$(dirname "$driver")/../.github/workflows/ci.yml"
grep -Fq 'early affected Rust lane passed' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'Plan.prefixed_specialized_rust_tests(paths)' \
  "$(dirname "$driver")/git_hooks/scripts/Plan.terls"
grep -Fq 'run_specialized_rust_test_owners' \
  "$(dirname "$driver")/git_hooks/check.sh"
focused_rust_crate=$(sed -n '/^run_focused_rust_crate()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'cargo clippy --locked -p "$package" --all-targets -- -D warnings' \
  <<< "$focused_rust_crate"
grep -Fq 'cargo clippy --locked -p "$package" --all-targets -- -D warnings || return $?' \
  <<< "$focused_rust_crate"
grep -Fq 'cargo test --profile dev --locked -p "$package"' \
  <<< "$focused_rust_crate"
if grep -Fq -- '--lib' <<< "$focused_rust_crate"; then
  echo 'Focused Rust lane still assumes every package has a library target' >&2
  exit 1
fi
grep -Fq 'canonical Rust suite failed with status' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Eq '^export TERLAN_CUDA_DIR$$' "$(dirname "$driver")/../Makefile"; then
  echo 'CUDA package routing leaked into every validation recipe' >&2
  exit 1
fi
grep -Fq 'stopping after canonical Rust suite failure' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'duplicate affected Rust lane remained scheduled' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'check tests/language/RepeatedLetSyntaxTest.terl' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'reuse exact candidate toolchain' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'target_vm="$CARGO_TARGET_DIR/debug/terlan-vm"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'target_worker="$CARGO_TARGET_DIR/debug/terlan-native-worker"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'target_quality="$CARGO_TARGET_DIR/debug/terlan-quality"' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq 'run_plan "$reusable_terlc"' \
  "$(dirname "$driver")/git_hooks/check.sh"; then
  echo 'Pre-commit still retries planning with another compiler' >&2; exit 1
fi
grep -Fq 'compiler/self_host/*' \
  "$(dirname "$driver")/git_hooks/terlan.sh"
grep -Fq 'terlc="$target_terlc"' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq 'cargo fmt --all' "$(dirname "$driver")/git_hooks/check.sh"; then
  echo 'Hook redundantly formats unchanged Rust sources' >&2; exit 1
fi
early_terlan_line=$(grep -n -F 'early terlan ownership and coverage' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
deferred_rust_reports_line=$(grep -n -F 'defer full Rust inventories to release validation' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
early_affected_rust_line=$(grep -n -F 'early affected Rust lane passed' \
  "$(dirname "$driver")/git_hooks/check.sh" | head -1 | cut -d: -f1)
specialized_rust_owner_line=$(grep -n -F 'run_specialized_rust_test_owners' \
  "$(dirname "$driver")/git_hooks/check.sh" | tail -1 | cut -d: -f1)
early_terlan_format_line=$(grep -n -F 'cumulative Terlan formatting' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
early_grammar_line=$(grep -n -F 'early canonical grammar and summary' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
compiler_check_line=$(grep -n -F 'prepare exact candidate toolchain' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
test -n "$deferred_rust_reports_line"
test -n "$early_affected_rust_line"
test -n "$specialized_rust_owner_line"
test -n "$early_terlan_format_line"
test -n "$early_grammar_line"
test -n "$compiler_check_line"
test "$early_grammar_line" -lt "$early_terlan_format_line"
test "$early_terlan_format_line" -lt "$deferred_rust_reports_line"
test "$deferred_rust_reports_line" -lt "$early_terlan_line"
test "$early_terlan_line" -lt "$early_affected_rust_line"
test "$specialized_rust_owner_line" -lt "$early_affected_rust_line"
early_proof_line=$(grep -n -F 'pre-commit: early proof evidence' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
test -n "$early_proof_line"
test "$early_proof_line" -lt "$specialized_rust_owner_line"

# Public API documentation is checked before expensive Rust execution.
early_rustdoc_line=$(grep -n -F 'pre-commit: early Rust documentation' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
test -n "$early_rustdoc_line"
test "$early_rustdoc_line" -lt "$specialized_rust_owner_line"
rustdoc_preflight_block=$(sed -n '/^if preflight_has rust-docs; then$/,/^fi$/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
test "$(grep -c '^if preflight_has rust-docs; then$' \
  "$(dirname "$driver")/git_hooks/check.sh")" = 1
mkdir -p "$temporary/rustdoc-preflight"
cat > "$temporary/rustdoc-preflight/quality" <<'RUSTDOC_QUALITY'
#!/usr/bin/env bash
[[ "$*" == rust-docs ]] || exit 2
printf 'docs\n' >> "$RUSTDOC_PREFLIGHT_CALLS"
exit "${RUSTDOC_PREFLIGHT_STATUS:-0}"
RUSTDOC_QUALITY
chmod +x "$temporary/rustdoc-preflight/quality"
(
  cd "$temporary/rustdoc-preflight"
  export RUSTDOC_PREFLIGHT_CALLS="$PWD/calls" quality_path="$PWD/quality"
  {
    printf '%s\n' '#!/usr/bin/env bash' 'set -euo pipefail'
    printf '%s\n' 'preflight_has() { [[ "${RUSTDOC_PREFLIGHT_SELECTED:-1}" == 1 ]]; }'
    printf '%s\n' 'ensure_quality_tools() { printf "tool\n" >> "$RUSTDOC_PREFLIGHT_CALLS"; }'
    printf '%s\n' "$rustdoc_preflight_block"
    printf '%s\n' 'printf "rust\n" >> "$RUSTDOC_PREFLIGHT_CALLS"'
  } > driver.sh
  export RUSTDOC_PREFLIGHT_STATUS=9
  status=0
  bash driver.sh || status=$?
  test "$status" = 9
  test "$(cat calls)" = $'tool\ndocs'
  : > calls
  export RUSTDOC_PREFLIGHT_STATUS=0
  bash driver.sh
  test "$(cat calls)" = $'tool\ndocs\nrust'
  : > calls
  export RUSTDOC_PREFLIGHT_SELECTED=0
  bash driver.sh
  test "$(cat calls)" = rust
)

# Workflow cache and publication contracts fail before any Rust test owner.
early_workflow_line=$(grep -n -F 'pre-commit: early workflow contract' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
test -n "$early_workflow_line"
test "$early_workflow_line" -lt "$specialized_rust_owner_line"
workflow_contract_block=$(sed -n '/^if preflight_has workflow-contract; then$/,/^fi$/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
test "$(grep -c '^if preflight_has workflow-contract; then$' \
  "$(dirname "$driver")/git_hooks/check.sh")" = 1
mkdir -p "$temporary/workflow-preflight"
cat > "$temporary/workflow-preflight/compiler" <<'WORKFLOW_COMPILER'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$WORKFLOW_PREFLIGHT_CALLS"
exit "${WORKFLOW_PREFLIGHT_STATUS:-0}"
WORKFLOW_COMPILER
chmod +x "$temporary/workflow-preflight/compiler"
(
  cd "$temporary/workflow-preflight"
  export WORKFLOW_PREFLIGHT_CALLS="$PWD/calls"
  export terlc="$PWD/compiler" CARGO_TARGET_DIR="$PWD/build"
  export prechecked_terlan="$PWD/prechecked"
  {
    printf '%s\n' '#!/usr/bin/env bash' 'set -euo pipefail'
    printf '%s\n' 'preflight_has() { [[ "${WORKFLOW_PREFLIGHT_SELECTED:-1}" == 1 ]]; }'
    printf '%s\n' "$workflow_contract_block"
    printf '%s\n' 'printf "rust\n" >> "$WORKFLOW_PREFLIGHT_CALLS"'
  } > driver.sh
  export WORKFLOW_PREFLIGHT_STATUS=9
  status=0
  bash driver.sh || status=$?
  test "$status" = 9
  ! grep -qx rust calls
  test ! -e "$prechecked_terlan"
  : > calls
  export WORKFLOW_PREFLIGHT_STATUS=0
  bash driver.sh
  test "$(wc -l < calls)" = 2
  grep -Fq -- '--coverage --coverage-threshold 100' calls
  test "$(tail -1 calls)" = rust
  test "$(wc -l < "$prechecked_terlan")" = 3
  : > calls
  export WORKFLOW_PREFLIGHT_SELECTED=0
  bash driver.sh
  test "$(cat calls)" = rust
)

# Proof semantics depend on the exact staged compiler inputs, not Cargo's
# optimization profile. Reuse the already validated candidate compiler so the
# earliest proof gate cannot trigger a redundant release-profile rebuild.
proof_evidence_block=$(sed -n '/^run_proof_evidence()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'TERLC="$terlc" bash scripts/git_hooks/proof_evidence.sh' \
  <<< "$proof_evidence_block"
# Successful preflight runs once; failures never produce reusable in-run state.
mkdir -p "$temporary/proof-preflight/scripts/git_hooks"
cat > "$temporary/proof-preflight/scripts/git_hooks/proof_evidence.sh" <<'PROOF'
#!/usr/bin/env bash
printf 'proof\n' >> "$PROOF_PREFLIGHT_CALLS"
exit "${PROOF_PREFLIGHT_STATUS:-0}"
PROOF
(
  cd "$temporary/proof-preflight"
  export PROOF_PREFLIGHT_CALLS="$PWD/calls"
  export PROOF_PREFLIGHT_STATUS=9
  terlc=unused
  proof_evidence_ready=false
  ensure_quality_tools() { :; }
  eval "$proof_evidence_block"
  for attempt in 1 2; do
    status=0
    run_proof_evidence || status=$?
    test "$status" = 9
    test "$proof_evidence_ready" = false
  done
  export PROOF_PREFLIGHT_STATUS=0
  run_proof_evidence
  run_proof_evidence
  test "$proof_evidence_ready" = true
  test "$(wc -l < "$PROOF_PREFLIGHT_CALLS")" = 3
)
proof_evidence_driver="$(dirname "$driver")/git_hooks/proof_evidence.sh"
grep -Fq '"$quality" lean-proof-pr' "$proof_evidence_driver"
test ! -e "$(dirname "$driver")/../proofs/lean/release_evidence/baseline.json"
proof_pr_line=$(grep -n -F '"$quality" lean-proof-pr' "$proof_evidence_driver" | cut -d: -f1)
proof_runtime_line=$(grep -n -F '"$quality" lean-proof-runtime' "$proof_evidence_driver" | cut -d: -f1)
test "$proof_pr_line" -lt "$proof_runtime_line"
check_driver="$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq 'make --no-print-directory rust-clippy-compiler-precommit-check' "$check_driver"; then
  echo 'Pre-commit invokes the incomplete compiler-only Clippy owner' >&2
  exit 1
fi
grep -Fq 'clippy -p terlan --lib --features validation-union' \
  "$(dirname "$driver")/../mk/code-quality.mk"
grep -Fq 'clippy --workspace --lib --bins --tests --features terlan/validation-union' \
  "$(dirname "$driver")/../mk/code-quality.mk"
grep -Fq 'early canonical workspace Clippy' "$check_driver"
grep -Fq 'make --no-print-directory rust-clippy-precommit-check' "$check_driver"
local_clippy_line=$(grep -n -F 'early canonical workspace Clippy' "$check_driver" | cut -d: -f1)
affected_lane_loop_line=$(grep -n -F 'while IFS= read -r lane; do' "$check_driver" | tail -1 | cut -d: -f1)
test "$local_clippy_line" -lt "$affected_lane_loop_line"
if grep -Fq 'make --no-print-directory rust-clippy-check' "$check_driver"; then
  echo 'Pre-commit still invokes the duplicate all-features Clippy owner' >&2
  exit 1
fi
dependencies_lane=$(sed -n '/^    dependencies)/,/^      ;;/p' "$check_driver")
grep -Fq 'cargo check --locked --workspace --tests --exclude terlan' \
  <<< "$dependencies_lane"
if grep -Fq -- '--all-targets' <<< "$dependencies_lane"; then
  echo 'Dependency admission still compiles the monolithic Terlan test harness' >&2
  exit 1
fi
profile_manifest="$(dirname "$driver")/../Cargo.toml"
test "$(sed -n '/^\[profile.dev.package.terlan\]$/,/^$/p' "$profile_manifest" \
  | grep -Fc 'codegen-units = 64')" -eq 1
test "$(sed -n '/^\[profile.test.package.terlan\]$/,/^$/p' "$profile_manifest" \
  | grep -Fc 'codegen-units = 64')" -eq 1
grep -Fq "echo 'pre-commit: prepare exact candidate toolchain'" \
  "$check_driver"
if grep -Fq 'run_artifact_budget' <<< "$proof_evidence_block"; then
  echo 'Proof evidence rebuilt release-profile compiler unnecessarily' >&2
  exit 1
fi
release_manifest_block=$(sed -n \
  '/^if preflight_has release-manifest; then/,/^fi$/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq '"$terlc" build std/js/JsConstructorTypesTest.terl' \
  <<< "$release_manifest_block"
if grep -Fq 'run_artifact_budget' <<< "$release_manifest_block"; then
  echo 'Release manifest rebuilt optimized compiler tools unnecessarily' >&2
  exit 1
fi
if grep -Eq '\$\(RUST_TEST\).* -p terlan --lib.*lean_proof_' \
  "$(dirname "$driver")/../mk/lean-proof-checks.mk"; then
  echo 'Proof producers duplicated Rust tests owned by rust-test-suite' >&2
  exit 1
fi
native_boundary_security_block=$(sed -n \
  '/^native-boundary-security-check:/,/^[^[:space:]#][^=]*:/p' \
  "$(dirname "$driver")/../mk/accelerator-checks.mk")
grep -Fq '$(TERLAN_QUALITY) native-boundary-security' \
  <<< "$native_boundary_security_block"
if grep -Fq '$(RUST_TEST)' <<< "$native_boundary_security_block"; then
  echo 'Native-boundary proof producer duplicated rust-test-suite' >&2
  exit 1
fi
workspace_native_binding_block=$(sed -n \
  '/^if \[\[ "$workspace_lane_selected" == true \]\] && lane_has native-bindings;/,/^fi$/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq "grep -Fvx 'native-bindings'" <<< "$workspace_native_binding_block"
grep -Fq 'canonical Rust suite owns native binding contracts' \
  <<< "$workspace_native_binding_block"

# A failed executable budget must fail both local and hosted admission.
# The policy job must never build it a second time.
(
  cd "$temporary/early-bindings"
  printf 'README.md\n' > changes.txt
  cat > cache/debug/terlc <<'TERLC'
#!/usr/bin/env bash
set -eu
if [[ $2 == scripts/git_hooks/scripts/Plan.terls ]]; then
  printf 'preflight:artifact-budget\nshell\n'
  exit 0
fi
test "$2" = scripts/self_validation/BuildArtifactBudgetTest.terl
test "$4" = --check-executables
test "$5" = "$CARGO_TARGET_DIR"
test -f "$5/debug/worker-built"
for profile in debug release; do
  for program in terlc terlan-vm terlan-native-worker terlan-test-orchestrator; do
    test -x "$5/$profile/$program"
  done
done
exit 43
TERLC
  cat > bin/cargo <<'CARGO'
#!/usr/bin/env bash
set -eu
if [[ $1 == -Vv ]]; then echo 'cargo fixture 1'; exit 0; fi
echo "$*" >> cargo.calls
if [[ $1 == clean ]]; then rm -f cache/release/terlan-test-orchestrator; exit 0; fi
test "$1" = build
profile=debug
if [[ " $* " == *' --release '* ]]; then profile=release; fi
mkdir -p "cache/$profile"
for program in terlc terlan-vm terlan-native-worker terlan-test-orchestrator; do
  if [[ " $* " == *" --bin $program "* || " $* " == *" -p $program "* ]]; then
    if [[ $profile/$program == debug/terlan-native-worker ]]; then
      touch cache/debug/worker-built
    else
      cp cache/debug/terlc "cache/$profile/$program"
    fi
  fi
done
CARGO
  refresh_early_toolchain
  for scope in complete artifacts policy; do
    rm -f cache/debug/worker-built cache/.terlan-test-orchestrator-input cargo.calls
    status=0
    PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" TERLAN_HOSTED_TERLAN_SCOPE="$scope" \
      bash "$check_driver" changes.txt unused > "$temporary/budget-$scope.log" 2>&1 || status=$?
    if [[ $scope == policy ]]; then
      test "$status" = 0
      test ! -s cargo.calls
    else
      test "$status" = 43
    fi
  done
)

# A failed live database test must reach local admission and exactly one
# hosted scope. Other scopes must not rebuild its dedicated compiler.
(
  cd "$temporary/early-bindings"
  printf 'std/db/Postgres.terl\n' > changes.txt
  cat > cache/debug/terlc <<'TERLC'
#!/usr/bin/env bash
set -eu
test "$2" = scripts/git_hooks/scripts/Plan.terls
printf 'shell\n'
TERLC
  mkdir -p scripts
  cat > scripts/with_postgres_tools.sh <<'TOOLS'
#!/usr/bin/env bash
set -eu
test "$2" = scripts/check_postgres_source_worker.sh
exit 47
TOOLS
  refresh_early_toolchain
  for scope in complete specialized policy packages; do
    status=0
    PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" TERLAN_HOSTED_TERLAN_SCOPE="$scope" \
      bash "$check_driver" changes.txt unused > "$temporary/database-$scope.log" 2>&1 || status=$?
    case "$scope" in
      complete|specialized) test "$status" = 47 ;;
      policy|packages) test "$status" = 0 ;;
    esac
  done
)

# Rust lanes that execute native capability integration tests must provision
# their declared companion once and pass its exact path to every test child.
grep -Fq 'build required native test companion once' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'build exact candidate compiler and companions once' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'reuse exact native test companion' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq '.terlan-native-worker-input' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'build --locked -p terlan --bin terlan-native-worker --features validation-union' \
  "$(dirname "$driver")/git_hooks/check.sh"
candidate_compiler_block=$(sed -n '/^build_exact_candidate_compiler()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq -- '--features validation-union' <<< "$candidate_compiler_block"
grep -Fq -- '--bin terlc --bin terlan-vm --bin terlan-native-worker' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq -- '--bin terlan-quality' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'reuse latest validation quality tool' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'export TERLAN_NATIVE_WORKER="$CARGO_TARGET_DIR/debug/terlan-native-worker"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'reuse affected Rust lane' \
  "$(dirname "$driver")/git_hooks/check.sh"
phase_lane=$(sed -n '/^    phase)/,/^      ;;/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'run_terlan_rust_tests' <<< "$phase_lane"
native_ir_lane=$(sed -n '/^    native-ir)/,/^      ;;/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'if lane_has phase; then' <<< "$native_ir_lane"
grep -Fq 'run_terlan_rust_tests compiler::native_ir::' <<< "$native_ir_lane"
grep -Fq 'run_shape_implication_contract_lane' <<< "$native_ir_lane"
terlan_test_helper=$(sed -n '/^run_terlan_rust_tests()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq -- '--features validation-union "$@"' <<< "$terlan_test_helper"
grep -Fq 'TERLAN_HOOK_COMPILER_INPUT_KEY="$compiler_validation_identity"' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq 'generated Rust reports regenerated; return them for staging' \
  "$(dirname "$driver")/git_hooks/check.sh"; then
  echo 'Pre-commit still rewrites full-repository Rust inventories' >&2; exit 1
fi
invalidation_count=$(grep -Fc \
  'node scripts/git_hooks/invalidate_workspace_cache.cjs \' \
  "$(dirname "$driver")/git_hooks/check.sh")
if [[ "$invalidation_count" != 1 ]]; then
  echo 'Compiler rebuild cache must be invalidated exactly once before rebuilding' >&2
  exit 1
fi
grep -Fq '"$cache_metadata" "$CARGO_TARGET_DIR" "$PWD"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq 'workflow_contract_cache="$CARGO_TARGET_DIR/terlan-validators/tvm-aot-platform-matrix"' \
  "$(dirname "$driver")/git_hooks/check.sh"
grep -Fq -- '--cache-dir "$workflow_contract_cache/test-cache"' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq -- '--cache-dir "$workflow_contract_cache/self-test-cache"' \
  "$(dirname "$driver")/git_hooks/check.sh"; then
  echo 'Workflow changes still compile the complete platform matrix' >&2
  exit 1
fi
terlan_lane=$(sed -n '/^if .*lane_has terlan;/,/^fi$/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'ensure_native_test_companions' <<< "$terlan_lane"
commands_lane=$(sed -n '/^    commands)/,/^      ;;/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
workspace_lane=$(sed -n '/^    workspace)/,/^      ;;/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
workspace_suite=$(sed -n '/^run_workspace_suite()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
proof_checks=$(sed -n '/^run_proof_checks()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'ensure_native_test_companions' <<< "$commands_lane"
if grep -Fq 'ensure_test_program_snapshots' <<< "$workspace_lane"; then
  echo 'Workspace lane redundantly provisions snapshots outside its owner' >&2
  exit 1
fi
grep -Fq 'ensure_test_program_snapshots' <<< "$workspace_suite"
if grep -Fq 'ensure_orchestrator' <<< "$workspace_lane"; then
  echo 'Workspace lane redundantly provisions the snapshot owner' >&2
  exit 1
fi
grep -Fq 'run_workspace_suite' <<< "$workspace_lane"
grep -Fq 'TERLAN_VALIDATION_BOOTSTRAPPED=1' <<< "$workspace_suite"
grep -Fq 'TERLAN_RUST_ORCHESTRATOR="$orchestrator_path"' \
  <<< "$workspace_suite"
grep -Fq 'TERLAN_CARGO_METADATA_OWNER="$orchestrator_path"' \
  <<< "$workspace_suite"
grep -Fq 'TERLAN_RUST_SUITE_REPORT="$report"' <<< "$workspace_suite"
grep -Fq 'TERLAN_RUST_PHASE_RECEIPT_DIR="$receipts"' <<< "$workspace_suite"
grep -Fq 'shard_count=$("$orchestrator_path" --library-shard-count)' <<< "$workspace_suite"
grep -Fq 'TERLAN_TEST_SUITE_SCOPE="library-shard-$shard"' <<< "$workspace_suite"
grep -Fq 'TERLAN_TEST_REQUIRE_SHARD_RECEIPTS=' <<< "$workspace_suite"
grep -Fq 'parallel Rust library shards failed' <<< "$workspace_suite"
grep -Fq '"$orchestrator_path"' <<< "$workspace_suite"
grep -Fq -- '--cargo-metadata "$metadata" -- cargo' <<< "$workspace_suite"
if grep -Fq 'make --no-print-directory rust-test-suite' <<< "$workspace_suite"; then
  echo 'Canonical Rust suite still crosses a nested Make environment boundary' >&2
  exit 1
fi
grep -Fq 'canonical Rust suite failed with status' <<< "$workspace_suite"
grep -Fq 'ensure_test_program_snapshots' <<< "$proof_checks"
grep -Fq 'bash scripts/git_hooks/proofs.sh' <<< "$proof_checks"
grep -Fq 'TERLC="$TERLAN_RUST_SUITE_TERLC" bash scripts/git_hooks/proofs.sh' \
  <<< "$proof_checks"
grep -Fq 'workspace_lane_selected=true' \
  "$(dirname "$driver")/git_hooks/check.sh"
proof_evidence_line=$(grep -n "proof checks follow canonical Rust suite" \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
workspace_loop_line=$(grep -n 'run_cached_affected_rust_lane "$lane"' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
test -n "$proof_evidence_line"
test -n "$workspace_loop_line"
test "$workspace_loop_line" -lt "$proof_evidence_line"
test "$(grep -c 'bash scripts/git_hooks/proof_evidence.sh' \
  "$(dirname "$driver")/git_hooks/check.sh")" = 1
early_proof_checks_block=$(sed -n \
  '/^if \[\[ "$workspace_lane_selected" == true \]\] && lane_has proofs;/,/^fi$/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'proof checks follow canonical Rust suite' \
  <<< "$early_proof_checks_block"
grep -Fq 'run_proof_evidence' <<< "$early_proof_checks_block"
grep -Fq 'run_proof_checks' <<< "$early_proof_checks_block"
grep -Fq "grep -Fvx 'proofs'" <<< "$early_proof_checks_block"
early_proof_checks_line=$(grep -n \
  'proof checks follow canonical Rust suite' \
  "$(dirname "$driver")/git_hooks/check.sh" | cut -d: -f1)
test "$workspace_loop_line" -lt "$early_proof_checks_line"
proof_lane=$(sed -n '/^    proofs)/,/^      ;;/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'if [[ "$workspace_lane_selected" == false ]]' <<< "$proof_lane"
grep -Fq 'run_workspace_suite' <<< "$proof_lane"
grep -Fq 'stopping after canonical Rust suite failure' <<< "$proof_lane"
grep -Fq 'run_proof_evidence' <<< "$proof_lane"
grep -Fq 'run_proof_checks' <<< "$proof_lane"
grep -Fq 'make --no-print-directory' \
  "$(dirname "$driver")/git_hooks/proofs.sh"
if grep -Fq -- '--with-cargo-coverage' \
  "$(dirname "$driver")/git_hooks/proofs.sh"; then
  echo 'Direct proof checks still require unrelated Rust coverage requests' >&2
  exit 1
fi
if grep -Fq 'PATH=' "$(dirname "$driver")/git_hooks/proofs.sh"; then
  echo 'Proof coverage changed the owner-provided canonical test PATH' >&2
  exit 1
fi
grep -Fq 'TERLAN_PROOF_RUNTIME_RUN=:' \
  "$(dirname "$driver")/git_hooks/proofs.sh"
grep -Fq 'TERLAN_PROOF_TRACK_RUN=:' \
  "$(dirname "$driver")/git_hooks/proofs.sh"
tail -20 "$(dirname "$driver")/git_hooks/check.sh" \
  | grep -Fq 'make --no-print-directory rust-artifact-retention-check'
orchestrator_provisioning=$(sed -n '/^ensure_orchestrator()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'validation-tools' <<< "$orchestrator_provisioning"
grep -Fq 'terlan-staged-test-orchestrator-v1' <<< "$orchestrator_provisioning"
grep -Fq '.terlan-test-orchestrator-input' <<< "$orchestrator_provisioning"
grep -Fq 'cargo clean --locked -p terlan-test-orchestrator' <<< "$orchestrator_provisioning"
grep -Fq 'sha256sum "$source"' <<< "$orchestrator_provisioning"
grep -Fq 'install -m 755 "$source" "$temporary"' <<< "$orchestrator_provisioning"
snapshot_provisioning=$(sed -n '/^ensure_test_program_snapshots()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
snapshot_copy=$(sed -n '/^snapshot_test_programs()/,/^}/p' \
  "$(dirname "$driver")/git_hooks/check.sh")
grep -Fq 'ensure_native_test_companions' <<< "$snapshot_provisioning"
grep -Fq 'ensure_orchestrator' <<< "$snapshot_provisioning"
grep -Fq -- '--snapshot-test-programs "$CARGO_TARGET_DIR"' <<< "$snapshot_copy"
grep -Fq 'TERLAN_RUST_SUITE_TERLC=' <<< "$snapshot_provisioning"
grep -Fq 'TERLAN_RUST_SUITE_VM=' <<< "$snapshot_provisioning"
grep -Fq 'TERLAN_RUST_SUITE_NATIVE_WORKER=' <<< "$snapshot_provisioning"
suite_source_line=$(grep -n -F 'TERLAN_RUST_SUITE_TERLC="$terlc"' \
  <<< "$snapshot_provisioning" | cut -d: -f1)
snapshot_line=$(grep -n -F 'directory=$(snapshot_test_programs)' \
  <<< "$snapshot_provisioning" | cut -d: -f1)
test -n "$suite_source_line"
test -n "$snapshot_line"
test "$suite_source_line" -lt "$snapshot_line"
grep -Fq 'TERLAN_HOOK_VALIDATION_RECEIPT_DIR="${TERLAN_HOOK_VALIDATION_RECEIPT_DIR:-$CARGO_TARGET_DIR/validation-results/terlan}"' \
  "$(dirname "$driver")/git_hooks/check.sh"
if grep -Fq 'run_exact_cargo_test.sh' <<< "$workspace_lane"; then
  echo 'Workspace admission must use the canonical single-harness orchestrator' >&2
  exit 1
fi

# A regenerated dependency report returns immediately to the outer staging
# guard. If regeneration is a no-op, affected validation must continue.
mkdir -p "$temporary/report-handoff/scripts/git_hooks" \
  "$temporary/report-handoff/docs/quality" "$temporary/report-handoff/cache/debug" \
  "$temporary/report-handoff/bin"
cp "$exact_cargo_test" "$temporary/report-handoff/scripts/run_exact_cargo_test.sh"
printf 'old\n' > "$temporary/report-handoff/docs/quality/RUST_DEPENDENCY_IMPACT.json"
printf 'README.md\n' > "$temporary/report-handoff/changes.txt"
cat > "$temporary/report-handoff/cache/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
case "$*" in
  'run scripts/git_hooks/scripts/Plan.terls -- changes.txt')
    printf 'rust-reports\ncommands-doctor\n'
    ;;
  *) exit 98 ;;
esac
TERLC
cat > "$temporary/report-handoff/scripts/git_hooks/rust_reports.sh" <<'REPORT'
#!/usr/bin/env bash
printf 'generated\n' > docs/quality/RUST_DEPENDENCY_IMPACT.json
REPORT
cat > "$temporary/report-handoff/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
if [[ "${1:-}" == -Vv ]]; then printf 'cargo fixture 1\n'; exit 0; fi
printf 'cargo:%s\n' "$*" >> "$REPORT_HANDOFF_CALLS"
exit 44
CARGO
chmod +x "$temporary/report-handoff/cache/debug/terlc" \
  "$temporary/report-handoff/scripts/git_hooks/rust_reports.sh" \
  "$temporary/report-handoff/scripts/run_exact_cargo_test.sh" \
  "$temporary/report-handoff/bin/cargo"
for companion in terlan-vm terlan-native-worker terlan-quality; do
  printf '#!/usr/bin/env bash\nexit 0\n' \
    > "$temporary/report-handoff/cache/debug/$companion"
  chmod +x "$temporary/report-handoff/cache/debug/$companion"
done
git init --quiet --initial-branch=main "$temporary/report-handoff"
git -C "$temporary/report-handoff" add .
(
  cd "$temporary/report-handoff"
  bash "$(dirname "$driver")/git_hooks/compiler_input_key.sh" "$PWD" > cache/.terlan-compiler-input
  bash "$(dirname "$driver")/git_hooks/toolchain_digest.sh" cache/debug \
    > cache/.terlan-compiler-binaries
  : > "$temporary/report-handoff.calls"
  status=0
  PATH="$PWD/bin:$PATH" CARGO_TARGET_DIR="$PWD/cache" \
    REPORT_HANDOFF_CALLS="$temporary/report-handoff.calls" \
    bash "$(dirname "$driver")/git_hooks/check.sh" changes.txt unused \
    > "$temporary/report-handoff.log" 2>&1 || status=$?
  test "$status" = 44
  grep -Fq 'defer full Rust inventories to release validation' \
    "$temporary/report-handoff.log"
  grep -Fq 'cargo:test --profile dev --locked -p terlan --lib --features validation-union commands::doctor::doctor_test' \
    "$temporary/report-handoff.calls"
)

# A Rust compilation-input change regenerates its checked report from the exact
# staged snapshot and refuses admission until that generated output is staged.
git init --quiet --initial-branch=main "$temporary/dependency-report"
(
  cd "$temporary/dependency-report"
  git config user.name 'Dependency report test'
  git config user.email 'dependency-report@example.invalid'
  mkdir -p scripts/git_hooks docs/quality
  cp "$version_filter" scripts/git_hooks/
  cat > scripts/git_hooks/check.sh <<'CHECK'
set -eu
dependency=docs/quality/RUST_DEPENDENCY_IMPACT.json
headroom=docs/quality/RUST_FILE_HEADROOM.tsv
inventory=docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
if [[ ${TERLAN_RUST_REPORT_MODE:-check} == --record-dependency-impact ]]; then
  if [[ -f src/lib.rs ]]; then
    value=generated-rust
  else
    value=generated
  fi
  printf '%s\n' "$value" > "$dependency"
  printf '%s\n' "$value" > "$headroom"
  printf '%s\n' "$value" > "$inventory"
else
  if [[ -f src/lib.rs ]]; then
    value=generated-rust
  else
    value=generated
  fi
  test "$(cat "$dependency")" = "$value"
  test "$(cat "$headroom")" = "$value"
  test "$(cat "$inventory")" = "$value"
fi
CHECK
  printf 'old-lock\n' > Cargo.lock
  printf 'old-report\n' > docs/quality/RUST_DEPENDENCY_IMPACT.json
  printf 'old-headroom\n' > docs/quality/RUST_FILE_HEADROOM.tsv
  printf 'old-inventory\n' > docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
  git add .
  git commit --quiet -m Initial
  printf 'new-lock\n' > Cargo.lock
  git add Cargo.lock
  if bash "$driver" check > "$temporary/dependency-report-first.log" 2>&1; then
    echo 'Hook admitted a dependency change without its generated report' >&2
    exit 1
  fi
  test "$(cat docs/quality/RUST_DEPENDENCY_IMPACT.json)" = generated
  test "$(cat docs/quality/RUST_FILE_HEADROOM.tsv)" = generated
  test "$(cat docs/quality/RUST_STRING_ERROR_INVENTORY.tsv)" = generated
  test "$(git show :docs/quality/RUST_DEPENDENCY_IMPACT.json)" = old-report
  grep -Fq 'regenerated docs/quality/RUST_DEPENDENCY_IMPACT.json; stage it and retry' \
    "$temporary/dependency-report-first.log"
  git add docs/quality/RUST_DEPENDENCY_IMPACT.json \
    docs/quality/RUST_FILE_HEADROOM.tsv \
    docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
  bash "$driver" check > "$temporary/dependency-report-second.log" 2>&1
  git commit --quiet --no-verify -m Dependency
  mkdir -p src
  printf 'pub fn value() {}\n' > src/lib.rs
  printf 'manually-stale\n' > docs/quality/RUST_DEPENDENCY_IMPACT.json
  printf 'manually-stale\n' > docs/quality/RUST_FILE_HEADROOM.tsv
  printf 'manually-stale\n' > docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
  git add src/lib.rs docs/quality/RUST_DEPENDENCY_IMPACT.json \
    docs/quality/RUST_FILE_HEADROOM.tsv \
    docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
  if bash "$driver" check > "$temporary/dependency-report-rust-first.log" 2>&1; then
    echo 'Hook admitted a Rust source change with a stale staged report' >&2
    exit 1
  fi
  test "$(cat docs/quality/RUST_DEPENDENCY_IMPACT.json)" = generated-rust
  test "$(cat docs/quality/RUST_FILE_HEADROOM.tsv)" = generated-rust
  test "$(cat docs/quality/RUST_STRING_ERROR_INVENTORY.tsv)" = generated-rust
  test "$(git show :docs/quality/RUST_DEPENDENCY_IMPACT.json)" = manually-stale
  grep -Fq 'regenerated docs/quality/RUST_DEPENDENCY_IMPACT.json; stage it and retry' \
    "$temporary/dependency-report-rust-first.log"
  git add docs/quality/RUST_DEPENDENCY_IMPACT.json \
    docs/quality/RUST_FILE_HEADROOM.tsv \
    docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
  bash "$driver" check > "$temporary/dependency-report-rust-second.log" 2>&1
)

# Adjacent legacy `*Test.terl` modules without `@test` declarations are still
# compiled with their package, but must not be sent to an empty test runner.
# Real declaration-based suites continue to execute.
mkdir -p "$temporary/terlan-lane/scripts/git_hooks" "$temporary/terlan-lane/src"
cat > "$temporary/terlan-lane/scripts/git_hooks/formatting_only.sh" <<'FORMAT'
#!/usr/bin/env bash
if [[ $2 == src/FormattingTest.terl ]]; then exit 0; fi
exit 1
FORMAT
cat > "$temporary/terlan-lane/terlc" <<'TERLC'
#!/usr/bin/env bash
if [[ "$*" == 'test --help' ]]; then echo '--coverage-source <file>'; exit 0; fi
printf '%s\n' "$*" >> "$TERLAN_LANE_CALLS"
if [[ ${TERLAN_LANE_FAIL:-} == test && " $* " == *' test '* ]]; then exit 9; fi
TERLC
cat > "$temporary/terlan-lane/src/Legacy.terl" <<'SOURCE'
module fixture.Legacy.
SOURCE
cat > "$temporary/terlan-lane/src/LegacyTest.terl" <<'SOURCE'
module fixture.LegacyTest.
pub self_test(): Bool -> true.
SOURCE
cat > "$temporary/terlan-lane/src/Declared.terl" <<'SOURCE'
module fixture.Declared.
SOURCE
cat > "$temporary/terlan-lane/src/DeclaredTest.terl" <<'SOURCE'
module fixture.DeclaredTest.
@test
declared_test(): Bool -> true.
SOURCE
cat > "$temporary/terlan-lane/src/Second.terl" <<'SOURCE'
module fixture.Second.
SOURCE
cat > "$temporary/terlan-lane/src/SecondTest.terl" <<'SOURCE'
module fixture.SecondTest.
@test
second_test(): Bool -> true.
SOURCE
cat > "$temporary/terlan-lane/src/Prechecked.terls" <<'SOURCE'
assert(true).
SOURCE
cat > "$temporary/terlan-lane/src/SpecializedTest.terl" <<'SOURCE'
module fixture.SpecializedTest.
@test
specialized_test(): Bool -> true.
SOURCE
cat > "$temporary/terlan-lane/src/Formatting.terl" <<'SOURCE'
module fixture.Formatting.
SOURCE
cat > "$temporary/terlan-lane/src/FormattingTest.terl" <<'SOURCE'
module fixture.FormattingTest.
@test
formatting_test(): Bool -> true.
SOURCE
mkdir -p "$temporary/terlan-lane/crates/terlan/src/compiler/native_ir"
printf 'compiler change\n' \
  > "$temporary/terlan-lane/crates/terlan/src/compiler/native_ir/change.rs"
cat > "$temporary/terlan-lane/terlan.toml" <<'MANIFEST'
[package]
name = "hook-fixture"
version = "0.0.1"

[build]
source_roots = ["src"]
MANIFEST
printf '%s\n' src/Legacy.terl src/Declared.terl src/Second.terl src/Prechecked.terls src/SpecializedTest.terl src/FormattingTest.terl crates/terlan/src/compiler/native_ir/change.rs > "$temporary/terlan-lane/changes.txt"
printf '%s\n' src/Prechecked.terls > "$temporary/terlan-lane/prechecked.txt"
printf '%s\n' src/SpecializedTest.terl > "$temporary/terlan-lane/specialized.txt"
chmod +x "$temporary/terlan-lane/terlc" \
  "$temporary/terlan-lane/scripts/git_hooks/formatting_only.sh"
git init --quiet --initial-branch=main "$temporary/terlan-lane"
git -C "$temporary/terlan-lane" add .
(
  cd "$temporary/terlan-lane"
  TERLAN_LANE_CALLS="$temporary/terlan-lane.calls" \
    TERLAN_HOOK_TERLAN_CACHE_DIR="$temporary/terlan-lane-cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$temporary/terlan-lane-receipts" \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
    > "$temporary/terlan-lane.log" 2>&1
)
grep -Eq -- "^--cache-dir $temporary/terlan-lane-cache/[0-9a-f]{64} check src/Legacy.terl src/LegacyTest.terl src/SpecializedTest.terl$" "$temporary/terlan-lane.calls"
grep -Eq -- "^--cache-dir $temporary/terlan-lane-cache/[0-9a-f]{64} test src/DeclaredTest.terl src/SecondTest.terl src/FormattingTest.terl --coverage --coverage-source src/Declared.terl --coverage-source src/Second.terl --coverage-threshold 100$" "$temporary/terlan-lane.calls"
if grep -Eq -- ' build ' "$temporary/terlan-lane.calls"; then
  echo 'Hook linked a native image during source validation' >&2; exit 1
fi
if grep -Fxq 'test src/LegacyTest.terl' "$temporary/terlan-lane.calls"; then
  echo 'Hook launched an empty legacy test suite' >&2; exit 1
fi
grep -Fq 'compiled legacy self-test module: src/LegacyTest.terl' "$temporary/terlan-lane.log"
grep -Fq 'reused earlier Terlan validation: src/Prechecked.terls' "$temporary/terlan-lane.log"
grep -Fq 'specialized owner will execute: src/SpecializedTest.terl' "$temporary/terlan-lane.log"
grep -Fq 'compiler changed; execute formatting-only test: src/FormattingTest.terl' \
  "$temporary/terlan-lane.log"
if grep -Fq 'test src/SpecializedTest.terl' "$temporary/terlan-lane.calls"; then
  echo 'Hook executed a specialized integration contract without its owner' >&2; exit 1
fi
if grep -Fq 'src/Prechecked.terls' "$temporary/terlan-lane.calls"; then
  echo 'Hook repeated a prechecked Terlan entry build' >&2; exit 1
fi
# Hosted validation may separate source admission from native tests without
# changing the complete local hook contract.
for scope in checks tests; do
  (
    cd "$temporary/terlan-lane"
    TERLAN_HOOK_TERLAN_SCOPE="$scope" \
      TERLAN_LANE_CALLS="$temporary/terlan-lane-$scope.calls" \
      bash "$(dirname "$driver")/git_hooks/terlan.sh" \
        changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
      > "$temporary/terlan-lane-$scope.log" 2>&1
  )
done
grep -Eq '(^| )check ' "$temporary/terlan-lane-checks.calls"
if grep -Eq '(^| )test ' "$temporary/terlan-lane-checks.calls"; then
  echo 'Terlan checks scope executed native tests' >&2; exit 1
fi
grep -Eq '(^| )test ' "$temporary/terlan-lane-tests.calls"
if grep -Eq '(^| )check ' "$temporary/terlan-lane-tests.calls"; then
  echo 'Terlan tests scope repeated source checks' >&2; exit 1
fi
# The benchmark needs one joint image with both coverage owners whether
# the change selects the runner alone or also touches the suite test.
(
  cd "$temporary/terlan-lane"
  root=scripts/benchmarks/compilation
  dir=$root/src/compilation_benchmark
  mkdir -p "$dir"
  touch "$root/terlan.toml"
  for owner in Runner Suite; do
    cp src/Declared.terl "$dir/$owner.terl"
    cp src/DeclaredTest.terl "$dir/${owner}Test.terl"
  done
  printf '%s\n' "$dir/Runner.terl" > benchmark.txt
  for scope in complete packages; do
    calls="$temporary/benchmark-$scope.calls"
    TERLAN_HOOK_TERLAN_SCOPE="$scope" TERLAN_LANE_CALLS="$calls" \
      bash "$(dirname "$driver")/git_hooks/terlan.sh" benchmark.txt unused "$PWD/terlc" false
    test "$(grep -c '^test ' "$calls")" = 1
    grep -Fxq "test $dir/RunnerTest.terl $dir/SuiteTest.terl --coverage --coverage-source $dir/Runner.terl --coverage-source $dir/Suite.terl --coverage-threshold 100" "$calls"
    printf '%s\n' "$dir/Suite.terl" "$dir/SuiteTest.terl" >> benchmark.txt
  done
)
# Splitting the native queue by project must preserve the complete command
# multiset, including coverage flags. The shared source checks run only once.
(
  cd "$temporary/terlan-lane"
  mkdir -p compiler/semantic/src
  touch compiler/semantic/terlan.toml
  cp src/DeclaredTest.terl compiler/semantic/src/ImportedTest.terl
  cp changes.txt partition.txt
  echo compiler/semantic/src/ImportedTest.terl >> partition.txt
  for scope in complete checks semantic packages; do
    TERLAN_HOOK_TERLAN_SCOPE="$scope" TERLAN_LANE_CALLS="$temporary/partition-$scope.calls" \
      bash "$(dirname "$driver")/git_hooks/terlan.sh" \
        partition.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
        > "$temporary/partition-$scope.log" 2>&1
  done
  grep -Fq 'compiler/semantic/src/ImportedTest.terl' "$temporary/partition-semantic.calls"
  grep -Fq 'src/DeclaredTest.terl' "$temporary/partition-packages.calls"
  diff -u <(sort "$temporary/partition-complete.calls") \
    <(sort "$temporary"/partition-{checks,semantic,packages}.calls)
)
first_call_count=$(wc -l < "$temporary/terlan-lane.calls")
(
  cd "$temporary/terlan-lane"
  TERLAN_LANE_CALLS="$temporary/terlan-lane.calls" \
    TERLAN_HOOK_TERLAN_CACHE_DIR="$temporary/terlan-lane-cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$temporary/terlan-lane-receipts" \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
    >> "$temporary/terlan-lane.log" 2>&1
)
test "$(wc -l < "$temporary/terlan-lane.calls")" = "$first_call_count"
test "$(find "$temporary/terlan-lane-receipts" -type f -name '*.passed' | wc -l)" = 2
grep -Fq 'reuse test validation for . ' "$temporary/terlan-lane.log"
grep -Fq 'reuse check validation for . ' "$temporary/terlan-lane.log"

# Exact input changes invalidate only their project units. Corrupt receipts are
# rejected, and a failed unit never records its own success while an earlier
# independent source check remains reusable.
printf '\n// changed\n' >> "$temporary/terlan-lane/src/Declared.terl"
git -C "$temporary/terlan-lane" add src/Declared.terl
(
  cd "$temporary/terlan-lane"
  TERLAN_LANE_CALLS="$temporary/terlan-lane.calls" \
    TERLAN_HOOK_TERLAN_CACHE_DIR="$temporary/terlan-lane-cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$temporary/terlan-lane-receipts" \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
    >> "$temporary/terlan-lane.log" 2>&1
)
test "$(wc -l < "$temporary/terlan-lane.calls")" = "$((first_call_count + 2))"
test "$(find "$temporary/terlan-lane-receipts" -type f -name '*.passed' | wc -l)" = 4
test "$(awk '{ print $2 }' "$temporary/terlan-lane.calls" | sort -u | wc -l)" = 1
while IFS= read -r corrupt_receipt; do
  printf 'corrupt\n' > "$corrupt_receipt"
done < <(find "$temporary/terlan-lane-receipts" -type f -name '*.passed')
before_corrupt_retry=$(wc -l < "$temporary/terlan-lane.calls")
(
  cd "$temporary/terlan-lane"
  TERLAN_LANE_CALLS="$temporary/terlan-lane.calls" \
    TERLAN_HOOK_TERLAN_CACHE_DIR="$temporary/terlan-lane-cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$temporary/terlan-lane-receipts" \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
    >> "$temporary/terlan-lane.log" 2>&1
)
test "$(wc -l < "$temporary/terlan-lane.calls")" = "$((before_corrupt_retry + 2))"
if (
  cd "$temporary/terlan-lane"
  TERLAN_LANE_FAIL=test \
    TERLAN_LANE_CALLS="$temporary/terlan-lane-failure.calls" \
    TERLAN_HOOK_TERLAN_CACHE_DIR="$temporary/terlan-lane-cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$temporary/terlan-lane-failure-receipts" \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
    > "$temporary/terlan-lane-failure.log" 2>&1
); then
  echo 'Failed Terlan validation unexpectedly passed' >&2; exit 1
fi
test "$(find "$temporary/terlan-lane-failure-receipts" -type f -name '*.passed' | wc -l)" = 1

# Cargo may relink the staged compiler for a different feature graph without
# changing its semantic source inputs. Project receipts use the admitted input
# identity and therefore survive that executable-byte churn.
stable_compiler_identity=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
stable_calls="$temporary/terlan-lane-stable.calls"
stable_receipts="$temporary/terlan-lane-stable-receipts"
stable_cache="$temporary/terlan-lane-stable-cache"
(
  cd "$temporary/terlan-lane"
  TERLAN_LANE_CALLS="$stable_calls" \
    TERLAN_HOOK_COMPILER_INPUT_KEY="$stable_compiler_identity" \
    TERLAN_HOOK_TERLAN_CACHE_DIR="$stable_cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$stable_receipts" \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
    > "$temporary/terlan-lane-stable.log" 2>&1
)
stable_call_count=$(wc -l < "$stable_calls")
printf '\n# relinked feature graph\n' >> "$temporary/terlan-lane/terlc"
(
  cd "$temporary/terlan-lane"
  TERLAN_LANE_CALLS="$stable_calls" \
    TERLAN_HOOK_COMPILER_INPUT_KEY="$stable_compiler_identity" \
    TERLAN_HOOK_TERLAN_CACHE_DIR="$stable_cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$stable_receipts" \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
    >> "$temporary/terlan-lane-stable.log" 2>&1
)
test "$(wc -l < "$stable_calls")" = "$stable_call_count"
grep -Fq 'reuse test validation for . ' "$temporary/terlan-lane-stable.log"
grep -Fq 'reuse check validation for . ' "$temporary/terlan-lane-stable.log"
if (
  cd "$temporary/terlan-lane"
  TERLAN_HOOK_COMPILER_INPUT_KEY=invalid \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false prechecked.txt specialized.txt \
    > "$temporary/terlan-lane-invalid-identity.log" 2>&1
); then
  echo 'Terlan lane accepted an invalid compiler input identity' >&2; exit 1
fi
grep -Fq 'Invalid staged compiler input identity' \
  "$temporary/terlan-lane-invalid-identity.log"

# Project checks must honor compiler-owned source roots instead of assuming
# every package has a `src` directory.
mkdir -p "$temporary/terlan-lane/manifest-only/tests"
cat > "$temporary/terlan-lane/manifest-only/terlan.toml" <<'MANIFEST'
[package]
name = "manifest-only"
version = "0.0.1"

[build]
source_roots = ["tests"]
MANIFEST
cat > "$temporary/terlan-lane/manifest-only/tests/Only.terl" <<'SOURCE'
module fixture.Only.
pub only(): Bool -> true.
SOURCE
printf '%s\n' manifest-only/tests/Only.terl > "$temporary/terlan-lane/manifest-only-changes.txt"
git -C "$temporary/terlan-lane" add manifest-only
(
  cd "$temporary/terlan-lane"
  TERLAN_LANE_CALLS="$temporary/terlan-manifest-only.calls" \
    TERLAN_HOOK_TERLAN_CACHE_DIR="$temporary/terlan-lane-cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$temporary/terlan-manifest-only-receipts" \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      manifest-only-changes.txt unused "$PWD/terlc" false /dev/null /dev/null \
    > "$temporary/terlan-manifest-only.log" 2>&1
)
grep -Eq -- "^--cache-dir $temporary/terlan-lane-cache/[0-9a-f]{64} check tests/Only.terl$" \
  "$temporary/terlan-manifest-only.calls"
if grep -Eq -- 'check src($| )' "$temporary/terlan-manifest-only.calls"; then
  echo 'Hook ignored manifest source roots and assumed src' >&2; exit 1
fi

# A test-only edit in one standard-library project must not invalidate the
# receipt for an unrelated project. Shared production changes still invalidate
# both receipts.
mkdir -p "$temporary/terlan-receipt-scope/std/alpha" \
  "$temporary/terlan-receipt-scope/std/beta" \
  "$temporary/terlan-receipt-scope/std/test" \
  "$temporary/terlan-receipt-scope/scripts/git_hooks"
cp "$(dirname "$driver")/git_hooks/formatting_only.sh" \
  "$temporary/terlan-receipt-scope/scripts/git_hooks/"
cp "$temporary/terlan-lane/terlc" "$temporary/terlan-receipt-scope/terlc"
cat > "$temporary/terlan-receipt-scope/std/alpha/Alpha.terl" <<'SOURCE'
module std.alpha.Alpha.
SOURCE
cat > "$temporary/terlan-receipt-scope/std/alpha/AlphaTest.terl" <<'SOURCE'
module std.alpha.AlphaTest.
@test
alpha_works(): Bool -> true.
SOURCE
cat > "$temporary/terlan-receipt-scope/std/beta/Beta.terl" <<'SOURCE'
module std.beta.Beta.
SOURCE
cat > "$temporary/terlan-receipt-scope/std/beta/BetaTest.terl" <<'SOURCE'
module std.beta.BetaTest.
@test
beta_works(): Bool -> true.
SOURCE
cat > "$temporary/terlan-receipt-scope/std/test/Test.terl" <<'SOURCE'
module std.test.Test.
SOURCE
printf '%s\n' std/alpha/AlphaTest.terl std/beta/BetaTest.terl \
  > "$temporary/terlan-receipt-scope/changes.txt"
chmod +x "$temporary/terlan-receipt-scope/terlc" \
  "$temporary/terlan-receipt-scope/scripts/git_hooks/formatting_only.sh"
git init --quiet --initial-branch=main "$temporary/terlan-receipt-scope"
git -C "$temporary/terlan-receipt-scope" add .
run_receipt_scope() {
  (
    cd "$temporary/terlan-receipt-scope"
    TERLAN_LANE_CALLS="$temporary/terlan-receipt-scope.calls" \
      TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$temporary/terlan-receipt-scope-receipts" \
      bash "$(dirname "$driver")/git_hooks/terlan.sh" \
        changes.txt unused "$PWD/terlc" false /dev/null /dev/null \
      >> "$temporary/terlan-receipt-scope.log" 2>&1
  )
}
: > "$temporary/terlan-receipt-scope.calls"
: > "$temporary/terlan-receipt-scope.log"
run_receipt_scope
test "$(wc -l < "$temporary/terlan-receipt-scope.calls")" = 2
if grep -Eq -- '--coverage-source|--coverage-threshold' \
  "$temporary/terlan-receipt-scope.calls"; then
  echo 'Test-only edits created production coverage obligations' >&2; exit 1
fi
printf '\n// alpha test changed\n' \
  >> "$temporary/terlan-receipt-scope/std/alpha/AlphaTest.terl"
git -C "$temporary/terlan-receipt-scope" add std/alpha/AlphaTest.terl
run_receipt_scope
test "$(wc -l < "$temporary/terlan-receipt-scope.calls")" = 3
grep -Fq 'reuse test validation for std/beta ' "$temporary/terlan-receipt-scope.log"
printf '\n// shared production changed\n' \
  >> "$temporary/terlan-receipt-scope/std/test/Test.terl"
git -C "$temporary/terlan-receipt-scope" add std/test/Test.terl
run_receipt_scope
test "$(wc -l < "$temporary/terlan-receipt-scope.calls")" = 5

# Source-only checks run in one batch before native tests. Changed compiler
# tests still run before downstream package tests once source admission passes.
mkdir -p "$temporary/terlan-order/compiler/semantic" \
  "$temporary/terlan-order/std/native" \
  "$temporary/terlan-order/tools" \
  "$temporary/terlan-order/scripts/git_hooks"
cp "$(dirname "$driver")/git_hooks/formatting_only.sh" \
  "$temporary/terlan-order/scripts/git_hooks/"
cp "$temporary/terlan-lane/terlc" "$temporary/terlan-order/terlc"
cat > "$temporary/terlan-order/compiler/semantic/Slow.terl" <<'SOURCE'
module fixture.Slow.
SOURCE
cat > "$temporary/terlan-order/compiler/semantic/SlowTest.terl" <<'SOURCE'
module fixture.SlowTest.
@test
slow_test(): Bool -> true.
SOURCE
cat > "$temporary/terlan-order/std/native/Fast.terl" <<'SOURCE'
module fixture.Fast.
SOURCE
cat > "$temporary/terlan-order/std/native/FastTest.terl" <<'SOURCE'
module fixture.FastTest.
@test
fast_test(): Bool -> true.
SOURCE
cat > "$temporary/terlan-order/tools/First.terls" <<'SOURCE'
assert(true).
SOURCE
cat > "$temporary/terlan-order/tools/Second.terls" <<'SOURCE'
assert(true).
SOURCE
printf '%s\n' compiler/semantic/Slow.terl std/native/Fast.terl \
  tools/First.terls tools/Second.terls \
  > "$temporary/terlan-order/changes.txt"
chmod +x "$temporary/terlan-order/terlc" \
  "$temporary/terlan-order/scripts/git_hooks/formatting_only.sh"
git init --quiet --initial-branch=main "$temporary/terlan-order"
git -C "$temporary/terlan-order" add .
(
  cd "$temporary/terlan-order"
  TERLAN_LANE_CALLS="$temporary/terlan-order.calls" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="$temporary/terlan-order-receipts" \
    TERLAN_TEST_FORCE_RERUN=1 \
    bash "$(dirname "$driver")/git_hooks/terlan.sh" \
      changes.txt unused "$PWD/terlc" false /dev/null /dev/null
)
test "$(sed -n '1p' "$temporary/terlan-order.calls")" = \
  'check tools/First.terls tools/Second.terls'
test "$(sed -n '2p' "$temporary/terlan-order.calls")" = \
  'test compiler/semantic/SlowTest.terl --coverage --coverage-source compiler/semantic/Slow.terl --coverage-threshold 100'
test "$(sed -n '3p' "$temporary/terlan-order.calls")" = \
  'test std/native/FastTest.terl --coverage --coverage-source std/native/Fast.terl --coverage-threshold 100'

# Prebuilt workspace binaries must honor the hook's isolated Cargo target.
# A relative target/debug path points at the staged checkout instead and made
# release-contract validation fail only after all earlier commit gates passed.
mkdir -p "$temporary/prebuilt/scripts" "$temporary/prebuilt/bin"
cp "$(dirname "$driver")/run_prebuilt_terlan_binary.sh" "$temporary/prebuilt/scripts/"
cat > "$temporary/prebuilt/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
set -eu
printf '%s\n' "$*" >> "$PREBUILT_CARGO_CALLS"
mkdir -p "$CARGO_TARGET_DIR/debug"
cat > "$CARGO_TARGET_DIR/debug/terlan-quality" <<'BINARY'
#!/usr/bin/env bash
printf 'prebuilt:%s\n' "$*"
BINARY
chmod +x "$CARGO_TARGET_DIR/debug/terlan-quality"
CARGO
chmod +x "$temporary/prebuilt/bin/cargo"
(
  cd "$temporary/prebuilt"
  PATH="$PWD/bin:$PATH" \
    CARGO_TARGET_DIR="$PWD/owned-target" \
    PREBUILT_CARGO_CALLS="$temporary/prebuilt-cargo.calls" \
    bash scripts/run_prebuilt_terlan_binary.sh terlan-quality quality-tools -- release-check
) > "$temporary/prebuilt.log"
grep -Fx 'prebuilt:release-check' "$temporary/prebuilt.log"
grep -Fx 'quality-tools' "$temporary/prebuilt/owned-target/debug/.terlan-prebuilt-terlan-quality.profile"
test "$(wc -l < "$temporary/prebuilt-cargo.calls")" = 1
test ! -e "$temporary/prebuilt/target/debug/terlan-quality"

# Rust report reuse is bound to each report's staged inputs and Rust toolchain.
# Unrelated staged files reuse every report; corruption and failed validation
# never grant reuse.
mkdir -p "$temporary/report-cache/scripts/git_hooks" "$temporary/report-cache/bin" \
  "$temporary/report-cache/owned-target/debug" "$temporary/report-cache/docs/quality" \
  "$temporary/report-cache/src"
cp "$(dirname "$driver")/git_hooks/rust_reports.sh" \
  "$temporary/report-cache/scripts/git_hooks/"
real_timeout=$(command -v timeout)
printf 'first\n' > "$temporary/report-cache/input.txt"
printf 'pub fn value() {}\n' > "$temporary/report-cache/src/lib.rs"
printf 'initial-report\n' > \
  "$temporary/report-cache/docs/quality/RUST_DEPENDENCY_IMPACT.json"
printf 'initial-headroom\n' > \
  "$temporary/report-cache/docs/quality/RUST_FILE_HEADROOM.tsv"
printf 'initial-inventory\n' > \
  "$temporary/report-cache/docs/quality/RUST_STRING_ERROR_INVENTORY.tsv"
cat > "$temporary/report-cache/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
if [[ "${1:-}" == -Vv ]]; then printf 'cargo fixture 1\n'; exit 0; fi
printf 'cargo:%s\n' "$*" >> "$REPORT_CACHE_CALLS"
CARGO
cat > "$temporary/report-cache/bin/rustc" <<'RUSTC'
#!/usr/bin/env bash
test "${1:-}" = -Vv
printf 'rustc fixture 1\n'
RUSTC
cat > "$temporary/report-cache/bin/timeout" <<'TIMEOUT'
#!/usr/bin/env bash
printf 'timeout:%s\n' "$*" >> "$REPORT_CACHE_CALLS"
exec "$REPORT_REAL_TIMEOUT" "$@"
TIMEOUT
cat > "$temporary/report-cache/owned-target/debug/terlan-quality" <<'QUALITY'
#!/usr/bin/env bash
printf 'quality:%s\n' "$*" >> "$REPORT_CACHE_CALLS"
QUALITY
cat > "$temporary/report-cache/owned-target/debug/terlan-rust-boundary-audit" <<'BOUNDARY'
#!/usr/bin/env bash
printf 'boundary:%s\n' "$*" >> "$REPORT_CACHE_CALLS"
mkdir -p target/quality
touch target/quality/rust-api-boundary-input.tsv \
  target/quality/rust-shared-helper-input.tsv
printf '{}\n' > target/quality/rust-structural-input.json
printf '{}\n'
BOUNDARY
cat > "$temporary/report-cache/owned-target/debug/terlan-test-orchestrator" <<'ORCHESTRATOR'
#!/usr/bin/env bash
printf 'orchestrator:%s\n' "$*" >> "$REPORT_CACHE_CALLS"
test "$1" = --cargo-metadata
mkdir -p "$(dirname "$2")"
printf '{}\n' > "$2"
ORCHESTRATOR
cat > "$temporary/report-cache/owned-target/debug/terlc" <<'TERLC'
#!/usr/bin/env bash
printf 'terlc:%s\n' "$*" >> "$REPORT_CACHE_CALLS"
mkdir -p target/git-hooks-rust-quality/vm
printf 'image\n' > target/git-hooks-rust-quality/vm/scripts_RustQuality.tvm
TERLC
cat > "$temporary/report-cache/owned-target/debug/terlan-vm" <<'VM'
#!/usr/bin/env bash
printf 'vm:%s\n' "$*" >> "$REPORT_CACHE_CALLS"
if [[ ${REPORT_VM_BLOCK:-0} == 1 ]]; then
  printf '%s\n' "$$" >> "$REPORT_VM_STARTED"
  trap 'exit 0' TERM INT HUP
  while :; do sleep 1; done
fi
if [[ -n ${REPORT_VM_SLEEP_SECONDS:-} ]]; then
  sleep "$REPORT_VM_SLEEP_SECONDS"
fi
command=${!#}
if [[ "$command" == dependency-impact-check \
  || "$command" == dependency-impact-record ]]; then
  test -s target/quality/rust-structural-input.json
fi
if [[ "$command" == dependency-impact-record ]]; then
  printf 'generated-report\n' > docs/quality/RUST_DEPENDENCY_IMPACT.json
elif [[ "$command" == file-headroom-record ]]; then
  printf 'generated-headroom\n' > docs/quality/RUST_FILE_HEADROOM.tsv
elif [[ "$command" == api-boundary-record ]]; then
  printf 'generated-inventory\n' > docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
fi
exit "${REPORT_VM_FAILURE:-0}"
VM
chmod +x "$temporary/report-cache/bin/"* \
  "$temporary/report-cache/owned-target/debug/"*
git init --quiet --initial-branch=main "$temporary/report-cache"
(
  cd "$temporary/report-cache"
  git config user.name 'Report cache test'
  git config user.email 'reports@example.invalid'
  git add input.txt src/lib.rs scripts/git_hooks/rust_reports.sh \
    docs/quality/RUST_DEPENDENCY_IMPACT.json \
    docs/quality/RUST_FILE_HEADROOM.tsv \
    docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
  git commit --quiet -m Initial
)
report_cache_calls="$temporary/report-cache.calls"
: > "$report_cache_calls"
run_report_cache() {
  (
    cd "$temporary/report-cache"
    PATH="$PWD/bin:$PATH" \
    CARGO_TARGET_DIR="$PWD/owned-target" \
    REPORT_CACHE_CALLS="$report_cache_calls" \
    REPORT_REAL_TIMEOUT="$real_timeout" \
    REPORT_VM_SLEEP_SECONDS="${REPORT_VM_SLEEP_SECONDS:-}" \
    TERLAN_RUST_REPORT_TIMEOUT_SECONDS="${TERLAN_RUST_REPORT_TIMEOUT_SECONDS:-}" \
    TERLAN_HOOK_ARTIFACTS_PREBUILT=1 \
    TERLAN_RUST_REPORT_TERLC="$PWD/owned-target/debug/terlc" \
    TERLAN_RUST_REPORT_VM="$PWD/owned-target/debug/terlan-vm" \
    TERLAN_RUST_REPORT_CACHE_DIR="$PWD/owned-target/validation-results/rust-reports" \
      bash scripts/git_hooks/rust_reports.sh "$@"
  )
}
run_report_cache > "$temporary/report-cache-first.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 6
test "$(grep -c '^timeout:--kill-after=5s 120s ' "$report_cache_calls")" = 6
test "$(grep -c '^quality:' "$report_cache_calls")" = 0
grep -Eq '^terlc:build --incremental .* --out-dir .*/owned-target/terlan-validators/rust-quality$' \
  "$report_cache_calls"
run_report_cache > "$temporary/report-cache-reused.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 6
test "$(grep -c 'Rust quality report unchanged:' "$temporary/report-cache-reused.log")" = 6
receipt=$(find "$temporary/report-cache/owned-target/validation-results/rust-reports" \
  -type f -name '*.passed' -print -quit)
printf 'corrupt\n' > "$receipt"
run_report_cache > "$temporary/report-cache-corrupt.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 7
printf 'second\n' > "$temporary/report-cache/input.txt"
git -C "$temporary/report-cache" add input.txt
run_report_cache > "$temporary/report-cache-tree.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 7
test "$(grep -c 'Rust quality report unchanged:' "$temporary/report-cache-tree.log")" = 6
printf '// unstaged source change\n' >> "$temporary/report-cache/src/lib.rs"
run_report_cache > "$temporary/report-cache-working-tree.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 13
git -C "$temporary/report-cache" restore src/lib.rs
run_report_cache > "$temporary/report-cache-working-tree-restored.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 13
printf '\n# changed toolchain executable\n' >> "$temporary/report-cache/bin/rustc"
run_report_cache > "$temporary/report-cache-tool.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 19
printf 'pub fn changed() {}\n' > "$temporary/report-cache/src/lib.rs"
git -C "$temporary/report-cache" add src/lib.rs
receipt_count=$(find "$temporary/report-cache/owned-target/validation-results/rust-reports" \
  -type f -name '*.passed' | wc -l)
if REPORT_VM_FAILURE=49 run_report_cache > "$temporary/report-cache-failure.log" 2>&1; then
  echo 'Failed Rust report validation sealed a cache receipt' >&2; exit 1
fi
test "$(find "$temporary/report-cache/owned-target/validation-results/rust-reports" \
  -type f -name '*.passed' | wc -l)" = "$receipt_count"
test "$(grep -c '^vm:' "$report_cache_calls")" = 25
run_report_cache > "$temporary/report-cache-recovery.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 31
TERLAN_TEST_FORCE_RERUN=1 run_report_cache > "$temporary/report-cache-forced.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 37
receipt_count=$(find "$temporary/report-cache/owned-target/validation-results/rust-reports" \
  -type f -name '*.passed' | wc -l)
TERLAN_TEST_FORCE_RERUN=1 \
  run_report_cache --record-dependency-impact > "$temporary/report-cache-record.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 43
test "$(find "$temporary/report-cache/owned-target/validation-results/rust-reports" \
  -type f -name '*.passed' | wc -l)" = "$((receipt_count + 3))"
git -C "$temporary/report-cache" add docs/quality/RUST_DEPENDENCY_IMPACT.json \
  docs/quality/RUST_FILE_HEADROOM.tsv \
  docs/quality/RUST_STRING_ERROR_INVENTORY.tsv
: > "$temporary/report-cache/target/quality/rust-structural-input.json"
: > "$report_cache_calls"
run_report_cache > "$temporary/report-cache-after-record.log"
test "$(grep -c '^vm:' "$report_cache_calls")" = 0
test "$(grep -c 'Rust quality report unchanged:' \
  "$temporary/report-cache-after-record.log")" = 6
test ! -s "$report_cache_calls"

# A report deadline is an explicit diagnostic, not an unexplained generic
# failure. Force execution so stale receipts from earlier fixture identities
# cannot accidentally select the cache path instead of the deadline path.
if REPORT_VM_SLEEP_SECONDS=2 TERLAN_RUST_REPORT_TIMEOUT_SECONDS=1 \
  TERLAN_TEST_FORCE_RERUN=1 \
  run_report_cache > "$temporary/report-cache-timeout.log" 2>&1; then
  echo 'Timed-out Rust report validation unexpectedly passed' >&2; exit 1
fi
grep -Fq 'Rust quality report exceeded 1s:' \
  "$temporary/report-cache-timeout.log"

# Report validation admits only two concurrent CPU-heavy workers. Interrupting
# the owner terminates that bounded set and removes its private job directory.
report_vm_started="$temporary/report-cache.started"
: > "$report_vm_started"
(
  cd "$temporary/report-cache"
  exec env \
    PATH="$PWD/bin:$PATH" \
    CARGO_TARGET_DIR="$PWD/owned-target" \
    REPORT_CACHE_CALLS="$report_cache_calls" \
    REPORT_REAL_TIMEOUT="$real_timeout" \
    REPORT_VM_BLOCK=1 \
    REPORT_VM_STARTED="$report_vm_started" \
    TERLAN_TEST_FORCE_RERUN=1 \
    TERLAN_HOOK_ARTIFACTS_PREBUILT=1 \
    TERLAN_RUST_REPORT_MAX_JOBS=2 \
    TERLAN_RUST_REPORT_TERLC="$PWD/owned-target/debug/terlc" \
    TERLAN_RUST_REPORT_VM="$PWD/owned-target/debug/terlan-vm" \
    TERLAN_RUST_REPORT_CACHE_DIR="$PWD/owned-target/validation-results/rust-reports" \
    bash scripts/git_hooks/rust_reports.sh
) > "$temporary/report-cache-interrupt.log" 2>&1 &
report_owner=$!
for _attempt in {1..200}; do
  [[ $(wc -l < "$report_vm_started") == 2 ]] && break
  sleep 0.01
done
test "$(wc -l < "$report_vm_started")" = 2
kill -TERM "$report_owner"
report_status=0
wait "$report_owner" || report_status=$?
test "$report_status" = 143
while read -r report_vm_pid; do
  ! kill -0 "$report_vm_pid" 2>/dev/null
done < "$report_vm_started"
test -z "$(find "$temporary/report-cache/owned-target/terlan-validators" \
  -maxdepth 1 -type d -name '.rust-report-jobs.*' -print -quit)"

# Exact Cargo selection must stream compilation progress rather than holding all
# output in memory until a long-running test process exits.
mkdir -p "$temporary/exact-cargo/bin"
cat > "$temporary/exact-cargo/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
test "$1" = test
test "$2" = --profile
test "$3" = dev
printf 'Compiling visible-fixture v0.0.0\n'
case "$*" in
  *stream*)
    while [[ ! -f "$EXACT_CARGO_RELEASE" ]]; do sleep 0.01; done
    printf 'running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n'
    ;;
  *empty*) printf 'running 0 tests\n' ;;
  *incomplete*) printf 'running 1 test\n' ;;
  *ignored*) printf 'running 1 test\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n' ;;
  *mixed*) printf 'running 2 tests\ntest result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n' ;;
  *failure*) exit 31 ;;
esac
CARGO
chmod +x "$temporary/exact-cargo/bin/cargo"
exact_stream_log="$temporary/exact-cargo-stream.log"
PATH="$temporary/exact-cargo/bin:$PATH" \
  EXACT_CARGO_RELEASE="$temporary/exact-cargo.release" \
  bash "$exact_cargo_test" stream > "$exact_stream_log" 2>&1 &
exact_stream_pid=$!
exact_stream_visible=false
for _attempt in $(seq 1 100); do
  if grep -q 'Compiling visible-fixture' "$exact_stream_log"; then
    exact_stream_visible=true
    break
  fi
  sleep 0.01
done
if [[ "$exact_stream_visible" != true ]]; then
  echo 'Exact Cargo runner withheld compilation progress' >&2
  touch "$temporary/exact-cargo.release"
  wait "$exact_stream_pid" || true
  exit 1
fi
touch "$temporary/exact-cargo.release"
wait "$exact_stream_pid"
if PATH="$temporary/exact-cargo/bin:$PATH" \
  bash "$exact_cargo_test" empty > "$temporary/exact-cargo-empty.log" 2>&1; then
  echo 'Exact Cargo runner accepted an empty selection' >&2; exit 1
fi
grep -q 'matched zero tests' "$temporary/exact-cargo-empty.log"
(
  export PATH="$temporary/exact-cargo/bin:$PATH"
  for selection in ignored incomplete mixed; do
    if bash "$exact_cargo_test" "$selection" -- --exact > "$temporary/exact-$selection.log" 2>&1; then
      echo "Exact Cargo runner accepted $selection results" >&2; exit 1
    fi
  done
  grep -q 'skipped 1 ignored' "$temporary/exact-ignored.log"
  bash "$exact_cargo_test" mixed > "$temporary/module-mixed.log"
)
if PATH="$temporary/exact-cargo/bin:$PATH" \
  bash "$exact_cargo_test" failure > "$temporary/exact-cargo-failure.log" 2>&1; then
  echo 'Exact Cargo runner ignored Cargo failure' >&2; exit 1
fi

# Focused owners use compiled namespaces and retain feature-specific gates.
(
  mkdir -p "$temporary/rust-owners/new" "$temporary/rust-owners/crates/terlan/src/commands/db"
  cd "$temporary/rust-owners"
  touch new/routes_test.rs crates/terlan/src/commands/db/live_test.rs
  CARGO_TARGET_DIR="$PWD/target"
  specialized_rust_tests="$PWD/changed.txt"
  printf '%s\n' old/deleted_test.rs new/routes_test.rs \
    new/routes_test.rs crates/terlan/src/commands/db/live_test.rs > "$specialized_rust_tests"
  mkdir -p crates/terlan/src/{quality,runtime/{native,vm}/postgres,native_worker/protocol/postgres/driver}
  for path in crates/terlan/src/native_worker/protocol/postgres/driver/typed_query_test.rs \
    crates/terlan/src/quality/multicore_tsan_harness_test.rs \
    crates/terlan/src/runtime/native/postgres/libpq_test.rs \
    crates/terlan/src/runtime/vm/postgres/libpq_worker_test.rs \
    crates/terlan/src/runtime/vm/postgres/libpq_docker_gate_test.rs; do
    touch "$path"
    echo "$path" >> "$specialized_rust_tests"
  done
  sed -n '/^run_specialized_rust_test_owners()/,/^}/p' \
    "$(dirname "$driver")/git_hooks/check.sh" > owners.sh
  source owners.sh
  orchestrator_path="$PWD/resolve"
  cat > "$orchestrator_path" <<'RESOLVER'
#!/usr/bin/env bash
[[ "$1" == --rust-test-owners ]] || exit 2
if [[ "$3" == *.multicore ]]; then
  [[ "$2" == crates/terlan/src/quality/multicore_tsan_harness.rs ]] || exit 2
else
  [[ "$2" == crates/terlan/src/lib.rs ]] || exit 2
fi
[[ -s "$4" ]] || exit 3
[[ "${OWNER_RESOLVE_FAIL:-0}" == 0 ]] || exit 37
case "$3" in
  *.union)
    [[ "$5" == --libpq-paths && "$6" == *.postgres ]] || exit 4
    grep '^crates/terlan/src/' "$3" > "$6"
    printf '%s\n' actual::tests::
    if [[ "${TOOLCHAIN_OWNERS:-0}" == 1 ]]; then
      printf '%s\n' commands::bind::cpp_package_consumer_test:: vm::main_test::storage_lifecycle_test::
    fi ;;
  *.multicore) printf '%s\n' multicore_tsan_harness_test:: ;;
  *.postgres)
    grep -Fq 'native_worker/protocol/postgres/driver/typed_query_test.rs' "$3" || exit 5
    printf '%s\n' commands::db::live_test:: runtime::vm::postgres::libpq_worker::libpq_docker_gate_test:: native_worker::protocol::postgres::driver::typed_query::tests:: ;;
esac
RESOLVER
  chmod +x "$orchestrator_path"
  ensure_orchestrator() { :; }
  cargo() {
    printf '%s\n' "$*" >> inventory-calls
    [[ "${OWNER_LIST_FAIL:-0}" == 0 ]] || return 31
    printf '%s\n' actual::tests::works: test
  }
  bash() { printf '%s\n' "$*" >> postgres-calls; return "${OWNER_PG_FAIL:-0}"; }
  ensure_test_program_snapshots() {
    TERLAN_RUST_SUITE_TERLC="$PWD/bin/terlc"
    TERLAN_RUST_SUITE_VM="$PWD/bin/terlan-vm"
    TERLAN_RUST_SUITE_NATIVE_WORKER="$PWD/bin/terlan-native-worker"
    return "${OWNER_SNAPSHOT_FAIL:-0}"
  }
  run_compiler_heavy_rust_tests() {
    if [[ "$1" != actual::tests:: ]]; then
      [[ "$TERLAN_TEST_COMPILER" == "$PWD/bin/terlc" &&
         "$TERLAN_TEST_VM" == "$PWD/bin/terlan-vm" &&
         "$TERLAN_TEST_CAPABILITY_WORKER" == "$PWD/bin/terlan-native-worker" ]] || return 51
    fi
    printf '%s\n' "$*" >> calls
    return "${OWNER_TEST_FAIL:-0}"
  }
  hosted_affected_rust_lanes=run
  hosted_workspace_suite_mode=complete
  run_specialized_rust_test_owners
  test "$(cat calls)" = actual::tests::
  grep -Fq -- '--features validation-union -- --list' inventory-calls
  grep -Fq -- "--target-dir $CARGO_TARGET_DIR/postgres-validation --lib --no-default-features --features native-codegen,postgres-libpq -- --list" inventory-calls
  grep -Fq -- "--target-dir $CARGO_TARGET_DIR/postgres-validation --lib" postgres-calls
  grep -F 'scripts/with_postgres_tools.sh bash scripts/run_exact_cargo_test.sh' postgres-calls | grep -Fq -- '--no-default-features --features native-codegen,postgres-libpq commands::db::live_test::'
  grep -Fq -- 'libpq_docker_gate_test:: -- --include-ignored' postgres-calls
  grep -Fq -- '--bin terlan-multicore-tsan-harness --no-default-features --features multicore-tsan-harness multicore_tsan_harness_test::' postgres-calls
  grep -Fq -- 'typed_query::tests:: -- --include-ignored' postgres-calls
  test "$(wc -l < "${specialized_rust_tests}.postgres")" = 5
  test "$(wc -l < "${specialized_rust_tests}.multicore")" = 1
  ! grep -q validation-union postgres-calls
  : > calls
  TOOLCHAIN_OWNERS=1 run_specialized_rust_test_owners
  printf '%s\n' actual::tests:: \
    'commands::bind::cpp_package_consumer_test:: -- --include-ignored' \
    'vm::main_test::storage_lifecycle_test:: -- --include-ignored' | cmp - calls
  status=0
  TOOLCHAIN_OWNERS=1 OWNER_SNAPSHOT_FAIL=42 run_specialized_rust_test_owners || status=$?
  test "$status" = 42
  for failure in LIST RESOLVE TEST PG; do
    export "OWNER_${failure}_FAIL=1"
    status=0
    run_specialized_rust_test_owners || status=$?
    test "$status" != 0
    unset "OWNER_${failure}_FAIL"
  done
  : > calls
  : > postgres-calls
  hosted_affected_rust_lanes=skip
  run_specialized_rust_test_owners
  test "$(cat calls)" = actual::tests::
  : > calls
  : > postgres-calls
  hosted_workspace_suite_mode=skip
  CARGO_TARGET_DIR="$PWD/target"
  mkdir -p "$CARGO_TARGET_DIR/validation-tools"
  prepared_list="$CARGO_TARGET_DIR/validation-tools/terlan-library-tests.txt"
  : > inventory-calls
  unset TERLAN_HOSTED_UNION_INVENTORY_SHA256
  if run_specialized_rust_test_owners; then exit 1; fi
  printf '%s\n' 'actual::tests::compiled: test' > "$prepared_list"
  if run_specialized_rust_test_owners; then exit 1; fi
  TERLAN_HOSTED_UNION_INVENTORY_SHA256=$(sha256sum < "$prepared_list" | cut -d' ' -f1)
  mv "$prepared_list" saved
  if run_specialized_rust_test_owners; then exit 1; fi
  ln -s "$PWD/saved" "$prepared_list"
  if run_specialized_rust_test_owners; then exit 1; fi
  unlink "$prepared_list"
  printf '%s\n' 'stale::test: test' > "$prepared_list"
  if run_specialized_rust_test_owners; then exit 1; fi
  test ! -s inventory-calls
  mv saved "$prepared_list"
  run_specialized_rust_test_owners
  cmp "$prepared_list" "${specialized_rust_tests}.union.inventory"
  test "$(wc -l < inventory-calls)" = 2
  grep -Fq -- '--features native-codegen,postgres-libpq -- --list' inventory-calls
  test ! -s calls
  grep -Fq 'commands::db::live_test::' postgres-calls
  status=0
  OWNER_RESOLVE_FAIL=1 run_specialized_rust_test_owners || status=$?
  test "$status" = 37
  printf '%s\n' old/deleted_test.rs > "$specialized_rust_tests"
  : > calls
  : > inventory-calls
  run_specialized_rust_test_owners
  test ! -s calls
  test ! -s inventory-calls
)

# Local workspace owners stay bounded while preserving every shard and receipt gate.
(
  mkdir -p "$temporary/workspace-concurrency"
  cd "$temporary/workspace-concurrency"
  sed -n '/^run_workspace_suite()/,/^}/p' \
    "$(dirname "$driver")/git_hooks/check.sh" > suite.sh
  source suite.sh
  orchestrator_path="$PWD/orchestrator"
  TERLAN_RUST_SUITE_TERLC="$PWD/compiler"
  ensure_test_program_snapshots() { :; }
  cargo() { touch unexpected-cargo; return 31; }
  export TERLAN_RUST_SUITE_PREPARED_HARNESS="$PWD/hosted.json"
  printf 'hosted' > hosted.json
  unset TERLAN_TEST_SUITE_SCOPE
  cat > "$orchestrator_path" <<'ORCHESTRATOR'
#!/usr/bin/env python3
import fcntl, json, os, pathlib, sys, time
args = sys.argv[1:]
if args and args[0] == '--cargo-metadata':
    if os.environ.get('MOCK_FAILURE') == 'metadata':
        sys.exit(32)
    pathlib.Path(args[1]).parent.mkdir(parents=True, exist_ok=True)
    pathlib.Path(args[1]).write_text('{}')
    sys.exit(0)
if args and args[0] == '--prepare-library-harness':
    destination = pathlib.Path(args[1])
    assert not destination.exists()
    assert os.environ['TERLC'].endswith('/compiler')
    with open('prepared', 'a') as record:
        print(destination, file=record)
    if os.environ.get('MOCK_FAILURE') == 'prepare':
        sys.exit(33)
    if os.environ.get('MOCK_FAILURE') != 'missing':
        destination.write_text('local')
    sys.exit(0)
if args == ['--library-shard-count']:
    print(5)
    sys.exit(0)
if args == ['--local-library-shard-jobs']:
    print(os.environ.get('MOCK_JOBS', '2'))
    sys.exit(int(os.environ.get('MOCK_QUERY_STATUS', '0')))
scope = os.environ.get('TERLAN_TEST_SUITE_SCOPE', '')
handoff = pathlib.Path(os.environ['TERLAN_RUST_SUITE_PREPARED_HARNESS'])
if scope == 'library-shard-9':
    assert handoff.read_text() == 'hosted'
    assert os.environ['TERLAN_TEST_REQUIRE_SHARD_RECEIPTS'] == '0'
    pathlib.Path(os.environ['TERLAN_RUST_SUITE_REPORT']).write_text('{}')
    sys.exit(0)
assert str(handoff) == pathlib.Path('prepared').read_text().splitlines()[-1]
assert handoff.read_text() == 'local'
if scope.startswith('library-shard-'):
    shard = int(scope.rsplit('-', 1)[1])
    with open('state', 'a+') as state:
        fcntl.flock(state, fcntl.LOCK_EX)
        state.seek(0)
        data = json.loads(state.read() or '{"active":0,"peak":0,"seen":[]}')
        data['active'] += 1
        data['peak'] = max(data['peak'], data['active'])
        data['seen'].append(shard)
        state.seek(0); state.truncate(); json.dump(data, state)
    if os.environ.get("MOCK_WAIT_ANY"):
        # Owner 5 can finish only after another owner has reused the
        # slot left by owner 4. A FIFO wait would block here.
        if shard == 5:
            pathlib.Path("started").touch()
        if shard == 3:
            assert pathlib.Path("started").exists(), "longest shard was left to the end"
            pathlib.Path("replacement").touch()
        signal = {4: "started", 5: "replacement"}.get(shard)
        if signal:
            deadline = time.monotonic() + 10
            while not pathlib.Path(signal).exists():
                assert time.monotonic() < deadline, "idle slot was not reused"
                time.sleep(0.01)
    time.sleep(0.06 if shard % 2 else 0.02)
    with open('state', 'r+') as state:
        fcntl.flock(state, fcntl.LOCK_EX)
        data = json.load(state)
        data['active'] -= 1
        state.seek(0); state.truncate(); json.dump(data, state)
    sys.exit(19 if str(shard) == os.environ.get('MOCK_FAIL_SHARD') else 0)
assert os.environ['TERLAN_TEST_REQUIRE_SHARD_RECEIPTS'] == '1'
assert json.loads(pathlib.Path('state').read_text())['active'] == 0
pathlib.Path('closed').write_text('verified')
report = pathlib.Path(os.environ['TERLAN_RUST_SUITE_REPORT'])
report.parent.mkdir(parents=True, exist_ok=True)
report.write_text('{}')
ORCHESTRATOR
  chmod +x "$orchestrator_path"
  if (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )); then
    export MOCK_WAIT_ANY=1
  fi
  TERLAN_TEST_SUITE_SCOPE=library-shard-9 run_workspace_suite
  test ! -e prepared
  for failure in metadata prepare missing; do
    status=0
    MOCK_FAILURE="$failure" run_workspace_suite || status=$?
    case "$failure" in
      metadata) test "$status" = 32; test ! -e prepared ;;
      prepare) test "$status" = 33 ;;
      missing) test "$status" = 1 ;;
    esac
    test ! -e state
    test ! -e closed
  done
  for failed_shard in '' 4 2 1; do
    rm -f state closed replacement started
    : > prepared
    export MOCK_FAIL_SHARD="$failed_shard"
    status=0
    run_workspace_suite || status=$?
    test "$(wc -l < prepared)" = 1
    test "$TERLAN_RUST_SUITE_PREPARED_HARNESS" = "$PWD/hosted.json"
    test ! -e unexpected-cargo
    python3 - <<'CHECK'
import json
state = json.load(open('state'))
assert state['active'] == 0, state
assert 1 <= state['peak'] <= 2, state
assert sorted(state['seen']) == [1, 2, 3, 4, 5], state
CHECK
    if [[ -z "$failed_shard" ]]; then
      test "$status" = 0
      test -s closed
    else
      test "$status" != 0
      test ! -e closed
    fi
  done
  for setting in zero failed-query; do
    rm -f state closed
    if [[ "$setting" == zero ]]; then
      export MOCK_JOBS=0 MOCK_QUERY_STATUS=0
    else
      export MOCK_JOBS=2 MOCK_QUERY_STATUS=29
    fi
    status=0
    run_workspace_suite || status=$?
    test "$status" != 0
    test ! -e state
    test ! -e closed
  done
)

echo 'Git hook regression tests passed.'
