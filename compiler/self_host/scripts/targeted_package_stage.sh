#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 4 ]]; then
    echo "usage: targeted_package_stage.sh SELF_HOST_IMAGE SOURCES_MANIFEST OUTPUT_DIRECTORY SOURCE..." >&2
    exit 2
fi

IMAGE=$1
SOURCES=$2
OUTPUT=$3
shift 3
TARGETS=("$@")
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"

rm -f "$OUTPUT/complete.marker"

declare -A MODULE_INTERFACE=()
declare -A MODULE_UNIT=()
declare -A MODULE_SOURCE=()
declare -A SOURCE_UNIT=()
declare -A SOURCE_MODULE=()
while IFS=$'\t' read -r unit source; do
    module=$(awk '
        /^[[:space:]]*module[[:space:]]+/ {
            value=$0
            sub(/^[[:space:]]*module[[:space:]]+/, "", value)
            sub(/[.][[:space:]]*$/, "", value)
            print value
            exit
        }
    ' "$source")
    [[ -n "$module" ]] || continue
    MODULE_INTERFACE["$module"]="$OUTPUT/interfaces/$unit.interface"
    MODULE_UNIT["$module"]=$unit
    MODULE_SOURCE["$module"]=$source
    SOURCE_UNIT["$source"]=$unit
    SOURCE_MODULE["$source"]=$module
done < "$OUTPUT/units.tsv"

import_declarations() {
    awk '
        function trim(value) {
            sub(/^[[:space:]]+/, "", value)
            sub(/[[:space:]]+$/, "", value)
            return value
        }
        {
            line = trim($0)
            if (!collecting && line ~ /^import[[:space:]]/) {
                collecting = 1
                declaration = line
            } else if (collecting) {
                declaration = declaration " " line
            }
            if (collecting && line ~ /[.][[:space:]]*$/) {
                print declaration
                collecting = 0
                declaration = ""
            }
        }
    ' "$1"
}

declare -A SELECTED_MODULES=()
declare -a SELECTED_QUEUE=()
select_module() {
    local module=$1
    if [[ -n ${MODULE_INTERFACE[$module]+present} && -z ${SELECTED_MODULES[$module]+present} ]]; then
        SELECTED_MODULES["$module"]=1
        SELECTED_QUEUE+=("$module")
    fi
    return 0
}

select_import() {
    local declaration=$1 body parent items item candidate
    body=${declaration#import }
    body=${body#type }
    body=${body%.}
    body=${body%% as *}
    if [[ $body == *'.{'* ]]; then
        parent=${body%%.\{*}
        if [[ -n ${MODULE_INTERFACE[$parent]+present} ]]; then
            select_module "$parent"
        else
            items=${body#*.\{}
            items=${items%\}}
            while IFS= read -r item; do
                item=${item//[[:space:]]/}
                [[ -n $item ]] && select_module "$parent.$item"
            done < <(printf '%s\n' "${items//,/$'\n'}")
        fi
    else
        candidate=$body
        while [[ -n $candidate && -z ${MODULE_INTERFACE[$candidate]+present} ]]; do
            [[ $candidate == *.* ]] || break
            candidate=${candidate%.*}
        done
        select_module "$candidate"
    fi
}

select_reference() {
    local reference=$1 candidate=$1
    while [[ -n $candidate && -z ${MODULE_INTERFACE[$candidate]+present} ]]; do
        [[ $candidate == *.* ]] || break
        candidate=${candidate%.*}
    done
    select_module "$candidate"
}

semantic_interface_digest() {
    awk -F '\t' 'BEGIN { OFS = "\t" }
        $1 == "symbol" { $10 = "_"; $11 = "_" }
        { print }
    ' "$1" | sha256sum | awk '{ print $1 }'
}

declare -A PREVIOUS_INTERFACE_DIGEST=()
declare -A PREVIOUS_INTERFACE_MTIME=()
for source in "${TARGETS[@]}"; do
    [[ -n ${SOURCE_UNIT[$source]+present} ]] || {
        echo "target source is not in the source closure: $source" >&2
        exit 2
    }
    select_module "${SOURCE_MODULE[$source]}"
    unit=${SOURCE_UNIT[$source]}
    interface="$OUTPUT/interfaces/$unit.interface"
    if [[ -s $interface ]]; then
        PREVIOUS_INTERFACE_DIGEST["$source"]=$(semantic_interface_digest "$interface")
        PREVIOUS_INTERFACE_MTIME["$source"]=$(stat -c %Y "$interface")
    fi
done

interface_arguments=()
for source in "${TARGETS[@]}"; do
    unit=${SOURCE_UNIT[$source]}
    interface_arguments+=("$source" "$OUTPUT/interfaces/$unit.interface")
done
"$IMAGE" interface-units "${interface_arguments[@]}"
for source in "${TARGETS[@]}"; do
    [[ -n ${PREVIOUS_INTERFACE_DIGEST[$source]+present} ]] || continue
    unit=${SOURCE_UNIT[$source]}
    interface="$OUTPUT/interfaces/$unit.interface"
    if [[ $(semantic_interface_digest "$interface") == "${PREVIOUS_INTERFACE_DIGEST[$source]}" ]]; then
        touch -d "@${PREVIOUS_INTERFACE_MTIME[$source]}" "$interface"
    fi
done

selected_cursor=0
while (( selected_cursor < ${#SELECTED_QUEUE[@]} )); do
    module=${SELECTED_QUEUE[$selected_cursor]}
    selected_cursor=$((selected_cursor + 1))
    source=${MODULE_SOURCE[$module]}
    while IFS= read -r declaration; do
        select_import "$declaration"
    done < <(import_declarations "$source")
    while IFS= read -r reference; do
        select_reference "$reference"
    done < <(rg -o '[a-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+' "$source" | sort -u)
done

if [[ -n ${TERLAN_SELF_HOST_TARGETED_INTERFACES:-} ]]; then
    TARGET_INTERFACES=$TERLAN_SELF_HOST_TARGETED_INTERFACES
    : > "$TARGET_INTERFACES"
else
    TARGET_INTERFACES=$(mktemp "$OUTPUT/targeted.interfaces.XXXXXX.manifest")
    trap 'rm -f "$TARGET_INTERFACES"' EXIT
fi
while IFS=$'\t' read -r unit source; do
    module=${SOURCE_MODULE[$source]}
    if [[ -n ${SELECTED_MODULES[$module]+present} ]]; then
        printf '%s\n' "$OUTPUT/interfaces/$unit.interface" >> "$TARGET_INTERFACES"
    fi
done < "$OUTPUT/units.tsv"

if [[ ${TERLAN_SELF_HOST_TARGETED_INTERFACES_ONLY:-0} == 1 ]]; then
    printf 'interfaces=%s\n' "$(wc -l < "$TARGET_INTERFACES")"
    exit 0
fi

backend_arguments=()
for source in "${TARGETS[@]}"; do
    unit=${SOURCE_UNIT[$source]}
    artifact="$OUTPUT/modules/$unit.abi1.json"
    diagnostics="$OUTPUT/diagnostics/$unit.txt"
    rm -f "$artifact" "$artifact.cache-key"
    : > "$diagnostics"
    backend_arguments+=("$source" "$artifact" "$diagnostics")
done
"$IMAGE" backend-units "$TARGET_INTERFACES" "${backend_arguments[@]}"

failed=0
for source in "${TARGETS[@]}"; do
    unit=${SOURCE_UNIT[$source]}
    artifact="$OUTPUT/modules/$unit.abi1.json"
    diagnostics="$OUTPUT/diagnostics/$unit.txt"
    if [[ -s "$diagnostics" || ! -s "$artifact" ]]; then
        failed=$((failed + 1))
        printf 'failed\t%s\t%s\n' "$unit" "$source"
    else
        printf 'passed\t%s\t%s\n' "$unit" "$source"
    fi
done
printf 'targets=%s failed=%s interfaces=%s\n' \
    "${#TARGETS[@]}" "$failed" "$(wc -l < "$TARGET_INTERFACES")"
[[ $failed -eq 0 ]]
