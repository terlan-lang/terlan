#!/usr/bin/env bash

source_digest() {
    sha256sum "$1" | awk '{ print $1 }'
}

semantic_interface_digest() {
    awk -F '\t' 'BEGIN { OFS = "\t" }
        $1 == "symbol" { $10 = "_"; $11 = "_" }
        { print }
    ' "$1" | sha256sum | awk '{ print $1 }'
}

cache_key() {
    printf '%s' "$*" | sha256sum | awk '{ print $1 }'
}

publish_cache_file() {
    local source=$1 destination=$2 temporary
    mkdir -p "$(dirname "$destination")"
    temporary="$destination.tmp.$$"
    cp --reflink=auto "$source" "$temporary"
    mv -f "$temporary" "$destination"
}

prepare_stage_manifests() {
    awk 'NF { count += 1; printf "%06d\t%s\n", count, $0 }' "$SOURCES" > "$UNITS_TEMP"
    if [[ ! -f "$OUTPUT/units.tsv" ]] || ! cmp -s "$UNITS_TEMP" "$OUTPUT/units.tsv"; then
        mv "$UNITS_TEMP" "$OUTPUT/units.tsv"
    else
        rm -f "$UNITS_TEMP"
    fi
    awk -F '\t' -v root="$OUTPUT" '{ print root "/interfaces/" $1 ".interface" }' \
        "$OUTPUT/units.tsv" > "$INTERFACES_TEMP"
    if [[ ! -f "$OUTPUT/interfaces.manifest" ]] || ! cmp -s "$INTERFACES_TEMP" "$OUTPUT/interfaces.manifest"; then
        mv "$INTERFACES_TEMP" "$OUTPUT/interfaces.manifest"
    else
        rm -f "$INTERFACES_TEMP"
    fi
    awk -F '\t' -v root="$OUTPUT" '{ print root "/modules/" $1 ".abi1.json" }' \
        "$OUTPUT/units.tsv" > "$ARTIFACTS_TEMP"
    if [[ ! -f "$OUTPUT/artifacts.manifest" ]] || ! cmp -s "$ARTIFACTS_TEMP" "$OUTPUT/artifacts.manifest"; then
        mv "$ARTIFACTS_TEMP" "$OUTPUT/artifacts.manifest"
    else
        rm -f "$ARTIFACTS_TEMP"
    fi
}

dependency_digest() {
    local source=$1 spec base selectors selector candidate
    {
        while IFS= read -r spec; do
            if [[ "$spec" == *.\{*\}* ]]; then
                base=${spec%%.\{*}
                selectors=${spec#*.\{}
                selectors=${selectors%%\}*}
                if [[ -n "${INTERFACE_DIGEST_BY_MODULE[$base]:-}" ]]; then
                    printf '%s\t%s\n' "$base" "${INTERFACE_DIGEST_BY_MODULE[$base]}"
                    continue
                fi
                IFS=',' read -ra selected <<< "$selectors"
                for selector in "${selected[@]}"; do
                    selector=${selector//[[:space:]]/}
                    candidate="$base.$selector"
                    printf '%s\t%s\n' "$candidate" "${INTERFACE_DIGEST_BY_MODULE[$candidate]:-external}"
                done
                continue
            fi
            base=${spec%% as *}
            printf '%s\t%s\n' "$base" "${INTERFACE_DIGEST_BY_MODULE[$base]:-external}"
        done < <(awk '
            /^[[:space:]]*import[[:space:]]/ {
                line = $0
                sub(/^[[:space:]]*import[[:space:]]+(type[[:space:]]+)?/, "", line)
                sub(/[[:space:]]*\.[[:space:]]*$/, "", line)
                print line
            }
        ' "$source")
    } | LC_ALL=C sort -u | sha256sum | awk '{ print $1 }'
}

backend_key() {
    local source=$1
    cache_key "abi1-v3:$CACHE_AUTHORITY:$(dependency_digest "$source"):$(source_digest "$source")"
}

artifact_is_current() {
    local artifact=$1 source=$2 built spec base selectors selector candidate dependency_mtime
    built=$(stat -c %Y "$artifact")
    (( $(stat -c %Y "$source") <= built )) || return 1
    while IFS= read -r spec; do
        if [[ "$spec" == *.\{*\}* ]]; then
            base=${spec%%.\{*}
            selectors=${spec#*.\{}
            selectors=${selectors%%\}*}
            if [[ -n "${INTERFACE_MTIME_BY_MODULE[$base]:-}" ]]; then
                (( ${INTERFACE_MTIME_BY_MODULE[$base]} <= built )) || return 1
                continue
            fi
            IFS=',' read -ra selected <<< "$selectors"
            for selector in "${selected[@]}"; do
                selector=${selector//[[:space:]]/}
                candidate="$base.$selector"
                dependency_mtime=${INTERFACE_MTIME_BY_MODULE[$candidate]:-0}
                (( dependency_mtime <= built )) || return 1
            done
            continue
        fi
        base=${spec%% as *}
        dependency_mtime=${INTERFACE_MTIME_BY_MODULE[$base]:-0}
        (( dependency_mtime <= built )) || return 1
    done < <(awk '
        /^[[:space:]]*import[[:space:]]/ {
            line = $0
            sub(/^[[:space:]]*import[[:space:]]+(type[[:space:]]+)?/, "", line)
            sub(/[[:space:]]*\.[[:space:]]*$/, "", line)
            print line
        }
    ' "$source")
}

run_backend_arguments() {
    local arguments=$1 jobs=$2 batch_units=$3 parallelism=$4 driver=$5
    [[ -s "$arguments" ]] || return 0
    xargs -r -P "$parallelism" -d '\n' -n "$((batch_units * 4))" \
        bash -c '
            image=$1
            interfaces=$2
            shift 2
            arguments=("$@")
            command=()
            for ((index = 0; index < ${#arguments[@]}; index += 4)); do
                command+=("${arguments[index + 1]}" "${arguments[index + 2]}" "${arguments[index + 3]}")
            done
            "$image" backend-units "$interfaces" "${command[@]}" || exit 255
            for ((index = 0; index < ${#arguments[@]}; index += 4)); do
                [[ -s ${arguments[index + 2]} && ! -s ${arguments[index + 3]} ]] || exit 255
            done
        ' _ "$IMAGE" "$OUTPUT/interfaces.manifest" < "$arguments"
}

publish_ready_artifacts() {
    while IFS=$'\t' read -r unit source; do
        artifact="$OUTPUT/modules/$unit.abi1.json"
        diagnostics="$OUTPUT/diagnostics/$unit.txt"
        if [[ -s "$artifact" && ! -s "$diagnostics" ]]; then
            key=$(backend_key "$source")
            printf '%s\n' "$key" > "$artifact.cache-key"
            cache_artifact="$CACHE/modules/$key.abi1.json"
            [[ -s "$cache_artifact" ]] || publish_cache_file "$artifact" "$cache_artifact"
        fi
    done < "$OUTPUT/units.tsv"
}

monitor_backend_cache() {
    local live pid
    while true; do
        publish_ready_artifacts
        live=0
        for pid in "${backend_pids[@]}"; do
            kill -0 "$pid" 2>/dev/null && live=1
        done
        (( live == 1 )) || break
        sleep 5
    done
}
