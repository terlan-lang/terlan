#!/usr/bin/env bash
# Build changed Terlan sources with their package context and execute affected tests.
set -euo pipefail
changes=$1
base=$2
terlc=$3
typed_css_checked=$4
prechecked=${5:-/dev/null}
specialized_tests=${6:-/dev/null}
timings=${TERLAN_HOOK_TIMINGS:-1}
case "$timings" in 0|1) ;; *) echo 'TERLAN_HOOK_TIMINGS must be 0 or 1' >&2; exit 2 ;; esac
scope=${TERLAN_HOOK_TERLAN_SCOPE:-complete}
case "$scope" in complete|checks|tests|semantic|packages) ;; *) echo 'invalid Terlan hook scope' >&2; exit 2 ;; esac
terlan_cache_dir=${TERLAN_HOOK_TERLAN_CACHE_DIR:-}
receipt_dir=${TERLAN_HOOK_VALIDATION_RECEIPT_DIR:-}
receipt_schema=terlan-hook-validation-v3
compiler_identity=${TERLAN_HOOK_COMPILER_INPUT_KEY:-}
compiler_semantics_changed=false
if grep -Eq '^crates/terlan/src/compiler/.*\.rs$' "$changes"; then
  compiler_semantics_changed=true
fi
# Native application planning grows with the union of every test root. Keep
# default admission images isolated; checked dependency artifacts are reused
# across commands without creating a nonlinear aggregate closure.
if [[ -n "$compiler_identity" \
  && ! "$compiler_identity" =~ ^[0-9a-f]{40,64}$ ]]; then
  echo 'Invalid staged compiler input identity' >&2
  exit 2
fi
if [[ -z "$compiler_identity" ]]; then
  compiler_identity=$(git hash-object "$terlc")
fi
hook_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
source "$hook_dir/terlan_validation_cache.sh"
coverage_sources_supported=false
if "$terlc" test --help 2>&1 | grep -Fq -- '--coverage-source'; then
  coverage_sources_supported=true
fi
project_root() {
  local path=$1 directory
  directory=$(dirname "$path")
  while [[ "$directory" != / ]]; do
    if [[ -f "$directory/terlan.toml" ]]; then
      printf '%s\n' "$directory"
      return 0
    fi
    [[ "$directory" == . ]] && break
    directory=$(dirname "$directory")
  done
  case "$path" in
    std/*/*) printf '%s/%s\n' "${path%%/*}" "$(cut -d/ -f2 <<< "$path")" ;;
    *) dirname "$path" ;;
  esac
}
run_terlc_unit() {
  local _root=$1; shift
  run_terlc "$@"
}
run_terlc() {
  local started=$SECONDS status selected_cache_dir
  local command=("$terlc")
  if [[ "$timings" == 1 ]]; then command+=(--timings); fi
  selected_cache_dir=${TERLAN_ACTIVE_UNIT_CACHE_DIR:-$terlan_cache_dir}
  echo "pre-commit: terlc $*"
  if [[ -n "$selected_cache_dir" ]]; then
    mkdir -p "$selected_cache_dir"
    command+=(--cache-dir "$selected_cache_dir")
    if "${command[@]}" "$@"; then status=0; else status=$?; fi
  else
    if "${command[@]}" "$@"; then status=0; else status=$?; fi
  fi
  local elapsed=$((SECONDS - started))
  echo "pre-commit: terlc ${1:-command} finished in ${elapsed}s"
  if (( elapsed > 60 )); then
    echo "pre-commit: red flag: terlc ${1:-command} exceeded 60s; rerun with --timings" >&2
  fi
  return "$status"
}
run_project_check() {
  local root=$1 path relative full_project=false; shift
  local paths=()
  if [[ -f "$root/terlan.toml" ]]; then
    for path in "$@"; do
      if [[ "$path" == "$root" ]]; then
        full_project=true
        continue
      fi
      relative=${path#"$root"/}
      case "$relative" in
        terlan.toml) full_project=true ;;
        *) paths+=("$relative") ;;
      esac
    done
    if [[ "$full_project" == true || ${#paths[@]} -eq 0 ]]; then
      # `terlc` owns manifest interpretation. Checking the project directory
      # makes it resolve every configured `[build].source_roots` entry instead
      # of teaching this hook that projects conventionally use `src`.
      (cd "$root" && run_terlc check .)
    else
      # A selected-file batch still loads the complete manifest source graph,
      # but checks each affected entry only once.
      (cd "$root" && run_terlc check "${paths[@]}")
    fi
  else
    run_terlc check "$@"
  fi
}
tested_terlan=(scripts/git_hooks/src/git_hooks/PlanTest.terl scripts/self_validation/release_promotion/src/release_promotion/PreparationEnvironmentTest.terl)
queued_terlan=()
queued_test_roots=()
coverage_sources=()
queued_checks=()
queued_check_roots=()
queue_check() {
  local candidate=$1 previous root
  for previous in "${queued_checks[@]}"; do
    if [[ "$previous" == "$candidate" ]]; then return 0; fi
  done
  root=$(project_root "$candidate")
  if [[ ! -e "$candidate" ]]; then
    # A deleted source still invalidates its surviving package, but a package
    # removed in full has no source graph left to check.
    [[ -f "$root/terlan.toml" ]] || return 0
    candidate=$root
    for previous in "${queued_checks[@]}"; do
      if [[ "$previous" == "$candidate" ]]; then return 0; fi
    done
  fi
  queued_checks+=("$candidate")
  queued_check_roots+=("$root")
}
run_queued_checks() {
  local roots=() root index previous paths
  if [[ ${#queued_checks[@]} -eq 0 ]]; then return 0; fi
  for root in "${queued_check_roots[@]}"; do
    for previous in "${roots[@]}"; do [[ "$previous" == "$root" ]] && continue 2; done
    roots+=("$root")
  done
  for root in "${roots[@]}"; do
    paths=()
    for index in "${!queued_checks[@]}"; do
      [[ ${queued_check_roots[$index]} == "$root" ]] && paths+=("${queued_checks[$index]}")
    done
    echo "pre-commit: project-scoped Terlan source check: $root"
    run_cached_unit check "$root" run_project_check "${paths[@]}"
  done
}
run_terlan_test() {
  local coverage_source=$2 require_coverage=$3 previous root
  for previous in "${tested_terlan[@]}"; do
    if [[ "$previous" == "$1" ]]; then return 0; fi
  done
  if [[ -f "$specialized_tests" ]] && grep -Fqx -- "$1" "$specialized_tests"; then
    queue_check "$1"
    tested_terlan+=("$1")
    echo "pre-commit: specialized owner will execute: $1"
    return 0
  fi
  # Older modules named `*Test.terl` expose a `self_test()` helper instead of
  # test declarations. Their owning package build above still type-checks them,
  # but `terlc test` correctly rejects an empty test selection. Only launch the
  # test runner when it can discover at least one declaration.
  if ! grep -Eq '^[[:space:]]*@test([[:space:](]|$)' "$1"; then
    echo "pre-commit: compiled legacy self-test module: $1"
    queue_check "$coverage_source"
    queue_check "$1"
    tested_terlan+=("$1")
    return 0
  fi
  root=$(project_root "$1")
  queued_terlan+=("$1")
  queued_test_roots+=("$root")
  if [[ "$require_coverage" == true ]]; then
    coverage_sources+=("$coverage_source")
  else
    coverage_sources+=("")
  fi
  tested_terlan+=("$1")
  # Suite drives the runner through real compiler invocations. A runner-only
  # edit still needs that coverage, even if the suite itself did not change.
  if [[ "$coverage_source" == scripts/benchmarks/compilation/src/compilation_benchmark/Runner.terl &&
        "$require_coverage" == true ]]; then
    run_terlan_test "${coverage_source%/*}/SuiteTest.terl" "${coverage_source%/*}/Suite.terl" true
  fi
}
run_queued_terlan_tests() {
  local roots=() root index previous priority
  if [[ ${#queued_terlan[@]} -eq 0 ]]; then return 0; fi
  for root in "${queued_test_roots[@]}"; do
    for previous in "${roots[@]}"; do [[ "$previous" == "$root" ]] && continue 2; done
    roots+=("$root")
  done
  # Changed compiler contracts can invalidate every downstream package. Run
  # their focused owners first so a compiler failure cannot hide behind a
  # sequence of otherwise-cheap package tests.
  for priority in compiler package; do
    case "$scope:$priority" in semantic:package|packages:compiler) continue ;; esac
    for root in "${roots[@]}"; do
      case "$root" in
        compiler/semantic)
          [[ "$priority" == compiler ]] || continue
          ;;
        *) [[ "$priority" == package ]] || continue ;;
      esac
      run_queued_test_root "$root"
    done
  done
}
run_queued_test_batch() {
  local root=$1; shift
  local command=(test) sources=() source previous
  while [[ $# -gt 0 && $1 != -- ]]; do command+=("$1"); shift; done
  shift
  while [[ $# -gt 0 ]]; do
    source=$1; shift
    for previous in "${sources[@]}"; do [[ "$previous" == "$source" ]] && continue 2; done
    sources+=("$source")
  done
  if (( ${#sources[@]} > 0 )); then
    command+=(--coverage)
    if [[ "$coverage_sources_supported" == true ]]; then
      for source in "${sources[@]}"; do command+=(--coverage-source "$source"); done
    fi
    command+=(--coverage-threshold 100)
  fi
  echo "pre-commit: affected Terlan test batch (${#sources[@]} source(s)): $root"
  run_cached_unit test "$root" run_terlc_unit "${command[@]}"
}
run_queued_test_root() {
  local root=$1 index source
  local tests=() sources=()
  for index in "${!queued_terlan[@]}"; do
    if [[ ${queued_test_roots[$index]} == "$root" ]]; then
      tests+=("${queued_terlan[$index]}")
      source=${coverage_sources[$index]}
      if [[ -n "$source" ]]; then sources+=("$source"); fi
    fi
  done
  if (( ${#tests[@]} > 0 )); then
    run_queued_test_batch "$root" "${tests[@]}" -- "${sources[@]}"
  fi
  echo "pre-commit: completed affected Terlan tests: $root"
}
check_terlan_source() {
  if [[ "$1" == *terlan.toml ]]; then
    queue_check "$(dirname "$1")"
  elif [[ -f "$1" && "$1" != *Test.terl ]]; then
    queue_check "$1"
  fi
}

# These fixtures exercise test discovery and diagnostics, including invalid syntax.
check_negative_test_model() {
  local fixture expected output status
  local -A diagnostics=()
  while IFS=$'\t' read -r fixture expected; do
    [[ "$fixture" != '#'* ]] || continue
    if [[ "$fixture" != tests/test_model/negative/*.terl || ! -f "$fixture" ||
          -z "$expected" || -n "${diagnostics[$fixture]+present}" ]]; then
      echo "Invalid negative test fixture or expectation: $fixture" >&2
      return 1
    fi
    diagnostics[$fixture]=$expected
  done < tests/test_model/0_0_1_NEGATIVE_TESTS.tsv
  for fixture in tests/test_model/negative/*.terl; do
    expected=${diagnostics[$fixture]:?Missing expected test diagnostic}
    status=0
    output=$(run_terlc test "$fixture" 2>&1) || status=$?
    if [[ "$status" != 1 || "$output" != *"$expected"* ]]; then
      printf 'Expected rejection of %s with %s, got exit %s\n%s\n' \
        "$fixture" "$expected" "$status" "$output" >&2
      return 1
    fi
    echo "pre-commit: verified rejection of $fixture"
  done
}

if [[ "$scope" == complete || "$scope" == checks ]] &&
   grep -Eq '^tests/test_model/(negative/|0_0_1_NEGATIVE_TESTS\.tsv$)' "$changes"; then
  check_negative_test_model
fi

while IFS= read -r path; do
  if [[ "$path" == tests/test_model/negative/*.terl \
    || "$path" == tests/fixtures/* \
    || "$path" == docs/grammar/fixtures/* \
    || "$path" == compiler/self_host/* ]]; then continue; fi
  # The proof oracle checks that this source fails with the specified type mismatch.
  if [[ "$path" == proofs/lean/counterexamples/fixtures/terlc/typed-coreir-return-type-preservation.terl ]]; then
    case "$scope" in
      complete|checks)
        TERLAN_LEAN_COUNTEREXAMPLE_TERLC="$terlc" run_terlc test scripts/self_validation/LeanProofCounterexampleTest.terl
        ;;
    esac
    continue
  fi
  # The typed negative-API owner compiles these fixtures expecting their
  # declared diagnostic. Running them as ordinary tests reverses that contract.
  if [[ "$path" == tests/std/negative/* ]]; then
    echo "pre-commit: negative API owner will execute: $path"
    continue
  fi
  # The typed CSS gate checks every generated property in bounded batches
  # and executes the handwritten CSS tests and browser fixture.
  if [[ "$typed_css_checked" == true && "$path" == std/css/* ]]; then continue; fi
  # JavaScript sources execute through the browser matrix below.
  if [[ "$path" == std/js/* || "$path" == tests/js/* ]]; then continue; fi
  if [[ "$path" == *.terl || "$path" == *.terls || "$path" == *.terli || "$path" == *terlan.toml ]]; then
    if [[ -f "$prechecked" ]] && grep -Fqx -- "$path" "$prechecked"; then
      echo "pre-commit: reused earlier Terlan validation: $path"
      continue
    fi
    if bash "$hook_dir/mechanical_receiver_migration_only.sh" "$base" "$path" "$terlc"; then
      queue_check "$path"
      echo "pre-commit: source-check exact receiver migration: $path"
      continue
    fi
    if bash scripts/git_hooks/formatting_only.sh "$base" "$path" "$terlc"; then
      if [[ "$compiler_semantics_changed" == true && "$path" == *Test.terl ]]; then
        echo "pre-commit: compiler changed; execute formatting-only test: $path"
      else
        # Formatting-only tests do not enter the executable test queue, so retain
        # a cheap source check without linking a separate native image.
        if [[ "$path" == *Test.terl ]]; then
          queue_check "$path"
        fi
        echo "pre-commit: canonical formatting only: $path"
        continue
      fi
    fi
    if [[ "$path" == *Test.terl && -f "$path" ]]; then
      owner=${path%Test.terl}.terl
      if [[ ! -f "$owner" ]]; then owner=$path; fi
      run_terlan_test "$path" "$owner" false
    elif [[ -f "${path%.terl}Test.terl" ]]; then
      run_terlan_test "${path%.terl}Test.terl" "$path" true
    else
      check_terlan_source "$path"
    fi
  fi
done < "$changes"

# Reject source and interface errors before paying for native test images.
# One compiler process checks every queued path in a project so dependency
# discovery and interface loading are shared rather than repeated per file.
case "$scope" in complete|checks) run_queued_checks ;; esac
[[ "$scope" == checks ]] || run_queued_terlan_tests
