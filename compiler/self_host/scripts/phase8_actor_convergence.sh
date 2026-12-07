#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
STAGE1=${TERLAN_SELF_HOST_STAGE1:-$ROOT/target/bootstrap/terlc1}
STAGE2=${TERLAN_SELF_HOST_STAGE2:-$ROOT/target/bootstrap/terlc2}
NATIVE_APP=${TERLAN_SELF_HOST_NATIVE_APP:-$ROOT/target/debug/terlan-self-host-native-app}
DYNAMIC_WITNESS=${TERLAN_SELF_HOST_DYNAMIC_ACTOR_WITNESS:-$ROOT/compiler/self_host/corpus/backend/DynamicActorContinuation.terl}
PUBLISH=${TERLAN_SELF_HOST_ACTOR_BOOTSTRAP_EVIDENCE:-$ROOT/target/quality/self-host/evidence/phase8/actor-bootstrap}

test -x "$STAGE1/bin/terlan-self-host"
test -x "$STAGE2/bin/terlan-self-host"
test -x "$NATIVE_APP"
test -s "$DYNAMIC_WITNESS"
test -s "$STAGE1/package/units.tsv"
test -s "$STAGE2/package/units.tsv"

mkdir -p "$(dirname "$PUBLISH")"
evidence=$(mktemp -d "$PUBLISH.work.XXXXXX")
trap 'rm -rf "$evidence"' EXIT

compile_actor_stage() {
    local stage_name=$1
    local stage_root=$2
    local compiler="$stage_root/bin/terlan-self-host"
    local package="$stage_root/package"
    local output="$evidence/$stage_name"
    local unit source
    local -a native_arguments=()
    local dynamic_resumes=0
    local witness_dynamic_resumes=0

    mkdir -p \
        "$output/profiles" \
        "$output/core" \
        "$output/variants" \
        "$output/actors" \
        "$output/diagnostics" \
        "$output/markers"
    : > "$output/profile-jobs.tsv"
    : > "$output/profiles.manifest"
    : > "$output/dynamic-evidence.manifest"
    : > "$output/actor-jobs.tsv"
    cp "$package/units.tsv" "$output/units.tsv"
    printf 'dynamic_actor_witness\t%s\n' "$DYNAMIC_WITNESS" >> "$output/units.tsv"

    while IFS=$'\t' read -r unit source; do
        [[ -n $unit && -n $source ]] || continue
        printf '%s\t%s\t%s\t%s\n' \
            "$source" \
            "$output/profiles/$unit.json" \
            "$output/diagnostics/$unit.profile.txt" \
            "$output/markers/$unit.profile" \
            >> "$output/profile-jobs.tsv"
        printf '%s\n' "$output/profiles/$unit.json" >> "$output/profiles.manifest"
    done < "$output/units.tsv"

    "$compiler" runtime-profile-units \
        "$package/interfaces.manifest" \
        "$output/profile-jobs.tsv"

    while IFS=$'\t' read -r unit source; do
        [[ -n $unit && -n $source ]] || continue
        test -s "$output/profiles/$unit.json"
        test ! -s "$output/diagnostics/$unit.profile.txt"
        grep -qx complete "$output/markers/$unit.profile"
        printf '%s\t%s\t%s\t%s\t%s\t%s\n' \
            "$source" \
            "$output/core/$unit.json" \
            "$output/variants/$unit.json" \
            "$output/actors/$unit.json" \
            "$output/diagnostics/$unit.actor.txt" \
            "$output/markers/$unit.actor" \
            >> "$output/actor-jobs.tsv"
    done < "$output/units.tsv"

    "$compiler" actor-backend-units \
        "$package/interfaces.manifest" \
        "$output/profiles.manifest" \
        "$output/dynamic-evidence.manifest" \
        "$output/actor-jobs.tsv"

    while IFS=$'\t' read -r unit source; do
        [[ -n $unit && -n $source ]] || continue
        test -s "$output/core/$unit.json"
        test -s "$output/variants/$unit.json"
        test -s "$output/actors/$unit.json"
        test ! -s "$output/diagnostics/$unit.actor.txt"
        grep -qx complete "$output/markers/$unit.actor"
        unit_dynamic_resumes=$(jq '[.suspension_sites[].resumes[] | select(.has_callee_export_id == true)] | length' \
            "$output/actors/$unit.json")
        dynamic_resumes=$((dynamic_resumes + unit_dynamic_resumes))
        if [[ $unit == dynamic_actor_witness ]]; then
            witness_dynamic_resumes=$unit_dynamic_resumes
        fi
        native_arguments+=(
            "$output/core/$unit.json"
            "$output/variants/$unit.json"
            "$output/actors/$unit.json"
        )
    done < "$output/units.tsv"

    "$NATIVE_APP" "$output/application.o" "${native_arguments[@]}"
    test -s "$output/application.o"
    test "$dynamic_resumes" -gt 0
    test "$witness_dynamic_resumes" -gt 0
    printf '%s\n' "$dynamic_resumes" > "$output/dynamic-resume-count"
    printf '%s\n' "$witness_dynamic_resumes" > "$output/witness-dynamic-resume-count"
}

compile_actor_stage stage1 "$STAGE1" &
stage1_pid=$!
compile_actor_stage stage2 "$STAGE2" &
stage2_pid=$!
stage_status=0
wait "$stage1_pid" || stage_status=1
wait "$stage2_pid" || stage_status=1
test "$stage_status" -eq 0

cmp "$evidence/stage1/units.tsv" "$evidence/stage2/units.tsv"
while IFS=$'\t' read -r unit source; do
    [[ -n $unit && -n $source ]] || continue
    cmp "$evidence/stage1/profiles/$unit.json" "$evidence/stage2/profiles/$unit.json"
    cmp "$evidence/stage1/core/$unit.json" "$evidence/stage2/core/$unit.json"
    cmp "$evidence/stage1/variants/$unit.json" "$evidence/stage2/variants/$unit.json"
    cmp "$evidence/stage1/actors/$unit.json" "$evidence/stage2/actors/$unit.json"
    cmp "$evidence/stage1/diagnostics/$unit.profile.txt" "$evidence/stage2/diagnostics/$unit.profile.txt"
    cmp "$evidence/stage1/diagnostics/$unit.actor.txt" "$evidence/stage2/diagnostics/$unit.actor.txt"
done < "$evidence/stage1/units.tsv"
cmp "$evidence/stage1/application.o" "$evidence/stage2/application.o"

write_production_evidence() {
    local stage=$1
    local root="$evidence/$stage"
    local output="$evidence/production/$stage"
    local unit source application_digest
    local -A profile_digests=()
    local -A core_digests=()
    local -A variant_digests=()
    local -A actor_digests=()
    mkdir -p "$output"

    while IFS=$'\t' read -r unit source; do
        [[ -n $unit && -n $source ]] || continue
        profile_digests[$unit]=$(sha256sum "$root/profiles/$unit.json" | awk '{print $1}')
        core_digests[$unit]=$(sha256sum "$root/core/$unit.json" | awk '{print $1}')
        variant_digests[$unit]=$(sha256sum "$root/variants/$unit.json" | awk '{print $1}')
        actor_digests[$unit]=$(sha256sum "$root/actors/$unit.json" | awk '{print $1}')
    done < "$root/units.tsv"
    application_digest=$(sha256sum "$root/application.o" | awk '{print $1}')

    {
        printf 'schema\tterlan.self-host.actor-ir-authority/v1\n'
        while IFS=$'\t' read -r unit source; do
            [[ -n $unit && -n $source ]] || continue
            printf '%s\t%s\n' "$unit" "${actor_digests[$unit]}"
        done < "$root/units.tsv"
    } > "$output/actor-ir-authority.evidence"

    {
        printf 'schema\tterlan.self-host.actor-backend-complete/v1\n'
        while IFS=$'\t' read -r unit source; do
            [[ -n $unit && -n $source ]] || continue
            printf '%s\t%s\t%s\t%s\n' \
                "$unit" \
                "${core_digests[$unit]}" \
                "${variant_digests[$unit]}" \
                "${actor_digests[$unit]}"
        done < "$root/units.tsv"
        printf 'application-object\t%s\n' "$application_digest"
    } > "$output/actor-backend-complete.evidence"

    {
        printf 'schema\tterlan.self-host.actor-profile-catalog-authority/v1\n'
        while IFS=$'\t' read -r unit source; do
            [[ -n $unit && -n $source ]] || continue
            printf '%s\t%s\n' "$unit" "${profile_digests[$unit]}"
        done < "$root/units.tsv"
    } > "$output/actor-profile-catalog-authority.evidence"

    {
        printf 'schema\tterlan.self-host.actor-profile-projection/v1\n'
        while IFS=$'\t' read -r unit source; do
            [[ -n $unit && -n $source ]] || continue
            printf '%s\t%s\t%s\n' \
                "$unit" \
                "${profile_digests[$unit]}" \
                "${actor_digests[$unit]}"
        done < "$root/units.tsv"
    } > "$output/actor-profile-projection-converged.evidence"

    {
        printf 'schema\tterlan.self-host.actor-bootstrap-converged/v1\n'
        while IFS=$'\t' read -r unit source; do
            [[ -n $unit && -n $source ]] || continue
            printf '%s\t%s\t%s\t%s\t%s\n' \
                "$unit" \
                "${profile_digests[$unit]}" \
                "${core_digests[$unit]}" \
                "${variant_digests[$unit]}" \
                "${actor_digests[$unit]}"
        done < "$root/units.tsv"
        printf 'application-object\t%s\n' "$application_digest"
    } > "$output/actor-bootstrap-converged.evidence"

    {
        printf 'schema\tterlan.self-host.actor-native-object/v1\n'
        printf 'application-object\t%s\n' "$application_digest"
    } > "$output/actor-native-object.evidence"

    {
        printf 'schema\tterlan.self-host.actor-tooling-authority/v1\n'
        while IFS=$'\t' read -r unit source; do
            [[ -n $unit && -n $source ]] || continue
            printf '%s\tprofile=%s\tactor=%s\n' \
                "$unit" \
                "$(tr -d '\n' < "$root/markers/$unit.profile")" \
                "$(tr -d '\n' < "$root/markers/$unit.actor")"
        done < "$root/units.tsv"
    } > "$output/actor-tooling-authority.evidence"

    {
        printf 'schema\tterlan.self-host.dynamic-call-target-authority/v2\n'
        printf 'policy\tfinite-module-wide-targets-required\n'
        printf 'dynamic-resumes\t%s\n' "$(cat "$root/dynamic-resume-count")"
        printf 'witness-dynamic-resumes\t%s\n' "$(cat "$root/witness-dynamic-resume-count")"
        while IFS=$'\t' read -r unit source; do
            [[ -n $unit && -n $source ]] || continue
            printf '%s\t%s\n' "$unit" "${actor_digests[$unit]}"
        done < "$root/units.tsv"
        printf 'admitted-application-object\t%s\n' "$application_digest"
    } > "$output/dynamic-call-target-authority.evidence"
}

write_production_evidence stage1
write_production_evidence stage2
for name in \
    actor-ir-authority \
    actor-backend-complete \
    actor-profile-catalog-authority \
    actor-profile-projection-converged \
    actor-bootstrap-converged \
    actor-native-object \
    actor-tooling-authority \
    dynamic-call-target-authority; do
    cmp \
        "$evidence/production/stage1/$name.evidence" \
        "$evidence/production/stage2/$name.evidence"
done

stage1_identity=$(sha256sum "$evidence/stage1/application.o" | awk '{print $1}')
stage2_identity=$(sha256sum "$evidence/stage2/application.o" | awk '{print $1}')
printf '%s\n' "$stage1_identity" > "$evidence/stage1-actor.identity"
printf '%s\n' "$stage2_identity" > "$evidence/stage2-actor.identity"
{
    printf 'schema\tterlan.self-host.actor-bootstrap/v2\n'
    printf 'stage1-actor-sha256\t%s\n' "$stage1_identity"
    printf 'stage2-actor-sha256\t%s\n' "$stage2_identity"
    printf 'profile-catalogs\tpass\n'
    printf 'actor-core-ir\tpass\n'
    printf 'variant-ir\tpass\n'
    printf 'actor-ir\tpass\n'
    printf 'dynamic-call-resumes\t%s\n' "$(cat "$evidence/stage1/dynamic-resume-count")"
    printf 'witness-dynamic-call-resumes\t%s\n' "$(cat "$evidence/stage1/witness-dynamic-resume-count")"
    printf 'native-object\tpass\n'
} > "$evidence/summary.tsv"
printf 'fixed-point\n' > "$evidence/convergence.marker"
printf 'pass\n' > "$evidence/native-object.marker"
printf 'pass\n' > "$evidence/profile-catalog.marker"
printf 'fixed-point\n' > "$evidence/profile-fixed-point.marker"
printf 'pass\n' > "$evidence/complete.marker"

rm -rf "$PUBLISH"
mv "$evidence" "$PUBLISH"
trap - EXIT
source "$ROOT/compiler/self_host/scripts/phase8_actor_publish.sh"

publish_authority_pair phase8 actor-ir-authority
publish_authority_pair phase8 actor-backend-complete
publish_authority_pair phase8 actor-profile-catalog-authority
publish_authority_pair phase8 actor-profile-projection-converged
publish_authority_pair phase8 actor-bootstrap-converged
publish_authority_pair phase8 actor-native-object
publish_authority_pair phase7 actor-tooling-authority
publish_authority_pair phase8 dynamic-call-target-authority

publish_actor_identity_artifact stage1
publish_actor_identity_artifact stage2
printf 'Self-host actor bootstrap converges: %s\n' "$stage2_identity"
