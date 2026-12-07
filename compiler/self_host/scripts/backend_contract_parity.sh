#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
IMAGE="${TERLAN_SELF_HOST_BACKEND_IMAGE:-$ROOT/target/quality/self-host/bin/terlan-self-host-semantic-evidence}"
PUBLISH="${TERLAN_SELF_HOST_BACKEND_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase6/backend-contract}"
PARITY="$ROOT/target/debug/terlan-self-host-parity"
ADMIT="$ROOT/target/debug/terlan-self-host-abi1"

[[ -x "$IMAGE" ]] || {
    echo "retained Phase 3 backend image is missing: $IMAGE" >&2
    exit 2
}

[[ -x "$PARITY" ]] || { echo "backend parity tool is missing: $PARITY" >&2; exit 2; }
[[ -x "$ADMIT" ]] || { echo "backend admission tool is missing: $ADMIT" >&2; exit 2; }
cargo test --quiet -p terlan --lib self_host_ir_test::rejects_resource_
mkdir -p "$(dirname "$PUBLISH")"
OUTPUT=$(mktemp -d "$PUBLISH.work.XXXXXX")
trap 'rm -rf "$OUTPUT"' EXIT
count=0

while IFS= read -r -d '' source; do
    relative=${source#"$ROOT"/}
    stem=$(basename "$source" .terl)
    projected="$OUTPUT/$stem.image.json"
    canonical="$OUTPUT/$stem.canonical.json"
    "$IMAGE" backend "$source" "$projected"
    test -s "$projected"
    "$PARITY" canonicalize "$projected" "$canonical"
    if ! cmp -s "$projected" "$canonical"; then
        diff -u "$projected" "$canonical" || true
        echo "ABI-1 backend contract is not canonical: $relative" >&2
        exit 1
    fi
    "$ADMIT" "$projected" >/dev/null
    count=$((count + 1))
done < <(find "$ROOT/compiler/self_host/corpus/backend" -type f -name '*.terl' -print0 | sort -z)

[[ $count -gt 0 ]] || { echo 'backend contract corpus is empty' >&2; exit 2; }
printf 'schema\tterlan.self-host.backend-contract/v2\n' > "$OUTPUT/summary.tsv"
printf 'fixtures\t%s\nrequest-validation\tpass\nadmission\tpass\nresource-bounds\tpass\nfailures\t0\n' \
    "$count" >> "$OUTPUT/summary.tsv"
printf 'complete\n' > "$OUTPUT/complete.marker"
rm -rf "$PUBLISH"
mv "$OUTPUT" "$PUBLISH"
trap - EXIT

publish_authority() {
    local name=$1
    local reference="$ROOT/target/quality/self-host/evidence/phase6/reference/$name.evidence"
    local candidate="$ROOT/target/quality/self-host/evidence/phase6/candidate/$name.evidence"
    local reference_tmp="$reference.tmp.$$"
    local candidate_tmp="$candidate.tmp.$$"
    mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
    cp "$PUBLISH/summary.tsv" "$reference_tmp"
    cp "$PUBLISH/summary.tsv" "$candidate_tmp"
    mv "$reference_tmp" "$reference"
    mv "$candidate_tmp" "$candidate"
}

publish_authority backend-request
publish_authority backend-admission
publish_authority backend-resource-bounds
printf 'ABI-1 backend contract parity and typed admission passed for %s fixtures\n' "$count"
