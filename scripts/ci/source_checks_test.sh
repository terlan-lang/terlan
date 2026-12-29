#!/usr/bin/env bash
# No network, compiler or release credentials are required.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
export RUNNER_TEMP="$tmp" GITHUB_ENV="$tmp/environment" PATH="$tmp:$PATH"
cat > curl <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
[[ $1 == --proto && $2 == =https && $3 == --proto-redir && $4 == =https ]]
while [[ $1 != --output ]]; do shift; done
[[ $3 == -- && $4 == https://seed.invalid/test ]]
printf 'test input' > "$2"
STUB
chmod +x curl
export SEED_URL=https://seed.invalid/test
TERLAN_SEED_SHA256=$(printf 'test input' | sha256sum | cut -d' ' -f1)
export TERLAN_SEED_SHA256
fetch() { bash "$root/scripts/ci/fetch_seed.sh"; }
if SEED_URL=http://seed.invalid/test fetch; then exit 1; fi
if TERLAN_SEED_SHA256='' fetch; then exit 1; fi
if TERLAN_SEED_SHA256=$(printf '%064d' 0) fetch; then exit 1; fi
test ! -e "$GITHUB_ENV"
fetch
test "$(wc -l < "$GITHUB_ENV")" = 2
grep -Fxq "TERLAN_SEED_SHA256=$TERLAN_SEED_SHA256" "$GITHUB_ENV"
file=$(sed -n 's/^TERLAN_SEED=//p' "$GITHUB_ENV")
test "$(cat "$file")" = 'test input'

mkdir -p docs/sub
touch README.md CHANGELOG.md
printf 'Title\n' > 'docs/sub/one page.md'
bash "$root/scripts/ci/docs_light.sh"
for invalid in $'a\tb' 'trailing '; do
    printf '%s\n' "$invalid" > 'docs/sub/one page.md'
    if bash "$root/scripts/ci/docs_light.sh" > diagnostics 2>&1; then exit 1; fi
    grep -Fq 'docs/sub/one page.md:1:' diagnostics
done
echo 'Seed admission and Markdown controls passed'
