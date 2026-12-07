#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
source "$ROOT/compiler/self_host/scripts/worker_limit.sh"
TERLC=${TERLC:-$ROOT/target/debug/terlc}
IMAGE=${TERLAN_SELF_HOST_IMAGE:-$ROOT/target/quality/self-host/bin/terlan-self-host}
CORPUS="$ROOT/compiler/self_host/corpus/REGRESSION_CORPUS.tsv"
PUBLISH=${TERLAN_SELF_HOST_TOOLING_PARITY_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase7/tooling-parity}
JOBS=$(self_host_worker_limit "${TERLAN_SELF_HOST_TOOLING_JOBS:-${TERLAN_SELF_HOST_JOBS:-4}}")

test -x "$TERLC"
test -x "$IMAGE"
work=$(mktemp -d "$ROOT/target/cache/terlan-self-host/tooling-parity.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/native" "$work/self-host" "$work/shared"
: > "$work/jobs.tsv"
: > "$work/native-lint.diagnostics"
: > "$work/self-host-lint.diagnostics"
: > "$work/native-fixed.corpus"
: > "$work/self-host-fixed.corpus"
: > "$work/native-source.corpus"
: > "$work/self-host-source.corpus"

sources=()
while IFS=$'\t' read -r stage expectation relative; do
    [[ "$stage" == frontend && "$expectation" == accept ]] || continue
    sources+=("$relative")
done < "$CORPUS"
test "${#sources[@]}" -gt 0

run_native_tooling() {
    local source_path=$1
    local identity=$2
    local shared="$work/shared/$identity.terl"
    local native_doc_dir="$work/native/$identity-doc"
    local native_markdown status

    cp "$source_path" "$shared"
    "$TERLC" fmt "$shared" > "$work/native/$identity.formatted.terl"
    mkdir -p "$native_doc_dir"
    "$TERLC" doc "$shared" --format markdown --out-dir "$native_doc_dir"
    native_markdown=$(find "$native_doc_dir" -maxdepth 1 -type f -name '*.md' -print -quit)
    test -n "$native_markdown"
    cp "$native_markdown" "$work/native/$identity.md"

    if "$TERLC" lint "$shared" 2> "$work/native/$identity.lint"; then
        :
    else
        status=$?
        test "$status" -eq 1
    fi
    if "$TERLC" lint --fix "$shared" > /dev/null 2> "$work/native/$identity.fix-lint"; then
        :
    else
        status=$?
        test "$status" -eq 1
    fi
    cp "$shared" "$work/native/$identity.fixed.terl"
    cp "$source_path" "$shared"
}

pids=()
wait_native_batch() {
    local pid
    local status=0
    for pid in "${pids[@]}"; do
        wait "$pid" || status=1
    done
    pids=()
    return "$status"
}

index=0
for relative in "${sources[@]}"; do
    source_path="$ROOT/compiler/self_host/corpus/$relative"
    identity=$(printf '%04d' "$index")
    shared="$work/shared/$identity.terl"
    run_native_tooling "$source_path" "$identity" &
    pids+=("$!")

    printf 'format\t%s\t%s\t%s\t%s\n' \
        "$shared" \
        "$work/self-host/$identity.formatted.terl" \
        "$work/self-host/$identity.format.diagnostics" \
        "$work/self-host/$identity.format.marker" >> "$work/jobs.tsv"
    printf 'lint\t%s\t%s\t%s\n' \
        "$shared" \
        "$work/self-host/$identity.lint" \
        "$work/self-host/$identity.lint.marker" >> "$work/jobs.tsv"
    printf 'lint-fix\t%s\t%s\t%s\n' \
        "$shared" \
        "$work/self-host/$identity.fixed.terl" \
        "$work/self-host/$identity.fix.marker" >> "$work/jobs.tsv"
    printf 'doc\t%s\t%s\t%s\t%s\n' \
        "$shared" \
        "$work/self-host/$identity.md" \
        "$work/self-host/$identity.doc.diagnostics" \
        "$work/self-host/$identity.doc.marker" >> "$work/jobs.tsv"

    index=$((index + 1))
    if [[ "${#pids[@]}" -ge "$JOBS" ]]; then
        wait_native_batch
    fi
done
wait_native_batch

"$IMAGE" tooling-units "$work/jobs.tsv"

index=0
for relative in "${sources[@]}"; do
    identity=$(printf '%04d' "$index")
    test "$(cat "$work/self-host/$identity.format.marker")" = complete
    test ! -s "$work/self-host/$identity.format.diagnostics"
    cmp "$work/native/$identity.formatted.terl" "$work/self-host/$identity.formatted.terl"
    test "$(cat "$work/self-host/$identity.doc.marker")" = complete
    test ! -s "$work/self-host/$identity.doc.diagnostics"
    cmp "$work/native/$identity.md" "$work/self-host/$identity.md"
    test -s "$work/self-host/$identity.lint.marker"
    test "$(cat "$work/self-host/$identity.fix.marker")" = fixed
    cat "$work/native/$identity.lint" >> "$work/native-lint.diagnostics"
    cat "$work/self-host/$identity.lint" >> "$work/self-host-lint.diagnostics"
    {
        printf 'file\t%s\n' "$relative"
        cat "$work/native/$identity.fixed.terl"
    } >> "$work/native-fixed.corpus"
    {
        printf 'file\t%s\n' "$relative"
        cat "$work/self-host/$identity.fixed.terl"
    } >> "$work/self-host-fixed.corpus"
    source_path="$ROOT/compiler/self_host/corpus/$relative"
    digest=$(sha256sum "$source_path" | awk '{print $1}')
    printf '%s\t%s\n' "$relative" "$digest" >> "$work/native-source.corpus"
    printf '%s\t%s\n' "$relative" "$digest" >> "$work/self-host-source.corpus"
    index=$((index + 1))
done

printf 'complete\n' > "$work/bootstrap.marker"
"$IMAGE" lint-parity-unit \
    "$work/native-lint.diagnostics" \
    "$work/self-host-lint.diagnostics" \
    "$work/native-fixed.corpus" \
    "$work/self-host-fixed.corpus" \
    "$work/native-source.corpus" \
    "$work/self-host-source.corpus" \
    "$work/bootstrap.marker" \
    "$work/lint-parity.tsv" \
    "$work/lint-parity.marker"
test "$(cat "$work/lint-parity.marker")" = complete
for field in native_parity diagnostic_order_parity fix_parity corpus_parity bootstrap_compiled; do
    rg -q "^${field}"$'\t''pass$' "$work/lint-parity.tsv"
done
cmp "$work/native-fixed.corpus" "$work/self-host-fixed.corpus"
cmp "$work/native-source.corpus" "$work/self-host-source.corpus"

write_tooling_authority() {
    local side=$1
    local fixed=$2
    local source_corpus=$3
    local output=$4
    local index=0 relative identity
    printf 'schema\tterlan.self-host.tooling-authority/v1\n' > "$output"
    for relative in "${sources[@]}"; do
        identity=$(printf '%04d' "$index")
        printf '%s\t%s\t%s\n' \
            "$relative" \
            "$(sha256sum "$work/$side/$identity.formatted.terl" | awk '{print $1}')" \
            "$(sha256sum "$work/$side/$identity.md" | awk '{print $1}')" \
            >> "$output"
        index=$((index + 1))
    done
    printf 'fixed-corpus\t%s\n' "$(sha256sum "$fixed" | awk '{print $1}')" >> "$output"
    printf 'source-corpus\t%s\n' "$(sha256sum "$source_corpus" | awk '{print $1}')" >> "$output"
    printf 'lint-parity\t%s\n' "$(sha256sum "$work/lint-parity.tsv" | awk '{print $1}')" >> "$output"
}

write_tooling_authority \
    native \
    "$work/native-fixed.corpus" \
    "$work/native-source.corpus" \
    "$work/tooling.reference"
write_tooling_authority \
    self-host \
    "$work/self-host-fixed.corpus" \
    "$work/self-host-source.corpus" \
    "$work/tooling.candidate"
cmp "$work/tooling.reference" "$work/tooling.candidate"

mkdir -p "$(dirname "$PUBLISH")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
cp "$work/lint-parity.tsv" "$evidence/lint-parity.tsv"
{
    printf 'schema\tterlan.self-host.tooling-parity/v1\n'
    printf 'sources\t%s\n' "${#sources[@]}"
    printf 'formatter\tpass\n'
    printf 'lint\tpass\n'
    printf 'documentation\tpass\n'
} > "$evidence/summary.tsv"
printf 'pass\n' > "$evidence/complete.marker"
rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"
trap - EXIT

reference="$ROOT/target/quality/self-host/evidence/phase7/reference/tooling-authority.evidence"
candidate="$ROOT/target/quality/self-host/evidence/phase7/candidate/tooling-authority.evidence"
reference_tmp="$reference.tmp.$$"
candidate_tmp="$candidate.tmp.$$"
mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
cp "$work/tooling.reference" "$reference_tmp"
cp "$work/tooling.candidate" "$candidate_tmp"
mv "$reference_tmp" "$reference"
mv "$candidate_tmp" "$candidate"
rm -rf "$work"
printf 'Phase 7 formatter, lint, and documentation parity: pass (%s sources)\n' "${#sources[@]}"
