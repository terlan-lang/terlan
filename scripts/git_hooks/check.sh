#!/usr/bin/env bash
# Execute the Terlan-owned plan inside the staged-source validation clone.
set -euo pipefail
hook_directory=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
changes=$1
base=$2
cumulative_changes=${3:-$changes}
validated_tree=${4:-$base}
hook_mode=${TERLAN_HOOK_MODE:-fast}
case "$hook_mode" in fast|full) ;; *) echo "unsupported hook mode: $hook_mode" >&2; exit 2 ;; esac
hosted_source_preflight=${TERLAN_HOSTED_SOURCE_PREFLIGHT:-0}
case "$hosted_source_preflight" in 0|1) ;; *) echo "unsupported hosted source-preflight mode: $hosted_source_preflight" >&2; exit 2 ;; esac
hosted_terlan_scope=${TERLAN_HOSTED_TERLAN_SCOPE:-complete}
case "$hosted_terlan_scope" in
  complete|contracts|checks|semantic|packages|artifacts|policy) ;;
  *) echo "unsupported hosted Terlan scope: $hosted_terlan_scope" >&2; exit 2 ;;
esac
# Local admission owns every check. On hosted runners the required matrix
# executes each of these groups once against the same candidate toolchain.
owns_contracts=false
case "$hosted_terlan_scope" in complete|contracts) owns_contracts=true ;; esac
hosted_dependency_audit=${TERLAN_HOSTED_DEPENDENCY_AUDIT:-0}
case "$hosted_dependency_audit" in 0|1) ;; *) echo "unsupported hosted dependency-audit mode: $hosted_dependency_audit" >&2; exit 2 ;; esac
hosted_clippy=${TERLAN_HOSTED_CLIPPY:-0}
case "$hosted_clippy" in 0|1) ;; *) echo "unsupported hosted Clippy mode: $hosted_clippy" >&2; exit 2 ;; esac
hosted_affected_rust_lanes=${TERLAN_HOSTED_AFFECTED_RUST_LANES:-run}
case "$hosted_affected_rust_lanes" in
  run|skip) ;;
  *) echo "unsupported hosted affected-Rust mode: $hosted_affected_rust_lanes" >&2; exit 2 ;;
esac
hosted_workspace_suite_mode=${TERLAN_HOSTED_WORKSPACE_SUITE_MODE:-complete}
case "$hosted_workspace_suite_mode" in
  complete|only|skip) ;;
  *) echo "unsupported hosted workspace suite mode: $hosted_workspace_suite_mode" >&2; exit 2 ;;
esac
target_terlc="$CARGO_TARGET_DIR/debug/terlc"
terlc="$target_terlc"
export TERLC="$terlc"
raw_plan="${changes%.txt}.raw-plan"
preflight_plan="${changes%.txt}.preflight-plan"
plan="${changes%.txt}.plan"
specialized_tests="${changes%.txt}.specialized-tests.txt"
specialized_rust_tests="${changes%.txt}.specialized-rust-tests.txt"
prechecked_terlan="${changes%.txt}.prechecked-terlan.txt"
compiler_input_key=$(bash "$hook_directory/compiler_input_key.sh" "$PWD")
# Local full admission uses the same development dependencies as the
# workspace integration runner. Hosted jobs own their preparation separately.
prepare_workspace_integration=false
if [[ -f Cargo.toml && "$hook_mode" == full && "$hosted_source_preflight" == 0 \
  && "$hosted_affected_rust_lanes" == run && "$hosted_workspace_suite_mode" == complete ]]; then
  prepare_workspace_integration=true
  compiler_input_key=$(
    {
      printf '%s\n' local-workspace-integration-v1 "$compiler_input_key"
      git ls-files -s -z -- ':(glob)**/Cargo.toml'
    } | git hash-object --stdin
  )
fi
compiler_input_receipt="$CARGO_TARGET_DIR/.terlan-compiler-input"
compiler_binary_receipt="$CARGO_TARGET_DIR/.terlan-compiler-binaries"
exact_compiler_inputs=false
target_vm="$CARGO_TARGET_DIR/debug/terlan-vm"
target_worker="$CARGO_TARGET_DIR/debug/terlan-native-worker"
target_quality="$CARGO_TARGET_DIR/debug/terlan-quality"
candidate_toolchain_digest=""
if [[ -x "$target_terlc" && -x "$target_vm" && -x "$target_worker" && -x "$target_quality" \
  && ! -L "$target_terlc" && ! -L "$target_vm" && ! -L "$target_worker" \
  && ! -L "$target_quality" ]]; then
  candidate_toolchain_digest=$(bash "$hook_directory/toolchain_digest.sh" "$CARGO_TARGET_DIR/debug")
fi
if [[ -x "$target_terlc" \
  && -x "$target_vm" \
  && -x "$target_worker" \
  && -x "$target_quality" \
  && ! -L "$target_terlc" \
  && ! -L "$target_vm" \
  && ! -L "$target_worker" \
  && ! -L "$target_quality" \
  && -f "$compiler_input_receipt" \
  && ! -L "$compiler_input_receipt" \
  && -f "$compiler_binary_receipt" \
  && ! -L "$compiler_binary_receipt" \
  && $(wc -l < "$compiler_input_receipt") == 1 \
  && $(wc -l < "$compiler_binary_receipt") == 1 \
  && $(sed -n '1p' "$compiler_input_receipt") == "$compiler_input_key" \
  && $(sed -n '1p' "$compiler_binary_receipt") == "$candidate_toolchain_digest" ]]; then
  exact_compiler_inputs=true
fi
compiler_build=true
if [[ "$exact_compiler_inputs" == true ]]; then compiler_build=false; fi
run_plan() {
  local compiler=$1 planner_artifact planner_cache planner_identity planner_receipt
  local planner_runner planner_tree temporary_artifact temporary_receipt
  local planner_arguments=("$changes")
  if [[ "$hosted_source_preflight" == 1 ]]; then
    planner_arguments+=(--hosted-source-preflight)
  fi
  planner_cache="$CARGO_TARGET_DIR/terlan-cache/hook-plan"
  planner_artifact="$planner_cache/scripts_Plan.tvm"
  planner_receipt="$planner_cache/script-image.receipt"
  planner_runner="$(dirname "$compiler")/terlan-vm"
  planner_tree=$(git write-tree)
  planner_identity=""
  if [[ -x "$planner_runner" && ! -L "$planner_runner" ]]; then
    planner_identity=$({
      git rev-parse \
        "$planner_tree:scripts/git_hooks/scripts/Plan.terls" \
        "$planner_tree:scripts/git_hooks/src/git_hooks" \
        "$planner_tree:scripts/ci/src/ci/RustFormatting.terl" \
        "$planner_tree:std"
      sha256sum "$compiler" "$planner_runner" | awk '{print $1}'
    } | sha256sum | awk '{print $1}')
  fi
  : > "$raw_plan"
  if [[ -n "$planner_identity" \
    && -f "$planner_artifact" && -f "$planner_receipt" \
    && $(<"$planner_receipt") == "$planner_identity" ]]; then
    echo "pre-commit: reuse compiled Terlan planner $planner_artifact"
    if ! "$planner_runner" run "$planner_artifact" --script-eval -- \
      "${planner_arguments[@]}" > "$raw_plan"; then
      echo 'pre-commit: cached candidate planner failed' >&2
      return 1
    fi
  elif ! "$compiler" run scripts/git_hooks/scripts/Plan.terls -- \
    "${planner_arguments[@]}" > "$raw_plan"; then
    echo 'pre-commit: candidate compiler could not produce a validation plan' >&2
    return 1
  elif [[ -n "$planner_identity" && -f _build/vm/scripts_Plan.tvm ]]; then
    mkdir -p "$planner_cache"
    temporary_artifact=$(mktemp "$planner_cache/.scripts_Plan.tvm.XXXXXX")
    temporary_receipt=$(mktemp "$planner_cache/.script-image.receipt.XXXXXX")
    cp _build/vm/scripts_Plan.tvm "$temporary_artifact"
    printf '%s\n' "$planner_identity" > "$temporary_receipt"
    mv "$temporary_artifact" "$planner_artifact"
    mv "$temporary_receipt" "$planner_receipt"
  fi
  if [[ ! -s "$raw_plan" ]]; then
    echo 'pre-commit: candidate compiler produced an empty validation plan' >&2
    return 1
  fi
  if [[ -f tests/language/RepeatedLetSyntaxTest.terl ]] \
    && ! "$compiler" check tests/language/RepeatedLetSyntaxTest.terl >/dev/null; then
    echo 'pre-commit: candidate compiler rejected the syntax sentinel' >&2
    return 1
  fi
}
if [[ "$hook_mode" == fast ]]; then
  terlc=${TERLAN_HOOK_LATEST_TERLC:-$target_terlc}
  if [[ ! -x "$terlc" || -L "$terlc" ]]; then
    echo 'pre-commit: fast admission requires a locally built terlc' >&2
    exit 1
  fi
  export TERLC="$terlc"
  run_plan "$terlc" || { echo 'pre-commit: latest terlc cannot plan the staged source' >&2; exit 1; }
  compiler_build=false
  echo "pre-commit: fast admission uses $terlc"
elif [[ "$compiler_build" == false ]]; then
  run_plan "$terlc"
fi

# Both policies execute the same source image. Keep policy result receipts
# separate, but reuse construction under the exact source and binary identity.
run_rust_quality_policy() {
  local compiler=$1 runner=$2 source_tree=$3 cache_root source_identity
  shift 3
  test "${1:-}" = --
  shift
  cache_root="$CARGO_TARGET_DIR/terlan-cache/rust-headroom"
  source_identity=$(
    git rev-parse \
      "$source_tree:scripts/self_validation/rust_quality" \
      "$source_tree:std" \
      | sha256sum \
      | awk '{print $1}'
  )
  TERLAN_RUST_QUALITY_ROOT="$PWD" \
    bash scripts/git_hooks/run_cached_terlan_script.sh \
      "$compiler" \
      "$runner" \
      scripts/self_validation/rust_quality/scripts/RustQuality.terls \
      "$cache_root/build/vm/scripts_RustQuality.tvm" \
      "$cache_root/build" \
      "$cache_root/compiler" \
      "$source_identity" \
      -- "$@"
}

run_changed_rust_headroom() {
  local compiler=$1 candidate_commit candidate_tree runner
  candidate_tree=$(git write-tree)
  candidate_commit=$(
    printf 'pre-commit changed Rust headroom\n' \
      | GIT_AUTHOR_NAME=terlan-pre-commit \
        GIT_AUTHOR_EMAIL=pre-commit@terlan.invalid \
        GIT_COMMITTER_NAME=terlan-pre-commit \
        GIT_COMMITTER_EMAIL=pre-commit@terlan.invalid \
        git commit-tree "$candidate_tree" -p "$base"
  )
  runner=${TERLAN_VM_RUNNER:-$(dirname "$compiler")/terlan-vm}
  echo 'pre-commit: early changed Rust file headroom'
  run_rust_quality_policy "$compiler" "$runner" "$candidate_tree" \
    -- file-headroom-changed-check "$validated_tree" "$candidate_commit"
}

# CI applies this changed-file contract before any compiler lane. Mirror that
# ordering locally so a deterministic source-size failure never invalidates a
# successfully built and tested candidate.
changed_rust=false
if awk '/\.rs$/ { found = 1 } END { exit found ? 0 : 1 }' "$cumulative_changes"; then
  changed_rust=true
fi
headroom_pending=false
if [[ "$changed_rust" == true ]]; then
  if [[ ${TERLAN_HOSTED_SOURCE_PREFLIGHT:-0} == 1 ]]; then
    echo 'pre-commit: reuse hosted changed Rust file headroom'
  elif [[ "$exact_compiler_inputs" == true && -x "$terlc" && ! -L "$terlc" ]]; then
    run_changed_rust_headroom "$terlc"
  else
    headroom_pending=true
    echo 'pre-commit: defer changed Rust headroom until exact compiler bootstrap'
  fi
fi

native_test_companions_ready=false
candidate_compiler_ready=false
build_exact_candidate_compiler() {
  echo 'pre-commit: build exact candidate compiler and companions once'
  local -a selection=(-p terlan --features validation-union)
  if [[ "$prepare_workspace_integration" == true ]]; then
    # Cargo builds these tools again for integration if their transitive
    # features differ. Only prepare binaries here. The suite still runs them.
    selection=(--workspace --test integration --features terlan/validation-union)
  fi
  cargo build --locked "${selection[@]}" \
    --bin terlc --bin terlan-vm --bin terlan-native-worker --bin terlan-quality
  local temporary_binary_receipt temporary_compiler_receipt temporary_worker_receipt
  temporary_compiler_receipt=$(mktemp "$CARGO_TARGET_DIR/.terlan-compiler-input.XXXXXX")
  printf '%s\n' "$compiler_input_key" > "$temporary_compiler_receipt"
  mv "$temporary_compiler_receipt" "$compiler_input_receipt"
  temporary_worker_receipt=$(mktemp "$CARGO_TARGET_DIR/.terlan-native-worker-input.XXXXXX")
  printf '%s\n' "$compiler_input_key" > "$temporary_worker_receipt"
  mv "$temporary_worker_receipt" "$CARGO_TARGET_DIR/.terlan-native-worker-input"
  temporary_binary_receipt=$(mktemp "$CARGO_TARGET_DIR/.terlan-compiler-binaries.XXXXXX")
  bash "$hook_directory/toolchain_digest.sh" "$CARGO_TARGET_DIR/debug" \
    > "$temporary_binary_receipt"
  mv "$temporary_binary_receipt" "$compiler_binary_receipt"
  terlc="$target_terlc"
  export TERLC="$terlc"
  export TERLAN_NATIVE_WORKER="$CARGO_TARGET_DIR/debug/terlan-native-worker"
  compiler_build=false
  native_test_companions_ready=true
  candidate_compiler_ready=true
}
if [[ "$compiler_build" == true ]]; then
  # This target survives staged checkout revisions. Cargo dep-info can still
  # point at the prior snapshot even when no caller supplied a shared target.
  # Invalidate workspace-owned fingerprints before every required rebuild.
  cache_metadata=$(mktemp)
  cargo metadata --locked --no-deps --format-version 1 > "$cache_metadata"
  cleanup_cache_metadata() {
    local result=$?
    trap - EXIT
    rm -f "$cache_metadata"
    exit "$result"
  }
  trap cleanup_cache_metadata EXIT
  node scripts/git_hooks/invalidate_workspace_cache.cjs \
    "$cache_metadata" "$CARGO_TARGET_DIR" "$PWD"
  # A partial bundle is a cache miss. Build the compiler, VM, and worker once
  # before invoking a typed script; never borrow another checkout's compiler.
  echo 'pre-commit: prepare exact candidate toolchain'
  build_exact_candidate_compiler
  run_plan "$terlc"
else
  native_test_companions_ready=true
  export TERLAN_NATIVE_WORKER="$target_worker"
  echo 'pre-commit: reuse exact candidate toolchain'
fi
if [[ "$headroom_pending" == true ]]; then
  run_changed_rust_headroom "$terlc"
fi
compiler_validation_identity=$compiler_input_key
if [[ "$terlc" != "$target_terlc" ]]; then
  # A compatible external compiler may bootstrap planning, but its validation
  # evidence is not interchangeable with the staged candidate compiler.
  compiler_validation_identity=$(git hash-object "$terlc")
fi
sed -n 's/^preflight://p' "$raw_plan" > "$preflight_plan"
sed -n 's/^specialized-test://p' "$raw_plan" > "$specialized_tests"
sed -n 's/^specialized-rust-test://p' "$raw_plan" > "$specialized_rust_tests"
grep -Ev '^(preflight:|specialized-test:|specialized-rust-test:)' "$raw_plan" > "$plan"
: > "$prechecked_terlan"
preflight_has() { grep -Fxq "$1" "$preflight_plan"; }
lane_has() { grep -Fxq "$1" "$plan"; }

if [[ "$hook_mode" == fast ]]; then
  admission_started=$SECONDS
  admission_status=0
  fast_jobs=${TERLAN_HOOK_FAST_JOBS:-8}
  case "$fast_jobs" in ''|*[!0-9]*|0) echo 'Invalid fast admission job count' >&2; exit 2 ;; esac
  fast_output_dir=$(mktemp -d "$CARGO_TARGET_DIR/fast-admission.XXXXXX")
  fast_receipt_dir=${TERLAN_HOOK_VALIDATION_RECEIPT_DIR:-$CARGO_TARGET_DIR/validation-results/fast-admission}
  fast_cache_dir="$CARGO_TARGET_DIR/fast-admission-cache/$(git hash-object "$terlc")"
  test ! -L "$fast_receipt_dir"
  test ! -L "$fast_cache_dir"
  mkdir -p "$fast_receipt_dir" "$fast_cache_dir"
  fast_receipt_schema=terlan-fast-admission-v1
  fast_compiler_hash=$(git hash-object "$terlc")
  fast_labels=()
  fast_pids=()
  fast_logs=()
  fast_durations=()
  fast_keys=()
  fast_receipts=()
  declare -A fast_admitted_keys=()
  fast_terlan_paths=()
  while IFS= read -r path; do
    case "$path" in
      compiler/self_host/*|scripts/git_hooks/scripts/Plan.terls) ;;
      *.terl|*.terli|*.terls) [[ -f "$path" ]] && fast_terlan_paths+=("$path") ;;
    esac
  done < "$cumulative_changes"
  fast_rust_format() {
    "$terlc" run scripts/ci/scripts/CheckRustFormatting.terls \
      --out-dir "$fast_cache_dir/rust-format-build" \
      --cache-dir "$fast_cache_dir/rust-format-cache" \
      -- --paths-file "$changes"
  }
  fast_grammar() {
    local status=0
    TERLAN_EBNF_ROOT="$PWD" TERLAN_EBNF_COMPILER="$terlc" \
      "$terlc" run scripts/self_validation/EbnfValidator.terls \
        --out-dir "$fast_cache_dir/grammar-build" \
        --cache-dir "$fast_cache_dir/grammar-cache" || status=1
    TERLAN_SYNTAX_ARTIFACT_ROOT="$PWD" TERLAN_SYNTAX_ARTIFACT_COMPILER="$terlc" \
      "$terlc" run scripts/ci/scripts/SyncSyntaxContractArtifacts.terls \
        --out-dir "$fast_cache_dir/syntax-artifacts-build" \
        --cache-dir "$fast_cache_dir/syntax-artifacts-cache" \
        -- --check || status=1
    return "$status"
  }
  fast_terlan_format() {
    local status=0 lint_pid format_pid
    if (( ${#fast_terlan_paths[@]} == 0 )); then return 0; fi
    (printf '%s\0' "${fast_terlan_paths[@]}" \
      | xargs -0 -r -n 48 -P "$fast_jobs" "$terlc" lint --only TL0009 --only TL0010) &
    lint_pid=$!
    (printf '%s\0' "${fast_terlan_paths[@]}" \
      | xargs -0 -r -n 48 -P "$fast_jobs" "$terlc" fmt --check) &
    format_pid=$!
    wait "$lint_pid" || status=1
    wait "$format_pid" || status=1
    return "$status"
  }
  fast_shell() {
    local status=0 path
    while IFS= read -r path; do
      if [[ -f "$path" && ( "$path" == *.sh || "$path" == .githooks/* ) ]]; then
        bash -n "$path" || status=1
      fi
    done < "$changes"
    return "$status"
  }
  fast_gate_key() {
    local label=$1 path
    {
      printf '%s\n%s\n%s\n' "$fast_receipt_schema" "$label" "$fast_compiler_hash"
      git ls-files -s -- scripts/git_hooks/check.sh \
        scripts/git_hooks/scripts/Plan.terls \
        scripts/git_hooks/src/git_hooks/Plan.terl
      for tool in git bash xargs; do
        tool_path=$(command -v "$tool")
        printf 'tool:%s:%s\n' "$tool" "$(git hash-object "$tool_path")"
      done
      case "$label" in
        rust-format)
          git ls-files -s -z -- rustfmt.toml scripts/ci/scripts/CheckRustFormatting.terls \
            scripts/ci/src/ci/RustFormatting.terl
          while IFS= read -r path; do
            case "$path" in *.rs) printf 'path:%s\n' "$path"; git ls-files -s -- "$path" ;; esac
          done < "$changes"
          ;;
        grammar)
          git ls-files -s -z -- docs/grammar crates/terlan/src/compiler/syntax \
            proofs/lean/artifacts proofs/lean/ci/lean-proof-artifacts.tsv \
            proofs/lean/parser_shape/ParserShape.lean tests/fixtures/phase_contract \
            scripts/ci/scripts/SyncSyntaxContractArtifacts.terls \
            scripts/ci/src/ci/SyntaxContractArtifacts.terl \
            scripts/self_validation/EbnfValidator.terls
          ;;
        terlan-format)
          while IFS= read -r path; do
            case "$path" in
              *.terl|*.terli|*.terls)
                printf 'path:%s\n' "$path"
                git ls-files -s -- "$path"
                ;;
            esac
          done < "$cumulative_changes"
          ;;
        shell)
          while IFS= read -r path; do
            case "$path" in *.sh|.githooks/*) printf 'path:%s\n' "$path"; git ls-files -s -- "$path" ;; esac
          done < "$changes"
          ;;
      esac
    } | git hash-object --stdin
  }
  start_fast_gate() {
    local label=$1 function=$2 log="$fast_output_dir/$1.log" \
      duration="$fast_output_dir/$1.duration" key receipt
    key=$(fast_gate_key "$label")
    receipt="$fast_receipt_dir/$label-$key.passed"
    if [[ ${TERLAN_TEST_FORCE_RERUN:-0} != 1 \
      && -f "$receipt" \
      && $(wc -l < "$receipt") == 2 \
      && $(sed -n '1p' "$receipt") == "$fast_receipt_schema" \
      && $(sed -n '2p' "$receipt") == "$key" ]]; then
      echo "pre-commit: reuse $label ($key)"
      fast_admitted_keys["$label"]=$key
      return 0
    fi
    echo "pre-commit: start $label"
    (
      gate_started=$SECONDS
      set +e
      "$function"
      gate_status=$?
      set -e
      printf '%s\n' "$((SECONDS - gate_started))" > "$duration"
      exit "$gate_status"
    ) >"$log" 2>&1 &
    fast_labels+=("$label")
    fast_pids+=("$!")
    fast_logs+=("$log")
    fast_durations+=("$duration")
    fast_keys+=("$key")
    fast_receipts+=("$receipt")
  }
  if preflight_has rust-format; then
    start_fast_gate rust-format fast_rust_format
  fi
  if preflight_has grammar; then
    start_fast_gate grammar fast_grammar
  fi
  if (( ${#fast_terlan_paths[@]} > 0 )); then
    echo "pre-commit: cumulative Terlan syntax (${#fast_terlan_paths[@]} paths, $fast_jobs workers)"
    start_fast_gate terlan-format fast_terlan_format
  fi
  start_fast_gate shell fast_shell
  for index in "${!fast_pids[@]}"; do
    fast_elapsed=unknown
    if wait "${fast_pids[$index]}"; then
      if [[ -f ${fast_durations[$index]} ]]; then
        fast_elapsed=$(sed -n '1p' "${fast_durations[$index]}")s
      fi
      echo "pre-commit: pass ${fast_labels[$index]} (${fast_elapsed})"
      temporary_fast_receipt=$(mktemp "$fast_receipt_dir/.fast-admission.XXXXXX")
      printf '%s\n%s\n' "$fast_receipt_schema" "${fast_keys[$index]}" > "$temporary_fast_receipt"
      mv "$temporary_fast_receipt" "${fast_receipts[$index]}"
      fast_admitted_keys["${fast_labels[$index]}"]=${fast_keys[$index]}
    else
      admission_status=1
      if [[ -f ${fast_durations[$index]} ]]; then
        fast_elapsed=$(sed -n '1p' "${fast_durations[$index]}")s
      fi
      echo "pre-commit: fail ${fast_labels[$index]} (${fast_elapsed})" >&2
    fi
    cat "${fast_logs[$index]}"
  done
  rm -rf -- "$fast_output_dir"
  admission_elapsed=$((SECONDS - admission_started))
  echo "pre-commit: fast admission finished in ${admission_elapsed}s"
  if (( admission_elapsed > ${TERLAN_HOOK_FAST_TIMEOUT_SECONDS:-60} )); then
    echo 'pre-commit: fast admission exceeded its performance budget' >&2
    admission_status=1
  fi
  if (( admission_status != 0 )); then exit "$admission_status"; fi
  candidate_plan="${changes%.txt}.candidate-plan"
  {
    while IFS= read -r label; do
      [[ -n "$label" ]] || continue
      if [[ -n ${fast_admitted_keys[$label]+present} ]]; then
        printf 'admitted:%s:%s\n' "$label" "${fast_admitted_keys[$label]}"
      else
        printf 'preflight:%s\n' "$label"
      fi
    done < "$preflight_plan"
    while IFS= read -r label; do
      [[ -n "$label" ]] || continue
      if [[ -n ${fast_admitted_keys[$label]+present} ]]; then
        printf 'admitted:%s:%s\n' "$label" "${fast_admitted_keys[$label]}"
      else
        printf '%s\n' "$label"
      fi
    done < "$plan"
  } > "$candidate_plan"
  echo "pre-commit: candidate validation deferred to content-addressed graph $candidate_plan"
  exit 0
fi

if [[ "$owns_contracts" == true ]] && preflight_has rust-format; then
  echo 'pre-commit: changed Rust formatting'
  "$terlc" run scripts/ci/scripts/CheckRustFormatting.terls -- --paths-file "$changes"
fi

# Hosted CI requires the separate release-component-features job.
if [[ "$hosted_terlan_scope" == complete ]] && lane_has clippy; then
  echo 'pre-commit: exact release component feature sets'
  make --no-print-directory release-component-feature-check
fi

if [[ "$owns_contracts" == true ]] && preflight_has grammar; then
  echo 'pre-commit: early canonical grammar and summary'
  TERLAN_EBNF_ROOT="$PWD" TERLAN_EBNF_COMPILER="$terlc" \
    "$terlc" run scripts/self_validation/EbnfValidator.terls
  TERLAN_SYNTAX_ARTIFACT_ROOT="$PWD" TERLAN_SYNTAX_ARTIFACT_COMPILER="$terlc" \
    "$terlc" run scripts/ci/scripts/SyncSyntaxContractArtifacts.terls -- --check
fi

terlan_paths=()
while IFS= read -r path; do
  case "$path" in
    compiler/self_host/*)
      # Self-host development is validated by its explicit parallel targets,
      # never by production commit or release admission.
      ;;
    tests/fixtures/*|docs/grammar/fixtures/*|tests/test_model/negative/*)
      # Parser/phase and Rust fixture owners check these exact inputs, including
      # malformed syntax. Keep style selection aligned with ci.TerlanStyle.
      ;;
    scripts/git_hooks/scripts/Plan.terls)
      # This bootstrap planner is executed before this point and deliberately
      # stays parseable by both the previous and candidate compiler syntax.
      ;;
    *.terl|*.terli|*.terls)
      if [[ -f "$path" ]]; then terlan_paths+=("$path"); fi
      ;;
  esac
done < "$cumulative_changes"
if [[ "$owns_contracts" == true ]] && (( ${#terlan_paths[@]} > 0 )); then
  echo 'pre-commit: cumulative Terlan readability canonicalization'
  "$terlc" lint --only TL0009 --only TL0010 "${terlan_paths[@]}"
  echo 'pre-commit: cumulative Terlan formatting'
  "$terlc" fmt --check "${terlan_paths[@]}"
fi

if [[ "$owns_contracts" == true ]] && preflight_has rust-lint-allowances; then
  lint_allowance_schema=terlan-rust-lint-allowance-result-v1
  lint_allowance_key="$({
    printf '%s\n%s\n' "$lint_allowance_schema" "$compiler_validation_identity"
    git ls-files -s -- \
      ':(glob)**/*.rs' \
      docs/quality/RUST_LINT_ALLOWANCES.tsv \
      scripts/self_validation/rust_quality
  } | git hash-object --stdin)"
  lint_allowance_receipt_dir="${TERLAN_HOOK_VALIDATION_RECEIPT_DIR:-$CARGO_TARGET_DIR/validation-results/terlan}/rust-lint-allowances"
  lint_allowance_receipt="$lint_allowance_receipt_dir/$lint_allowance_key.passed"
  if [[ ${TERLAN_TEST_FORCE_RERUN:-0} != 1 \
    && -f "$lint_allowance_receipt" \
    && $(wc -l < "$lint_allowance_receipt") == 2 \
    && $(sed -n '1p' "$lint_allowance_receipt") == "$lint_allowance_schema" \
    && $(sed -n '2p' "$lint_allowance_receipt") == "$lint_allowance_key" ]]; then
    echo "pre-commit: reuse Rust lint allowance policy ($lint_allowance_key)"
  else
    echo 'pre-commit: early Rust lint allowance policy'
    paired_terlan_vm="$(dirname "$terlc")/terlan-vm"
    if [[ ! -x "$paired_terlan_vm" || -L "$paired_terlan_vm" ]]; then
      echo "pre-commit: compiler-paired VM is unavailable: $paired_terlan_vm" >&2
      exit 1
    fi
    rust_allowance_paths=()
    lint_allowance_registry_changed=false
    while IFS= read -r path; do
      case "$path" in
        docs/quality/RUST_LINT_ALLOWANCES.tsv)
          lint_allowance_registry_changed=true
          ;;
        *.rs)
          rust_allowance_paths+=("$path")
          ;;
      esac
    done < "$changes"
    if [[ "$lint_allowance_registry_changed" == true ]]; then
      run_rust_quality_policy "$terlc" "$paired_terlan_vm" "$(git write-tree)" \
        -- lint-allowance-check
    else
      run_rust_quality_policy "$terlc" "$paired_terlan_vm" "$(git write-tree)" \
        -- lint-allowance-changed-check "${rust_allowance_paths[@]}"
    fi
    test ! -L "$lint_allowance_receipt_dir"
    mkdir -p "$lint_allowance_receipt_dir"
    temporary_lint_allowance_receipt=$(mktemp "$lint_allowance_receipt_dir/.result.XXXXXX")
    printf '%s\n%s\n' "$lint_allowance_schema" "$lint_allowance_key" \
      > "$temporary_lint_allowance_receipt"
    mv "$temporary_lint_allowance_receipt" "$lint_allowance_receipt"
  fi
fi

quality_tools_ready=false
orchestrator_ready=false
orchestrator_path=
quality_path=
test_program_snapshots_ready=false
ensure_candidate_compiler() {
  if [[ "$candidate_compiler_ready" == true || "$compiler_build" == false ]]; then
    return
  fi
  build_exact_candidate_compiler
  compiler_validation_identity=$compiler_input_key
}
run_artifact_budget() {
  preflight_has artifact-budget || return 0
  echo 'pre-commit: canonical executable size budget'
  # Orchestrator admission can clean stale Cargo outputs. Do it before
  # building the optimized executable whose size is about to be measured.
  ensure_orchestrator
  cargo build --release --locked -p terlan \
    --bin terlc --bin terlan-vm --bin terlan-native-worker
  cargo build --locked -p terlan --bin terlan-native-worker
  cargo build --release --locked -p terlan-test-orchestrator --bin terlan-test-orchestrator
  TERLAN_REPOSITORY_ROOT="$PWD" TERLC="$CARGO_TARGET_DIR/release/terlc" \
    "$CARGO_TARGET_DIR/release/terlc" run scripts/self_validation/BuildArtifactBudgetTest.terl \
      -- --check-executables "$CARGO_TARGET_DIR"
}
ensure_quality_tools() {
  if [[ "$quality_tools_ready" == false ]]; then
    local latest_quality
    latest_quality="$(dirname "$terlc")/terlan-quality"
    if [[ -x "$latest_quality" && ! -L "$latest_quality" ]]; then
      echo "pre-commit: reuse latest validation quality tool $latest_quality"
      quality_path="$latest_quality"
    else
      cargo build --locked -p terlan --bin terlan-quality --features validation-union
      quality_path="$CARGO_TARGET_DIR/debug/terlan-quality"
    fi
    quality_tools_ready=true
  fi
}
ensure_orchestrator() {
  if [[ "$orchestrator_ready" == false ]]; then
    local source digest directory temporary input_key input_receipt temporary_receipt exact_inputs
    echo 'pre-commit: link the exact staged test orchestrator'
    input_key="$({
      printf '%s\n' terlan-staged-test-orchestrator-v1
      git ls-files -s -z -- Cargo.toml Cargo.lock rust-toolchain.toml .cargo \
        crates/terlan-test-orchestrator crates/terlan-process-owner
    } | git hash-object --stdin)"
    input_receipt="$CARGO_TARGET_DIR/.terlan-test-orchestrator-input"
    exact_inputs=false
    if [[ -f "$input_receipt" && ! -L "$input_receipt" ]] \
      && [[ $(wc -l < "$input_receipt") == 1 ]] \
      && [[ $(sed -n '1p' "$input_receipt") == "$input_key" ]]; then
      exact_inputs=true
    fi
    if [[ "$exact_inputs" == false ]]; then
      echo 'pre-commit: invalidate stale test orchestrator package artifacts'
      cargo clean --locked -p terlan-test-orchestrator
    fi
    cargo build --locked -p terlan-test-orchestrator
    source="$CARGO_TARGET_DIR/debug/terlan-test-orchestrator"
    digest=$(sha256sum "$source" | awk '{print $1}')
    directory="$CARGO_TARGET_DIR/validation-tools"
    orchestrator_path="$directory/terlan-test-orchestrator-$digest"
    mkdir -p "$directory"
    if [[ ! -x "$orchestrator_path" \
      || "$(sha256sum "$orchestrator_path" | awk '{print $1}')" != "$digest" ]]; then
      temporary="$orchestrator_path.tmp.$$"
      install -m 755 "$source" "$temporary"
      mv "$temporary" "$orchestrator_path"
    fi
    temporary_receipt=$(mktemp "$CARGO_TARGET_DIR/.terlan-test-orchestrator-input.XXXXXX")
    printf '%s\n' "$input_key" > "$temporary_receipt"
    mv "$temporary_receipt" "$input_receipt"
    orchestrator_ready=true
  fi
}
ensure_native_test_companions() {
  ensure_candidate_compiler
  if [[ "$native_test_companions_ready" == true ]]; then
    return
  fi
  if [[ "$terlc" != "$target_terlc" ]]; then
    local latest_worker
    latest_worker="$(dirname "$terlc")/terlan-native-worker"
    [[ -x "$latest_worker" && ! -L "$latest_worker" ]] || {
      echo "pre-commit: latest compiler has no matching native worker: $latest_worker" >&2
      return 1
    }
    echo "pre-commit: reuse latest native test companion $latest_worker"
    export TERLAN_NATIVE_WORKER="$latest_worker"
    native_test_companions_ready=true
    return
  fi
  local worker="$CARGO_TARGET_DIR/debug/terlan-native-worker"
  local receipt="$CARGO_TARGET_DIR/.terlan-native-worker-input"
  if [[ -x "$worker" \
    && ! -L "$worker" \
    && -f "$receipt" \
    && ! -L "$receipt" \
    && $(wc -l < "$receipt") == 1 \
    && $(sed -n '1p' "$receipt") == "$compiler_input_key" ]]; then
    echo 'pre-commit: reuse exact native test companion'
  else
    echo 'pre-commit: build required native test companion once'
    cargo build --locked -p terlan --bin terlan-native-worker --features validation-union
    local temporary_receipt
    temporary_receipt=$(mktemp "$CARGO_TARGET_DIR/.terlan-native-worker-input.XXXXXX")
    printf '%s\n' "$compiler_input_key" > "$temporary_receipt"
    mv "$temporary_receipt" "$receipt"
  fi
  native_test_companions_ready=true
  export TERLAN_NATIVE_WORKER="$CARGO_TARGET_DIR/debug/terlan-native-worker"
}
snapshot_test_programs() {
  "$orchestrator_path" --snapshot-test-programs "$CARGO_TARGET_DIR"
}
ensure_test_program_snapshots() {
  if [[ "$test_program_snapshots_ready" == false ]]; then
    local directory compiler_directory
    ensure_native_test_companions
    ensure_orchestrator
    compiler_directory=$(dirname "$terlc")
    TERLAN_RUST_SUITE_TERLC="$terlc"
    TERLAN_RUST_SUITE_VM="$compiler_directory/terlan-vm"
    TERLAN_RUST_SUITE_NATIVE_WORKER="$TERLAN_NATIVE_WORKER"
    export TERLAN_RUST_SUITE_TERLC
    export TERLAN_RUST_SUITE_VM
    export TERLAN_RUST_SUITE_NATIVE_WORKER
    directory=$(snapshot_test_programs)
    TERLAN_RUST_SUITE_TERLC="$directory/terlc"
    TERLAN_RUST_SUITE_VM="$directory/terlan-vm"
    TERLAN_RUST_SUITE_NATIVE_WORKER="$directory/terlan-native-worker"
    test_program_snapshots_ready=true
  fi
}
compiler_heavy_test_shape() {
  local host_threads build_threads test_threads
  host_threads=$(getconf _NPROCESSORS_ONLN 2>/dev/null || printf '1\n')
  if [[ ! "$host_threads" =~ ^[1-9][0-9]*$ ]]; then host_threads=1; fi
  build_threads=$(((host_threads + 1) / 2))
  if (( build_threads > 4 )); then build_threads=4; fi
  test_threads=$((host_threads / build_threads))
  if (( test_threads < 1 )); then test_threads=1; fi
  printf '%s %s\n' "$build_threads" "$test_threads"
}
run_terlan_rust_tests() {
  bash scripts/run_exact_cargo_test.sh --locked -p terlan --lib \
    --features validation-union "$@"
}
run_compiler_heavy_rust_tests() {
  local default_build_threads default_test_threads build_threads test_threads
  read -r default_build_threads default_test_threads < <(compiler_heavy_test_shape)
  build_threads=${TERLAN_BUILD_JOBS:-$default_build_threads}
  test_threads=${RUST_TEST_THREADS:-$default_test_threads}
  echo "pre-commit: compiler-heavy Rust shape: tests=$test_threads builds=$build_threads"
  RUST_TEST_THREADS=$test_threads TERLAN_BUILD_JOBS=$build_threads \
    run_terlan_rust_tests "$@"
}
run_specialized_rust_test_owners() {
  local path profile filter inventory selectors changed prepared digest root
  local union_changes="${specialized_rust_tests}.union"
  local postgres_changes="${specialized_rust_tests}.postgres"
  local multicore_changes="${specialized_rust_tests}.multicore"
  local target=()
  [[ -f "$specialized_rust_tests" ]] || return 0
  : > "$union_changes"
  : > "$postgres_changes"
  : > "$multicore_changes"
  while IFS= read -r path; do
    [[ -n "$path" && -f "$path" ]] || continue
    case "$path" in
      # serve-runtime-bin selects the unavailable libpq provider in validation-union.
      crates/terlan/src/commands/db/live_test.rs|\
      crates/terlan/src/runtime/native/postgres/libpq_test.rs|\
      crates/terlan/src/runtime/vm/postgres/libpq_*_test.rs)
        printf '%s\n' "$path" >> "$postgres_changes" ;;
      crates/terlan/src/quality/multicore_tsan_harness_test.rs)
        printf '%s\n' "$path" >> "$multicore_changes" ;;
      *) printf '%s\n' "$path" >> "$union_changes" ;;
    esac
  done < "$specialized_rust_tests"
  for profile in union postgres multicore; do
    changed="${specialized_rust_tests}.${profile}"
    [[ -s "$changed" ]] || continue
    ensure_orchestrator || return $?
    root=crates/terlan/src/lib.rs
    case "$profile" in
      union) target=(--lib --features validation-union) ;;
      postgres) target=(--lib --no-default-features --features native-codegen,postgres-libpq) ;;
      multicore)
        root=crates/terlan/src/quality/multicore_tsan_harness.rs
        target=(--bin terlan-multicore-tsan-harness --no-default-features --features multicore-tsan-harness) ;;
    esac
    inventory="${changed}.inventory"
    selectors="${changed}.selectors"
    # A restored list is useful only when this run's preparation job
    # attests the exact bytes read by the owner resolver.
    if [[ "$profile" == union && "$hosted_affected_rust_lanes" == skip &&
          "$hosted_workspace_suite_mode" == skip ]]; then
      prepared="$CARGO_TARGET_DIR/validation-tools/terlan-library-tests.txt"
      digest=${TERLAN_HOSTED_UNION_INVENTORY_SHA256:-}
      if [[ ! "$digest" =~ ^[0-9a-f]{64}$ || ! -f "$prepared" || -L "$prepared" || ! -s "$prepared" ]]; then
        echo 'pre-commit: missing prepared library inventory or digest' >&2
        return 1
      fi
      cp -- "$prepared" "$inventory" || return $?
      if [[ "$(sha256sum < "$inventory" | cut -d' ' -f1)" != "$digest" ]]; then
        echo 'pre-commit: prepared library inventory digest mismatch' >&2
        return 1
      fi
    else
      cargo test --profile "${TERLAN_CARGO_TEST_PROFILE:-dev}" --locked -p terlan \
        "${target[@]}" -- --list > "$inventory" || return $?
    fi
    "$orchestrator_path" --rust-test-owners "$root" \
      "$changed" "$inventory" > "$selectors" || return $?
    # Keep owner discovery fail-closed. Required hosted library shards execute
    # the entire validation-union inventory, but exclude the live PostgreSQL tests.
    if [[ "$profile" == union && "$hosted_affected_rust_lanes" == skip &&
          "$hosted_workspace_suite_mode" == skip ]]; then
      echo 'pre-commit: hosted library shards run resolved union owners'
      continue
    fi
    while IFS= read -r filter; do
      [[ -n "$filter" ]] || continue
      echo "pre-commit: early changed Rust test owner ($profile): $filter"
      if [[ "$profile" == union ]]; then
        run_compiler_heavy_rust_tests "$filter" || return $?
      elif [[ "$profile" == postgres && "$filter" == *::libpq_docker_gate_test::* ]]; then
        # This module contains only opt-in tests against an isolated server.
        bash scripts/run_exact_cargo_test.sh --locked -p terlan \
          "${target[@]}" "$filter" -- --include-ignored || return $?
      else
        bash scripts/run_exact_cargo_test.sh --locked -p terlan \
          "${target[@]}" "$filter" || return $?
      fi
    done < "$selectors"
  done
}

run_commands_test_lane() {
  run_compiler_heavy_rust_tests commands::test:: \
    && run_compiler_heavy_rust_tests \
    tests::help_test::top_level_usage_hides_internal_scratch_commands -- --exact
}
run_commands_run_lane() {
  run_terlan_rust_tests commands::run::
}
run_commands_vm_artifact_lane() {
  run_compiler_heavy_rust_tests commands::build::vm_artifact:: \
    && run_compiler_heavy_rust_tests \
      commands::build::build_test::tests::artifact_test::vm_artifacts::
}
run_summaries_lane() {
  TERLAN_SUMMARY_HOOK_TERLC="$terlc" \
    bash scripts/git_hooks/stdlib_summaries.sh
}

vm_contract_modules=(
  BitString Bytes Cluster DistributedState DistributedStorage Fault ModelSync
  PersistentActor Process Scheduler Task Timeout
)
run_vm_contracts_lane() {
  local module elapsed started=$SECONDS
  local command=(test) coverage=()
  ensure_native_test_companions
  for module in "${vm_contract_modules[@]}"; do
    command+=("std/vm/${module}Test.terl")
    coverage+=(--coverage-source "std/vm/${module}.terl")
  done
  echo 'pre-commit: early VM source contracts'
  "$terlc" --cache-dir "$CARGO_TARGET_DIR/terlan-cache/vm-contracts" \
    "${command[@]}" --coverage "${coverage[@]}" --coverage-threshold 100
  elapsed=$((SECONDS - started))
  echo "pre-commit: VM source contracts finished in ${elapsed}s"
  if (( elapsed > 60 )); then
    echo 'pre-commit: red flag: VM source contracts exceeded 60s' >&2
  fi
}

core_contract_modules=(
  Atom Bool Effect Float Functional GuardResult Int Option Ordering Result Secret Unit
)
run_core_contracts_lane() {
  local module elapsed started=$SECONDS
  local command=(test) coverage=()
  for module in "${core_contract_modules[@]}"; do
    command+=("std/core/${module}Test.terl")
    coverage+=(--coverage-source "std/core/${module}.terl")
  done
  echo 'pre-commit: early core source contracts'
  "$terlc" --cache-dir "$CARGO_TARGET_DIR/terlan-cache/core-contracts" \
    "${command[@]}" --coverage "${coverage[@]}" --coverage-threshold 100
  # Keep this application separate from core declaration coverage: its
  # effectful cases legitimately specialize helpers owned by the test module.
  # Native lowering changes must still execute it before broad Cargo suites.
  "$terlc" --cache-dir "$CARGO_TARGET_DIR/terlan-cache/core-contracts" \
    test tests/language/ComprehensionGuardsTest.terl
  elapsed=$((SECONDS - started))
  echo "pre-commit: core source contracts finished in ${elapsed}s"
  if (( elapsed > 60 )); then
    echo 'pre-commit: red flag: core source contracts exceeded 60s' >&2
  fi
}

run_focused_rust_crate() {
  local package=$1
  cargo clippy --locked -p "$package" --all-targets -- -D warnings || return $?
  cargo test --profile dev --locked -p "$package"
}

run_test_orchestrator_lane() {
  local module path test_only=true
  local modules=()
  while IFS= read -r path; do
    case "$path" in
      crates/terlan-test-orchestrator/tests/integration.rs)
        test_only=false
        ;;
      crates/terlan-test-orchestrator/tests/*.rs|crates/terlan-test-orchestrator/tests/*/*.rs)
        module=${path#crates/terlan-test-orchestrator/tests/}
        module=${module%%/*}
        module=${module%.rs}
        modules+=("$module")
        ;;
      crates/terlan-test-orchestrator/*)
        test_only=false
        ;;
    esac
  done < "$changes"
  if [[ "$test_only" == true && ${#modules[@]} -gt 0 ]]; then
    cargo clippy --locked -p terlan-test-orchestrator --test integration -- -D warnings \
      || return $?
    while IFS= read -r module; do
      cargo test --profile dev --locked -p terlan-test-orchestrator \
        --test integration "$module" || return $?
    done < <(printf '%s\n' "${modules[@]}" | sort -u)
    return 0
  fi
  run_focused_rust_crate terlan-test-orchestrator
}

run_affected_rust_lane() {
  local lane=$1
  affected_rust_lane_supported=true
  case "$lane" in
    commands-test) run_commands_test_lane ;;
    commands-run) run_commands_run_lane ;;
    commands)
      run_focused_rust_crate terlan-project-manifest || return $?
      ensure_native_test_companions
      run_compiler_heavy_rust_tests commands::
      ;;
    commands-emit-js)
      run_terlan_rust_tests commands::emit_js::
      ;;
    commands-build-cache)
      run_terlan_rust_tests commands::build::source_roots_test::
      run_terlan_rust_tests commands::build::vm_artifact::parallel_compile_test::
      ;;
    commands-build)
      run_focused_rust_crate terlan-project-manifest || return $?
      run_compiler_heavy_rust_tests commands::build::
      ;;
    commands-vm-artifact) run_commands_vm_artifact_lane ;;
    commands-clean)
      run_terlan_rust_tests commands::clean::clean_test
      ;;
    commands-doctor)
      run_terlan_rust_tests commands::doctor::doctor_test
      ;;
    commands-init)
      run_terlan_rust_tests commands::init::init_test
      ;;
    phase)
      run_terlan_rust_tests \
        tests::run_phase_contract_fixtures_match_golden -- --exact
      ;;
    native-ir)
      if lane_has phase; then
        echo 'pre-commit: native IR and phase tests share validation-union artifact'
      fi
      # A dropped guard can produce valid IR that resumes a terminated actor.
      run_terlan_rust_tests compiler::native_ir:: -- \
        runtime::vm::pure_native::effect_execution_test::
      run_template_contract_lane
      run_collection_contract_lane
      run_shape_implication_contract_lane
      ;;
    native-construction)
      run_terlan_rust_tests compiler::native_ir::source_constructor_test::
      ;;
    runtime)
      ensure_native_test_companions
      run_terlan_rust_tests runtime::
      ;;
    package-native-helper)
      ensure_native_test_companions
      run_terlan_rust_tests runtime::vm::package_native_helper::
      ;;
    quality)
      run_terlan_rust_tests quality::
      ;;
    syntax) run_terlan_rust_tests compiler::syntax:: ;;
    compiler)
      # Changes to name resolution also affect REPL examples, direct JS
      # lowering and native test imports. Share the library test process.
      local filters=(compiler:: tests::check_target_profile_progression_test:: tests::emit_js_test::)
      if ! lane_has commands; then
        filters+=(commands::doc::validation::)
        if ! lane_has commands-emit-js; then
          filters+=(commands::emit_js::direct_ast_test::)
        fi
        if ! lane_has commands-test; then
          filters+=(commands::test::test_command_test::execution_cases::closure::)
        fi
      fi
      run_terlan_rust_tests -- "${filters[@]}"
      ;;
    workspace)
      run_workspace_suite
      ;;
    dependencies)
      echo 'pre-commit: Terlan library and binaries reuse candidate Clippy'
      cargo check --locked --workspace --tests --exclude terlan
      ;;
    native-reachability)
      run_terlan_rust_tests \
        compiler::native_ir::open_std_pruning::open_std_pruning_test::
      ;;
    native-planning) run_focused_rust_crate terlan-native-planning ;;
    process-owner) run_focused_rust_crate terlan-process-owner ;;
    project-manifest) run_focused_rust_crate terlan-project-manifest ;;
    type-fuzz) run_focused_rust_crate terlan-type-fuzz ;;
    cli-integration)
      echo 'pre-commit: CLI adapters compiled by candidate workspace Clippy'
      ;;
    test-orchestrator) run_test_orchestrator_lane ;;
    rust-boundary-audit) run_focused_rust_crate terlan-rust-boundary-audit ;;
    *) affected_rust_lane_supported=false; return 0 ;;
  esac
}

run_workspace_suite() {
  local status shard shard_count shard_jobs pid
  local report="$PWD/target/quality/rust-test-suite-report.json"
  local metadata="$PWD/target/quality/rust-cargo-metadata.json"
  local receipts="${TERLAN_RUST_PHASE_RECEIPT_DIR:-${CARGO_TARGET_DIR:-$PWD/target}/validation-results/rust-phases}"
  local shard_reports="$PWD/target/quality/rust-test-suite-shards"
  local pids=()
  ensure_test_program_snapshots || return $?
  TERLC="$TERLAN_RUST_SUITE_TERLC" \
  TERLAN_VALIDATION_BOOTSTRAPPED=1 \
  TERLAN_RUST_ORCHESTRATOR="$orchestrator_path" \
  TERLAN_CARGO_METADATA_OWNER="$orchestrator_path" \
    "$orchestrator_path" --cargo-metadata "$metadata" -- cargo || return $?
  if [[ -z "${TERLAN_TEST_SUITE_SCOPE:-}" || "${TERLAN_TEST_SUITE_SCOPE:-}" == complete ]]; then
    mkdir -p "$shard_reports" || return $?
    # Ask Cargo once per suite. All owners, including the receipt verifier,
    # recheck this declaration and bind the executable before running it.
    local handoff
    handoff=$(mktemp -d "$shard_reports/harness.XXXXXXXX") || return $?
    TERLC="$TERLAN_RUST_SUITE_TERLC" \
      "$orchestrator_path" --prepare-library-harness "$handoff/library.json" || return $?
    if [[ ! -s "$handoff/library.json" ]]; then
      echo 'pre-commit: missing prepared Rust library harness' >&2
      return 1
    fi
    local -x TERLAN_RUST_SUITE_PREPARED_HARNESS="$handoff/library.json"
    shard_count=$("$orchestrator_path" --library-shard-count) || return $?
    case "$shard_count" in ''|*[!0-9]*|0) echo 'Invalid Rust library shard count' >&2; return 2 ;; esac
    shard_jobs=$("$orchestrator_path" --local-library-shard-jobs) || return $?
    if [[ ! "$shard_jobs" =~ ^[1-9][0-9]*$ ]]; then
      echo 'Invalid local Rust library shard concurrency' >&2; return 2
    fi
    echo "pre-commit: Rust library shards: $shard_count owners, at most $shard_jobs concurrent"
    status=0
    # The final partition includes the long browser interop check. Start
    # from that end so the other owners can finish while it is running.
    local finished slot
    for ((shard = shard_count; shard >= 1; shard--)); do
      if (( ${#pids[@]} >= shard_jobs )); then
        finished=
        # A completed child can disappear from Bash's active jobs while
        # its exact PID status remains available to wait.
        for pid in "${pids[@]}"; do
          if ! kill -0 "$pid" 2>/dev/null; then
            finished=$pid
            break
          fi
        done
        if [[ -n "$finished" ]]; then
          if ! wait "$finished"; then status=1; fi
        elif (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )); then
          # Restrict wait to this suite so other hook jobs keep their status.
          if ! wait -n -p finished "${pids[@]}" 2>/dev/null && [[ -n "${finished:-}" ]]; then
            status=1
          fi
        fi
        # Older shells and jobs that finished during the scan still have
        # explicit PID statuses. Never count an unobserved exit as a pass.
        if [[ -z "${finished:-}" ]]; then
          finished=${pids[0]}
          if ! wait "$finished"; then status=1; fi
        fi
        for slot in "${!pids[@]}"; do
          if [[ "${pids[slot]}" == "$finished" ]]; then
            unset 'pids[slot]'
            break
          fi
        done
        pids=("${pids[@]}")
      fi
      TERLC="$TERLAN_RUST_SUITE_TERLC" \
      TERLAN_VALIDATION_BOOTSTRAPPED=1 \
      TERLAN_RUST_ORCHESTRATOR="$orchestrator_path" \
      TERLAN_CARGO_METADATA_OWNER="$orchestrator_path" \
      TERLAN_RUST_SUITE_REPORT="$shard_reports/$shard.json" \
      TERLAN_RUST_PHASE_RECEIPT_DIR="$receipts" \
      TERLAN_TEST_SUITE_SCOPE="library-shard-$shard" \
        "$orchestrator_path" &
      pids+=("$!")
    done
    for pid in "${pids[@]}"; do
      if ! wait "$pid"; then status=1; fi
    done
    if (( status != 0 )); then
      echo 'pre-commit: parallel Rust library shards failed' >&2
      return "$status"
    fi
  fi
  if TERLC="$TERLAN_RUST_SUITE_TERLC" \
    TERLAN_VALIDATION_BOOTSTRAPPED=1 \
    TERLAN_RUST_ORCHESTRATOR="$orchestrator_path" \
    TERLAN_CARGO_METADATA_OWNER="$orchestrator_path" \
    TERLAN_RUST_SUITE_REPORT="$report" \
    TERLAN_RUST_PHASE_RECEIPT_DIR="$receipts" \
    TERLAN_TEST_REQUIRE_SHARD_RECEIPTS="$([[ ${#pids[@]} -gt 0 ]] && printf 1 || printf 0)" \
      "$orchestrator_path"; then
    test -s "$report" || return 1
    return 0
  else
    status=$?
    echo "pre-commit: canonical Rust suite failed with status $status" >&2
    return "$status"
  fi
}

run_proof_checks() {
  ensure_quality_tools
  # A reused workspace receipt skips run_workspace_suite(), but proof runtime
  # oracles still require the same immutable compiler/VM/worker snapshot.
  ensure_test_program_snapshots
  TERLC="$TERLAN_RUST_SUITE_TERLC" bash scripts/git_hooks/proofs.sh
}

proof_evidence_ready=false
run_proof_evidence() {
  if [[ "$proof_evidence_ready" == true ]]; then return 0; fi
  ensure_quality_tools
  TERLC="$terlc" bash scripts/git_hooks/proof_evidence.sh || return $?
  proof_evidence_ready=true
}

run_release_contract_lane() {
  ensure_quality_tools
  make --no-print-directory vm-release-install-validation-check \
    TERLAN_VALIDATION_BOOTSTRAPPED=1 \
    "TERLAN_QUALITY=$quality_path"
  "$terlc" test scripts/self_validation/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix/ReleaseCleanupTest.terl
}

run_template_contract_lane() {
  "$terlc" test std/template/TemplateTest.terl \
    --coverage --coverage-source std/template/Template.terl \
    --coverage-threshold 100
}

run_collection_contract_lane() {
  "$terlc" test \
    std/collections/EnumerableTest.terl \
    std/collections/IterableTest.terl \
    std/collections/ListTest.terl \
    std/collections/MapTest.terl \
    std/collections/SetTest.terl \
    --coverage \
    --coverage-source std/collections/Enumerable.terl \
    --coverage-source std/collections/Iterable.terl \
    --coverage-source std/collections/Map.terl \
    --coverage-source std/collections/Set.terl \
    --coverage-threshold 100
}

run_shape_implication_contract_lane() {
  "$terlc" test tests/language/ShapeImplicationTest.terl
}

rust_lane_receipt_schema=terlan-affected-rust-lane-v2
rust_lane_receipt_dir="$CARGO_TARGET_DIR/validation-results/rust-lanes"
workspace_lane_selected=false
rust_lane_key() {
  local lane=$1
  {
    printf '%s\n%s\n' "$rust_lane_receipt_schema" "$lane"
    git ls-files -s -z -- . \
      ':(exclude)docs/quality/RUST_DEPENDENCY_IMPACT.json'
    printf '%s\n%s\n' \
      "CARGO_INCREMENTAL=${CARGO_INCREMENTAL:-<default>}" \
      "CARGO_PROFILE_DEV_DEBUG=${CARGO_PROFILE_DEV_DEBUG:-<default>}"
    cargo -Vv
    rustc -Vv
  } | git hash-object --stdin
}
run_cached_affected_rust_lane() {
  local lane=$1 key receipt temporary
  if [[ "$lane" == workspace ]]; then workspace_lane_selected=true; fi
  if [[ "$lane" == workspace && "$hosted_workspace_suite_mode" == skip ]]; then
    echo 'pre-commit: canonical Rust suite owned by parallel hosted jobs'
    return 0
  fi
  key=$(rust_lane_key "$lane")
  receipt="$rust_lane_receipt_dir/$lane-$key.passed"
  if [[ ${TERLAN_TEST_FORCE_RERUN:-0} != 1 \
    && -f "$receipt" \
    && $(wc -l < "$receipt") == 2 \
    && $(sed -n '1p' "$receipt") == "$rust_lane_receipt_schema" \
    && $(sed -n '2p' "$receipt") == "$key" ]]; then
    echo "pre-commit: reuse affected Rust lane $lane ($key)"
    return 0
  fi
  run_affected_rust_lane "$lane"
  if [[ "$affected_rust_lane_supported" == false ]]; then return 0; fi
  test ! -L "$rust_lane_receipt_dir"
  mkdir -p "$rust_lane_receipt_dir"
  temporary=$(mktemp "$rust_lane_receipt_dir/.rust-lane.XXXXXX")
  printf '%s\n%s\n' "$rust_lane_receipt_schema" "$key" > "$temporary"
  mv "$temporary" "$receipt"
}

# Full-repository Rust inventories are release evidence, not commit admission.
# They scan the entire compiler even when one source changes and previously
# delayed actual affected tests by minutes. Publication owns their canonical
# regeneration; pre-commit reaches changed-file checks and executable tests
# without repeating that repository-wide work.
if lane_has rust-reports; then
  echo 'pre-commit: defer full Rust inventories to release validation'
fi

# Executable source contracts must use the exact staged compiler. Building the
# native worker alone can otherwise validate new CoreIR with the previous
# compiler and repeatedly report a failure that the candidate already fixes.
ensure_candidate_compiler

# Cold release binaries and the two Rust test profiles need independent
# hosted budgets. Both jobs are required by the compiler support matrix.
if [[ "$hosted_terlan_scope" == artifacts ]]; then
  run_artifact_budget
  exit 0
fi

if [[ "$hosted_workspace_suite_mode" == only ]]; then
  echo "pre-commit: run isolated hosted Rust suite (${TERLAN_TEST_SUITE_SCOPE:-complete})"
  run_workspace_suite
  exit 0
fi

# Native representation changes are cross-cutting: validate all bounded VM
# source contracts before broad Cargo lanes, then mark them as consumed so
# directly changed stdlib modules are not executed again by terlan.sh.
if lane_has vm-contracts; then
  if [[ "$owns_contracts" == true ]]; then
    run_vm_contracts_lane
  fi
  for module in "${vm_contract_modules[@]}"; do
    printf 'std/vm/%s.terl\nstd/vm/%sTest.terl\n' "$module" "$module" \
      >> "$prechecked_terlan"
  done
  remaining_plan="${plan%.plan}.without-vm-contracts.plan"
  grep -Fvx 'vm-contracts' "$plan" > "$remaining_plan" || true
  mv "$remaining_plan" "$plan"
fi
if lane_has core-contracts; then
  if [[ "$owns_contracts" == true ]]; then
    run_core_contracts_lane
  fi
  for module in "${core_contract_modules[@]}"; do
    printf 'std/core/%s.terl\nstd/core/%sTest.terl\n' "$module" "$module" \
      >> "$prechecked_terlan"
  done
  printf '%s\n' tests/language/ComprehensionGuardsTest.terl >> "$prechecked_terlan"
  remaining_plan="${plan%.plan}.without-core-contracts.plan"
  grep -Fvx 'core-contracts' "$plan" > "$remaining_plan" || true
  mv "$remaining_plan" "$plan"
fi

typed_css_checked=false

if lane_has clippy; then
  if [[ "$hosted_clippy" == 1 ]]; then
    echo 'pre-commit: Clippy owned by hosted compiler lint'
  else
    echo 'pre-commit: early canonical workspace Clippy'
    make --no-print-directory rust-clippy-precommit-check
  fi
fi

if lane_has typed-css; then
  if [[ "$owns_contracts" == true ]]; then
    echo 'pre-commit: typed CSS generation, types, native values, and browser build'
    npm ci --ignore-scripts --prefix tools/css
    npm ci --ignore-scripts --prefix tools/web-toolchain
    TERLC="$terlc" bash scripts/check_typed_css.sh
  fi
  # All scopes must exclude the same generated inputs from project batches.
  typed_css_checked=true
  remaining_plan="${plan%.plan}.without-typed-css.plan"
  grep -Fvx 'typed-css' "$plan" > "$remaining_plan" || true
  mv "$remaining_plan" "$plan"
fi
# Generated Rust reports and source-structure policy fail before any broad
# Terlan compilation. Directly affected compiler and source ownership follows.
if [[ "$hosted_terlan_scope" == contracts ]]; then exit 0; fi
if [[ "$hosted_terlan_scope" != policy ]] && lane_has terlan; then
  echo 'pre-commit: early terlan ownership and coverage'
  # Terlan tests may cross a capability boundary even when no Rust test lane
  # is selected.  Provision the worker at the test boundary so a clean CI
  # checkout behaves exactly like a developer checkout with cached binaries.
  ensure_native_test_companions
  TERLAN_HOOK_TERLAN_CACHE_DIR="$CARGO_TARGET_DIR/terlan-cache" \
    TERLAN_HOOK_VALIDATION_RECEIPT_DIR="${TERLAN_HOOK_VALIDATION_RECEIPT_DIR:-$CARGO_TARGET_DIR/validation-results/terlan}" \
    TERLAN_HOOK_COMPILER_INPUT_KEY="$compiler_validation_identity" \
    TERLAN_HOOK_TERLAN_SCOPE="$hosted_terlan_scope" \
    bash scripts/git_hooks/terlan.sh \
    "$changes" "$base" "$terlc" "$typed_css_checked" "$prechecked_terlan" \
    "$specialized_tests"
fi
# A plan without a Terlan lane must still run policy only once.
case "$hosted_terlan_scope" in checks|semantic|packages) exit 0 ;; esac
if lane_has summaries; then
  echo 'pre-commit: early summary drift'
  run_summaries_lane
fi
# Static shell and Clippy diagnostics are cheap candidate contracts. Run them
# before broad Rust suites so deterministic source failures cannot invalidate
# an expensive test result. Proof validation still follows its runtime owner.
if lane_has shell; then
  echo 'pre-commit: early shell syntax'
  while IFS= read -r path; do
    if [[ -f "$path" && ( "$path" == *.sh || "$path" == .githooks/* ) ]]; then bash -n "$path"; fi
  done < "$changes"
  remaining_plan="${plan%.plan}.without-shell.plan"
  grep -Fvx 'shell' "$plan" > "$remaining_plan" || true
  mv "$remaining_plan" "$plan"
fi
if lane_has release-contract; then
  echo 'pre-commit: early release and install contract'
  run_release_contract_lane
  remaining_plan="${plan%.plan}.without-release-contract.plan"
  grep -Fvx 'release-contract' "$plan" > "$remaining_plan" || true
  mv "$remaining_plan" "$plan"
fi
if preflight_has artifact-bootstrap; then
  echo 'pre-commit: early artifact bootstrap ownership'
  bash scripts/build_artifact_bootstrap_test.sh
fi

if preflight_has rust-docs; then
  echo 'pre-commit: early Rust documentation'
  ensure_quality_tools
  "$quality_path" rust-docs
fi

if preflight_has workflow-contract; then
  echo 'pre-commit: early workflow contract'
  workflow_contract_cache="$CARGO_TARGET_DIR/terlan-validators/tvm-aot-platform-matrix"
  "$terlc" test \
    scripts/self_validation/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix/WorkflowContractTest.terl \
    --out-dir "$workflow_contract_cache/test-build" \
    --cache-dir "$workflow_contract_cache/test-cache" \
    --coverage --coverage-threshold 100
  printf '%s\n' \
    scripts/self_validation/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix/Core.terl \
    scripts/self_validation/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix/MulticoreContract.terl \
    scripts/self_validation/tvm_aot_platform_matrix/src/tvm_aot_platform_matrix/WorkflowContractTest.terl \
    >> "$prechecked_terlan"
fi

# Reject static proof-policy drift before broad Rust execution. The later proof
# lane shares this successful preflight within this immutable validation run.
if lane_has proofs; then
  echo 'pre-commit: early proof evidence'
  run_proof_evidence
fi

# A changed test fixture must fail before its broad owning lane. The shared
# Cargo harness is content-addressed, so the subsequent workspace superset
# reuses the executable rather than compiling another copy.
run_specialized_rust_test_owners

# Focused Terlan and generated-contract checks above are cheaper and produce
# more actionable diagnostics than broad Cargo suites. The plan's Clippy marker
# is consumed here because hosted CI and release validation own that distinct
# compiler graph; local pre-commit retains the complete affected test lanes.
remaining_plan="${plan%.plan}.remaining-plan"
: > "$remaining_plan"
while IFS= read -r lane; do
  if [[ "$lane" == clippy ]]; then
    continue
  fi
  if [[ "$hosted_affected_rust_lanes" == skip ]]; then
    case "$lane" in
      cli-integration|core-contracts|phase|commands|commands-emit-js|commands-test|commands-run|commands-vm-artifact|commands-clean|commands-doctor|commands-init|rust-boundary-audit|native-construction|native-reachability|native-ir|package-native-helper|runtime|quality|syntax|compiler|workspace|dependencies|native-planning|process-owner|project-manifest|type-fuzz|test-orchestrator)
        if [[ "$lane" == workspace ]]; then workspace_lane_selected=true; fi
        echo "pre-commit: canonical hosted suites own affected Rust lane: $lane"
        continue
        ;;
    esac
  fi
  affected_rust_lane_supported=true
  # Testing a function in an if condition suppresses errexit throughout
  # its callees. A later successful contract could then seal a failed lane.
  set -E
  trap 'lane_status=$?; echo "pre-commit: early affected Rust lane failed: $lane" >&2; exit "$lane_status"' ERR
  run_cached_affected_rust_lane "$lane"
  trap - ERR
  set +E
  if [[ "$affected_rust_lane_supported" == false ]]; then
    printf '%s\n' "$lane" >> "$remaining_plan"
  else
    echo "pre-commit: early affected Rust lane passed: $lane"
  fi
done < "$plan"
mv "$remaining_plan" "$plan"
if [[ "$workspace_lane_selected" == true ]] && lane_has native-bindings; then
  echo 'pre-commit: canonical Rust suite owns native binding contracts'
  remaining_plan="${plan%.plan}.without-native-bindings.plan"
  grep -Fvx 'native-bindings' "$plan" > "$remaining_plan" || true
  mv "$remaining_plan" "$plan"
fi
if [[ "$workspace_lane_selected" == true ]] && lane_has proofs; then
  echo 'pre-commit: proof checks follow canonical Rust suite'
  run_proof_evidence
  run_proof_checks
  remaining_plan="${plan%.plan}.without-proofs.plan"
  grep -Fvx 'proofs' "$plan" > "$remaining_plan" || true
  mv "$remaining_plan" "$plan"
fi

if preflight_has version-metadata; then
  echo 'pre-commit: release version metadata'
  version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
  test -n "$version"
  cargo metadata --locked --no-deps --format-version 1 >/dev/null
  TERLAN_RELEASE_VERSION="$version" TERLAN_RELEASE_CHANNEL=dev \
    "$terlc" test scripts/self_validation/ReleaseVersionChannelTest.terl
fi
if preflight_has rust-security; then
  if [[ "$hosted_dependency_audit" == 1 ]]; then
    echo 'pre-commit: Rust dependency security audit owned by dedicated hosted job'
  else
    echo 'pre-commit: Rust dependency security audit'
    make --no-print-directory rust-security-audit-check
  fi
fi
if preflight_has node-security; then
  if [[ "$hosted_dependency_audit" == 1 ]]; then
    echo 'pre-commit: locked Node dependency security audit owned by dedicated hosted job'
  else
    echo 'pre-commit: locked Node dependency security audit'
    make --no-print-directory node-security-audit-check
  fi
fi
if preflight_has editor-release; then
  echo 'pre-commit: editor release contracts'
  make --no-print-directory editor-release-contract-check
fi
if preflight_has js-bindings; then
  echo 'pre-commit: generated JavaScript bindings'
  TERLAN_JS_BINDINGS_ROOT="$PWD" TERLAN_JS_BINDINGS_TERLC="$terlc" \
    "$terlc" test scripts/self_validation/JsBindingsDriftTest.terl
fi
if preflight_has negative-api; then
  echo 'pre-commit: standard-library negative API contracts'
  for contract in negative-api io-negative-api; do
    TERLAN_REPOSITORY_ROOT="$PWD" TERLAN_STDLIB_VALIDATION_TERLC="$terlc" \
      "$terlc" run scripts/self_validation/StdlibValidationMain.terl -- "$contract"
  done
fi
if lane_has native-bindings; then
  echo 'pre-commit: native binding generation, drift, and compiled protocols'
  make --no-print-directory native-binding-consistency-check
fi
if [[ "$hosted_terlan_scope" == complete ]]; then
  run_artifact_budget
fi
if preflight_has release-manifest; then
  echo 'pre-commit: standard-library release manifest'
  # This gate validates source contracts and JavaScript emission. The
  # already-selected compatible compiler is sufficient; rebuilding optimized
  # release tools here made validator-only commits pay the full LTO cost.
  "$terlc" build tests/js/fixtures/JsConstructorTypesTest.terl --target js.browser \
    --out-dir target/git-hooks-js-constructor-types
  TERLAN_RELEASE_MANIFEST_ROOT="$PWD" TERLAN_RELEASE_MANIFEST_TERLC="$terlc" \
    "$terlc" test scripts/self_validation/release_manifest
fi
if preflight_has preparation; then
  echo 'pre-commit: preparation owner Cargo resource controls'
  "$terlc" test scripts/self_validation/release_promotion/src/release_promotion/PreparationEnvironmentTest.terl
fi
if preflight_has hook-policy; then
  bash scripts/git_hooks/hook_policy.sh \
    "$terlc" "$CARGO_TARGET_DIR/validation-results/hook-policy"
  printf '%s\n' \
    scripts/git_hooks/src/git_hooks/Plan.terl \
    scripts/git_hooks/src/git_hooks/PlanTest.terl \
    scripts/ci/src/ci/ChangeClassifier.terl \
    scripts/ci/src/ci/ChangeClassifierTest.terl \
    scripts/ci/src/ci/HostedFormattingContractTest.terl \
    scripts/ci/src/ci/RustFormatting.terl \
    scripts/ci/src/ci/RustFormattingTest.terl \
    scripts/ci/scripts/CheckRustFormatting.terls \
    >> "$prechecked_terlan"
fi
while IFS= read -r lane; do
  echo "pre-commit: $lane"
  case "$lane" in
    native-bindings)
      # Already checked once before release-profile consumers.
      ;;
    proofs)
      if [[ "$workspace_lane_selected" == false ]]; then
        echo 'pre-commit: canonical Rust suite required by proof runtime oracles'
        if run_workspace_suite; then
          workspace_lane_selected=true
        else
          lane_status=$?
          echo 'pre-commit: stopping after canonical Rust suite failure' >&2
          exit "$lane_status"
        fi
      fi
      run_proof_evidence
      run_proof_checks
      ;;
    bootstrap)
      if [[ $(uname -s) == Linux ]]; then
        cargo test --profile dev --locked -p terlan-build-cache --test integration support_bootstrap_make::
        cargo test --profile dev --locked -p terlan-test-orchestrator --test integration hosted_release_make::
        cargo test --profile dev --locked -p terlan-test-orchestrator --test integration publish_preflight::
      else
        echo 'pre-commit: Linux bootstrap integration tests require a Linux host'
      fi
      ;;
    rust-reports)
      # Executed before expensive proof and workspace gates.
      ;;
    summaries)
      # Executed before expensive proof and workspace gates.
      ;;
    shell)
      while IFS= read -r path; do
        if [[ -f "$path" && ( "$path" == *.sh || "$path" == .githooks/* ) ]]; then bash -n "$path"; fi
      done < "$changes"
      ;;
    clippy|cli-integration|core-contracts|phase|commands|commands-emit-js|commands-test|commands-run|commands-vm-artifact|commands-clean|commands-doctor|commands-init|rust-boundary-audit|native-construction|native-reachability|native-ir|runtime|quality|syntax|compiler|workspace|dependencies|native-planning|process-owner|project-manifest|type-fuzz|test-orchestrator)
      echo "pre-commit: duplicate affected Rust lane remained scheduled: $lane" >&2
      exit 1
      ;;
    editor)
      (cd tree-sitter-terlan && npm ci && npm run check && npm run check:cli)
      ;;
    terlan)
      # Executed before expensive proof and workspace gates.
      ;;
    workflow)
      scripts/actionlint.sh -color=false .github/workflows/*.yml
      ;;
    release-contract)
      echo 'pre-commit: release contract escaped early candidate validation' >&2
      exit 1
      ;;
    '') ;;
    *) echo "Unknown pre-commit lane: $lane" >&2; exit 1 ;;
  esac
done < "$plan"

# Revision-scoped project caches are safe only for one admitted compiler input.
# Bound their accumulated disk use through the typed filesystem owner while
# preserving named shared caches and a grace period for concurrent writers.
if [[ -d "$CARGO_TARGET_DIR/terlan-cache" ]]; then
  ensure_native_test_companions
  TERLAN_VALIDATION_CACHE_RETENTION_ROOT="$CARGO_TARGET_DIR/terlan-cache" \
    "$terlc" --cache-dir "$CARGO_TARGET_DIR/validation-cache-retention" \
    test scripts/self_validation/ValidationCacheRetentionTest.terl
fi

if [[ "$workspace_lane_selected" == true ]]; then
  echo 'pre-commit: terminal Cargo artifact retention'
  make --no-print-directory rust-artifact-retention-check
fi
