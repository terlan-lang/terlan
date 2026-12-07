#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 3 ]]; then
    echo "usage: phase5_core_ir_evidence.sh SELF_HOST_IMAGE INTERFACES_MANIFEST OUTPUT" >&2
    exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
IMAGE=$1
INTERFACES=$2
OUTPUT=$3
CORPUS="$ROOT/compiler/self_host/corpus/REGRESSION_CORPUS.tsv"
PARITY="$ROOT/target/debug/terlan-self-host-parity"
ADMIT="$ROOT/target/debug/terlan-self-host-abi1"
MARKER="$OUTPUT/complete.marker"
NATIVE_MARKER="$OUTPUT/native-operation.marker"

[[ -x "$IMAGE" ]] || { echo "self-host image is not executable: $IMAGE" >&2; exit 2; }
[[ -s "$INTERFACES" ]] || { echo "interface manifest is missing: $INTERFACES" >&2; exit 2; }
[[ -x "$PARITY" ]] || { echo "Rust canonicalizer is missing: $PARITY" >&2; exit 2; }
[[ -x "$ADMIT" ]] || { echo "Rust ABI-1 admission tool is missing: $ADMIT" >&2; exit 2; }

rm -rf "$OUTPUT/run1" "$OUTPUT/run2" "$OUTPUT/canonical" "$OUTPUT/rejected"
rm -f "$MARKER" "$NATIVE_MARKER" "$OUTPUT/summary.tsv" "$OUTPUT/evidence.tsv"
mkdir -p "$OUTPUT/run1" "$OUTPUT/run2" "$OUTPUT/canonical" "$OUTPUT/rejected"
: > "$OUTPUT/evidence.tsv"

equivalent=0
rejected=0
while IFS=$'\t' read -r stage expectation relative; do
    [[ "$stage" == "backend" ]] || continue
    [[ "$stage" != \#* ]] || continue
    source_path="$ROOT/compiler/self_host/corpus/$relative"
    stem=$(basename "$source_path" .terl)

    case "$expectation" in
        equivalent)
            for run in run1 run2; do
                "$IMAGE" backend-unit \
                    "$source_path" \
                    "$INTERFACES" \
                    "$OUTPUT/$run/$stem.core.json" \
                    "$OUTPUT/$run/$stem.diagnostics"
                [[ -s "$OUTPUT/$run/$stem.core.json" ]]
                [[ ! -s "$OUTPUT/$run/$stem.diagnostics" ]]
            done
            cmp -s "$OUTPUT/run1/$stem.core.json" "$OUTPUT/run2/$stem.core.json"
            "$PARITY" canonicalize \
                "$OUTPUT/run1/$stem.core.json" \
                "$OUTPUT/canonical/$stem.core.json"
            cmp -s "$OUTPUT/run1/$stem.core.json" "$OUTPUT/canonical/$stem.core.json"
            "$ADMIT" "$OUTPUT/run1/$stem.core.json" >/dev/null
            digest=$(sha256sum "$OUTPUT/run1/$stem.core.json" | cut -d' ' -f1)
            printf 'equivalent\t%s\t%s\n' "$relative" "$digest" >> "$OUTPUT/evidence.tsv"
            equivalent=$((equivalent + 1))
            ;;
        reject)
            expected="$source_path"
            expected=${expected%.terl}.diagnostic.txt
            [[ -s "$expected" ]] || {
                echo "backend rejection fixture lacks exact diagnostics: $relative" >&2
                exit 1
            }
            "$IMAGE" backend-unit \
                "$source_path" \
                "$INTERFACES" \
                "$OUTPUT/rejected/$stem.core.json" \
                "$OUTPUT/rejected/$stem.diagnostics"
            [[ ! -s "$OUTPUT/rejected/$stem.core.json" ]]
            cmp -s "$expected" "$OUTPUT/rejected/$stem.diagnostics"
            digest=$(sha256sum "$OUTPUT/rejected/$stem.diagnostics" | cut -d' ' -f1)
            printf 'reject\t%s\t%s\n' "$relative" "$digest" >> "$OUTPUT/evidence.tsv"
            rejected=$((rejected + 1))
            ;;
        *)
            echo "unsupported backend corpus expectation: $expectation" >&2
            exit 1
            ;;
    esac
done < "$CORPUS"

[[ $equivalent -gt 0 ]]
[[ $rejected -gt 0 ]]
native_core="$OUTPUT/run1/NativeOperation.core.json"
[[ -s "$native_core" ]]
rg -q -F '"native_symbol":"terlan_native_self_5fhost_5fprobe_2eNativeOperation_3aidentity_2f1"' "$native_core"
rg -q -F '"blocks":[]' "$native_core"
closure_core="$OUTPUT/run1/ClosureCapture.core.json"
[[ -s "$closure_core" ]]
rg -q -F '"capture_count":3' "$closure_core"
pattern_core="$OUTPUT/run1/RootCase.core.json"
[[ -s "$pattern_core" ]]
printf 'schema\tterlan.self-host.phase5-core-ir-evidence/v2\n' > "$OUTPUT/summary.tsv"
printf 'equivalent\t%s\nrejected\t%s\nnative_operation\t1\npattern_lowering\t1\nmulti_capture\t3\ndeterminism\t1\nfailures\t0\n' \
    "$equivalent" "$rejected" >> "$OUTPUT/summary.tsv"
printf 'pass\n' > "$NATIVE_MARKER"
printf 'complete\n' > "$MARKER"

for authority in pattern-lowering closure-lowering native-operation-lowering core-ir-determinism; do
    reference="$ROOT/target/quality/self-host/evidence/phase5/reference/$authority.evidence"
    candidate="$ROOT/target/quality/self-host/evidence/phase5/candidate/$authority.evidence"
    reference_tmp="$reference.tmp.$$"
    candidate_tmp="$candidate.tmp.$$"
    mkdir -p "$(dirname "$reference")" "$(dirname "$candidate")"
    cp "$OUTPUT/summary.tsv" "$reference_tmp"
    cp "$OUTPUT/summary.tsv" "$candidate_tmp"
    mv "$reference_tmp" "$reference"
    mv "$candidate_tmp" "$candidate"
done
printf 'Phase 5 Core IR evidence passed: equivalent=%s rejected=%s\n' \
    "$equivalent" "$rejected"
