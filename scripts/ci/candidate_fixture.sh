#!/usr/bin/env bash
# This function is restricted to tests with a new, private fixture directory.
commit_candidate_fixture() (
    set -euo pipefail
    local checkout=$1 destination=$2
    local inputs
    cd "$checkout"
    [[ -d $destination && ! -e $destination/.git ]]
    mapfile -t inputs < <(sed -n '/^pub input_paths()/,/^    \]\./s/^        "\(.*\)",$/\1/p' \
        scripts/release_control/src/release_control/CandidatePlan.terl)
    tar -cf - "${inputs[@]}" .gitignore scripts/release_control/{scripts,src} \
        scripts/self_validation/{release_reports,tvm_aot_platform_matrix}/src | tar -xf - -C "$destination"
    cd "$destination"
    git init -q -b main
    git add -f -- .
    export GIT_AUTHOR_DATE=2026-01-01T00:00:00Z GIT_COMMITTER_DATE=2026-01-01T00:00:00Z
    git -c user.email=fixture@example.invalid -c user.name=fixture commit -qm 'Plan input'
)

unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
unset GH_TOKEN GITHUB_TOKEN GITHUB_OUTPUT
