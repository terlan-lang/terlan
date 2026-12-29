#!/usr/bin/env bash
# Each caller checks the process exit and the case-specific output. Require
# exactly one metered summary from the same invocation, including failures.
require_execution() {
    local log=$1 label=$2 count=${3:-1} outcome=${4:-pass}
    local failed=0 completed='[1-9][0-9]*' trapped=0 diagnostic=
    case $outcome in
        pass) ;;
        # A compiler rejection completes the entry without a VM trap.
        rejection) failed=1 ;;
        assertion|arithmetic)
            failed=1
            completed=0
            trapped='[1-9][0-9]*'
            if [[ $outcome == assertion ]]; then
                diagnostic='main [exec.assertion] Script assertion failed'
            else
                diagnostic='[exec.arithmetic]'
            fi ;;
        *) echo "unknown execution outcome $outcome" >&2; return 1 ;;
    esac
    local summary="^executed=$count failed=$failed completed_steps=$completed execute_ns=[0-9]+"
    summary+=" trapped_steps=$trapped allocated_bytes=[0-9]+ unmetered=0$"
    if [[ $count =~ ^[1-9][0-9]*$ && $(grep -c '^executed=' "$log") == 1 ]] &&
        grep -Eq "$summary" "$log" &&
        { [[ -z $diagnostic ]] || grep -Fq "$diagnostic" "$log"; }; then
        return 0
    fi
    echo "invalid VM execution for $label (expected $count, $outcome)" >&2
    cat "$log" >&2
    return 1
}
