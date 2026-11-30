#!/usr/bin/env bash
set -euo pipefail

subject=$(realpath "$(dirname "$0")/lint_changed_lines.sh")
workspace=$(mktemp -d "${TMPDIR:-/tmp}/terlan-lint-lines-test.XXXXXX")
trap 'rm -rf -- "$workspace"' EXIT
cd "$workspace"
git init -q
git config user.name test
git config user.email test@example.com
printf '%s\n' first unchanged third > Sample.terl
git add Sample.terl
git commit -qm baseline
base=$(git rev-parse HEAD)
printf '%s\n' first changed third > Sample.terl

cat > fake-terlc <<'SH'
#!/usr/bin/env bash
printf '%s\n' 'Sample.terl:1:1: error[TL0009:readability.grouped-binding]: old debt'
exit 1
SH
chmod +x fake-terlc
bash "$subject" "$base" "$workspace/fake-terlc" Sample.terl

cat > fake-terlc <<'SH'
#!/usr/bin/env bash
printf '%s\n' 'Sample.terl:2:1: error[TL0009:readability.grouped-binding]: changed debt'
exit 1
SH
chmod +x fake-terlc
if bash "$subject" "$base" "$workspace/fake-terlc" Sample.terl >diagnostics 2>&1; then
  echo 'Changed-line lint accepted a changed diagnostic' >&2
  exit 1
fi
grep -Fq 'changed debt' diagnostics

cat > fake-terlc <<'SH'
#!/usr/bin/env bash
exit 0
SH
chmod +x fake-terlc
bash "$subject" "$base" "$workspace/fake-terlc" Sample.terl
echo 'Changed-line lint regression passed.'
