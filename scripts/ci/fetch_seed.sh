#!/usr/bin/env bash
# The job supplies both values from the repository's trusted CI settings.
set -euo pipefail
[[ ${SEED_URL:-} == https://* && ${TERLAN_SEED_SHA256:-} =~ ^[[:xdigit:]]{64}$ ]] || {
    echo 'Configure TERLAN_SEED_URL and TERLAN_SEED_SHA256 together.' >&2
    exit 2
}
archive=$(mktemp --suffix=.tar.gz "$RUNNER_TEMP/terlan-seed.XXXXXXXX")
curl --proto '=https' --proto-redir '=https' --fail --location --silent --show-error \
    --output "$archive" -- "$SEED_URL"
printf '%s  %s\n' "$TERLAN_SEED_SHA256" "$archive" | sha256sum --check --status || {
    echo 'Seed archive SHA-256 mismatch.' >&2
    exit 2
}
# The compiler rechecks the digest on its own private copy before extraction.
printf 'TERLAN_SEED=%s\nTERLAN_SEED_SHA256=%s\n' "$archive" "$TERLAN_SEED_SHA256" >> "$GITHUB_ENV"
