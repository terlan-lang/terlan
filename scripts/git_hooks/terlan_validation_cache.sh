#!/usr/bin/env bash
# Cache project-scoped Terlan validation without rewriting the working tree.

hash_stream() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum | awk '{ print $1 }'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 | awk '{ print $1 }'
  else
    echo 'Terlan validation receipts require sha256sum or shasum' >&2
    return 1
  fi
}

dependency_input_roots() {
  local root=$1 manifest="$1/terlan.toml" dependency resolved
  if [[ -f "$manifest" ]]; then
    while IFS= read -r dependency; do
      resolved=$(cd "$root" && cd "$dependency" 2>/dev/null && pwd -P) || continue
      case "$resolved/" in
        "$PWD"/*) printf '%s\n' "${resolved#"$PWD"/}" ;;
      esac
    done < <(sed -n 's/.*path[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$manifest")
  fi
}

production_input_blobs() {
  local root=$1
  git ls-files -s -z -- "$root" \
    ":(exclude,glob)$root/**/*Test.terl" \
    ":(exclude,glob)$root/**/tests/**"
  if [[ $root == std ]]; then
    git ls-files -s -z -- std/test/Test.terl
  fi
}

unit_input_blobs() {
  local root=$1 dependency
  git ls-files -s -z -- "$root"
  if [[ $root != . && $root != std ]]; then
    production_input_blobs std
  fi
  while IFS= read -r dependency; do
    [[ $dependency == "$root" ]] || production_input_blobs "$dependency"
  done < <(dependency_input_roots "$root")
}

unit_key() {
  local kind=$1 root=$2; shift 2
  {
    printf '%s\n' "$receipt_schema" "$kind" "$root" "$compiler_identity"
    printf 'argument:%s\n' "$@"
    unit_input_blobs "$root" | sort -zu
  } | hash_stream
}

run_cached_unit() {
  local kind=$1 root=$2 runner=$3; shift 3
  local key receipt temporary unit_cache= unit_cache_key
  if [[ -z "$receipt_dir" ]]; then
    "$runner" "$root" "$@"
    return
  fi
  test ! -L "$receipt_dir"
  mkdir -p "$receipt_dir"
  key=$(unit_key "$kind" "$root" "$runner" "$@")
  if [[ -n "$terlan_cache_dir" ]]; then
    unit_cache_key="$(printf '%s\n' terlan-project-cache-v1 "$compiler_identity" "$root" | hash_stream)"
    unit_cache="$terlan_cache_dir/$unit_cache_key"
  fi
  receipt="$receipt_dir/$key.passed"
  if [[ ${TERLAN_TEST_FORCE_RERUN:-0} != 1 \
    && -f "$receipt" \
    && $(wc -l < "$receipt") == 2 \
    && $(sed -n '1p' "$receipt") == "$receipt_schema" \
    && $(sed -n '2p' "$receipt") == "$key" ]]; then
    echo "pre-commit: reuse $kind validation for $root ($key)"
    return 0
  fi
  TERLAN_ACTIVE_UNIT_CACHE_DIR="$unit_cache" "$runner" "$root" "$@"
  temporary=$(mktemp "$receipt_dir/.terlan-validation.XXXXXX")
  printf '%s\n%s\n' "$receipt_schema" "$key" > "$temporary"
  mv "$temporary" "$receipt"
}
