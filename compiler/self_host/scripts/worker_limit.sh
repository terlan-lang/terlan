#!/usr/bin/env bash
# Keep self-host compilation within the release machine's measured memory bound.

self_host_worker_limit() {
    local requested=$1
    if [[ ! $requested =~ ^[1-9][0-9]*$ ]]; then
        echo "self-host worker limit must be a positive integer" >&2
        return 2
    fi
    if (( requested > 24 )); then
        printf '%s\n' 24
    else
        printf '%s\n' "$requested"
    fi
}
