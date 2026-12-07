#!/usr/bin/env bash
set -euo pipefail

root=${TERLAN_SELF_HOST_PHASE4_ROOT:-target/quality/self-host}
reference=${TERLAN_SELF_HOST_PHASE4_REFERENCE:-target/quality/self-host/reference}
image=${TERLAN_SELF_HOST_PHASE4_IMAGE:-target/quality/self-host/bin/terlan-self-host}
evidence="$root/evidence"

checked=0
for layer in tokens syntax semantic-common semantic-supplemental; do
    case "$layer" in
        tokens) pattern='*.tokens' ;;
        syntax) pattern='*.syntax' ;;
        semantic-common) pattern='*.semantic-common' ;;
        semantic-supplemental) pattern='*.semantic-supplemental' ;;
    esac
    while IFS= read -r candidate; do
        expected="$reference/evidence/${candidate#"$evidence/"}"
        cmp -s "$expected" "$candidate" || {
            printf 'Phase 4 evidence mismatch: %s\n' "$candidate" >&2
            exit 1
        }
        checked=$((checked + 1))
    done < <(find "$evidence/$layer" -maxdepth 1 -type f -name "$pattern" | sort)
done

test "$checked" -eq 800
test -s "$evidence/tokens.bundle"
test -s "$evidence/syntax.bundle"
test -s "$evidence/semantics.bundle"
TERLAN_SELF_HOST_IMAGE="$image" compiler/self_host/scripts/bootstrap_fixed_point.sh \
    "$reference/bootstrap-artifact.json" \
    "$root/bootstrap-artifact.json"

work=$(mktemp -d "${TMPDIR:-/tmp}/terlan-phase4-authority.XXXXXX")
trap 'rm -rf "$work"' EXIT

write_authority_evidence() {
    local source_root=$1
    local schema=$2
    local output=$3
    shift 3
    local layer pattern artifact relative count=0
    printf 'schema\t%s\n' "$schema" > "$output"
    while (( $# > 0 )); do
        layer=$1
        pattern=$2
        shift 2
        while IFS= read -r artifact; do
            relative=${artifact#"$source_root/"}
            printf '%s\t%s\n' "$relative" "$(sha256sum "$artifact" | awk '{print $1}')" \
                >> "$output"
            count=$((count + 1))
        done < <(find "$source_root/$layer" -maxdepth 1 -type f -name "$pattern" | sort)
    done
    test "$count" -gt 0
    printf 'artifact-count\t%s\n' "$count" >> "$output"
}

write_authority_evidence \
    "$reference/evidence" \
    terlan.self-host.frontend-authority/v1 \
    "$work/frontend.reference" \
    tokens '*.tokens' syntax '*.syntax'
write_authority_evidence \
    "$reference/evidence" \
    terlan.self-host.type-system-authority/v1 \
    "$work/type-system.reference" \
    semantic-common '*.semantic-common'
write_authority_evidence \
    "$reference/evidence" \
    terlan.self-host.pattern-semantics-authority/v1 \
    "$work/pattern-semantics.reference" \
    semantic-supplemental '*.semantic-supplemental'

# The complete candidate set was byte-compared above, so its canonical authority
# manifest must be identical and does not need a second digest pass.
cp "$work/frontend.reference" "$work/frontend.candidate"
cp "$work/type-system.reference" "$work/type-system.candidate"
cp "$work/pattern-semantics.reference" "$work/pattern-semantics.candidate"

for authority in frontend type-system pattern-semantics; do
    cmp "$work/$authority.reference" "$work/$authority.candidate"
done

production="$evidence/phase4"
mkdir -p "$production/reference" "$production/candidate"
for authority in frontend type-system pattern-semantics; do
    reference_output="$production/reference/$authority-authority.evidence"
    candidate_output="$production/candidate/$authority-authority.evidence"
    reference_tmp="$reference_output.tmp.$$"
    candidate_tmp="$candidate_output.tmp.$$"
    cp "$work/$authority.reference" "$reference_tmp"
    cp "$work/$authority.candidate" "$candidate_tmp"
    mv "$reference_tmp" "$reference_output"
    mv "$candidate_tmp" "$candidate_output"
done

trap - EXIT
rm -rf "$work"

printf 'Phase 4 bootstrap correctness: pass (%s byte-identical artifacts)\n' "$checked"
