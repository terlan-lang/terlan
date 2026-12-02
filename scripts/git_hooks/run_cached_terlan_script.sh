#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 8 || ${8:-} != -- ]]; then
  echo 'usage: run_cached_terlan_script.sh <terlc> <runner> <source> <artifact> <out-dir> <cache-dir> <source-identity> -- [arguments...]' >&2
  exit 2
fi

compiler=$1
runner=$2
source=$3
artifact=$4
out_dir=$5
cache_dir=$6
source_identity=$7
shift 7
shift

receipt="$cache_dir/script-image.receipt"
mkdir -p "$out_dir" "$cache_dir"

identity=$(
  {
    printf '%s\n' "$source_identity"
    sha256sum "$compiler" "$runner"
  } | sha256sum | awk '{print $1}'
)

if [[ -f "$artifact" && -f "$receipt" ]] \
  && [[ $(<"$receipt") == "$identity" ]]; then
  echo "pre-commit: reuse compiled Terlan script $artifact"
  exec "$runner" run "$artifact" --script-eval -- "$@"
fi

"$compiler" run "$source" \
  --out-dir "$out_dir" \
  --cache-dir "$cache_dir" \
  -- "$@"

temporary=$(mktemp "$cache_dir/.script-image.receipt.XXXXXX")
printf '%s\n' "$identity" > "$temporary"
mv "$temporary" "$receipt"
