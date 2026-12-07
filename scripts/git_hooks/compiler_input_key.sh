#!/usr/bin/env bash
set -euo pipefail

root=${1:-$PWD}
cd "$root"

compiler_package_roots() {
  if [[ ! -f Cargo.toml ]]; then
    if [[ -d scripts ]]; then printf 'scripts\n'; else printf '.\n'; fi
    return
  fi
  cargo metadata --locked --no-deps --format-version 1 \
    | jq -r '
      . as $metadata
      | ($metadata.packages[] | select(.name == "terlan") | .name) as $root
      | def expand:
          . as $names
          | [
              $names[],
              ($metadata.packages[]
                | select(
                    .source == null
                    and (.name as $name | $names | index($name))
                  )
                | .dependencies[]
                | select(.path != null)
                | .name)
            ]
          | unique;
        [$root]
      | until((expand) == .; expand)
      | . as $names
      | $metadata.packages[]
      | select(.source == null and (.name as $name | $names | index($name)))
      | .manifest_path
    ' \
    | while IFS= read -r manifest; do
        realpath --relative-to="$PWD" "$(dirname "$manifest")"
      done \
    | LC_ALL=C sort -u
}

compiler_source_is_test_only() {
  local path=$1
  case "/$path/" in
    */tests/*|*/*_test/*|*/*_tests/*) return 0 ;;
  esac
  case "$path" in
    *_test.rs|*_test_support.rs|*_test_fixture.rs) return 0 ;;
  esac
  return 1
}

compiler_source_is_terlan_language_input() {
  case "$1" in
    *.terl|*.terli|*.terls|*.typi|*.typi.deps) return 0 ;;
  esac
  return 1
}

{
  printf '%s\n' terlan-staged-compiler-input-v6
  git ls-files -s -z -- \
    Cargo.toml Cargo.lock rust-toolchain.toml .cargo
  while IFS= read -r package_root; do
    while IFS= read -r -d '' entry; do
      path=${entry#*$'\t'}
      if ! compiler_source_is_test_only "$path" \
        && ! compiler_source_is_terlan_language_input "$path"; then
        printf '%s\0' "$entry"
      fi
    done < <(git ls-files -s -z -- "$package_root" \
      ':(exclude)crates/terlan/src/compiler/syntax/terlan_lalrpop.lalrpop')
  done < <(compiler_package_roots)
  embedded_interfaces=crates/terlan/src/formal_pipeline/embedded_interfaces.rs
  if [[ -f "$embedded_interfaces" ]]; then
    sed -nE 's/^[[:space:]]*(embedded|namespace)!\("([^"]+)"\),?$/\2/p' \
      "$embedded_interfaces" \
      | while IFS= read -r module; do
          git ls-files -s -z -- "std/summaries/$module.typi"
        done
  fi
  if [[ -f crates/terlan/src/compiler/syntax/terlan_lalrpop.lalrpop ]]; then
    printf 'normalized-lalrpop:'
    sed '/^\/\/ canonical-ebnf-sha256: /d' \
      crates/terlan/src/compiler/syntax/terlan_lalrpop.lalrpop | git hash-object --stdin
  fi
} | git hash-object --stdin
