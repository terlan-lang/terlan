#!/usr/bin/env bash
set -euo pipefail

repository=$(git rev-parse --show-toplevel)
mkdir -p "$repository/target"
fixture=$(mktemp -d "$repository/target/publication-bundle-test.XXXXXX")
trap 'rm -rf -- "$fixture"' EXIT
mkdir -p "$fixture/scripts" "$fixture/bin" "$fixture/source/dist"
cp "$repository/scripts/"{check_publication_plan,download_publication_bundle}.sh "$fixture/scripts/"
printf archive > "$fixture/source/dist/terlc-linux-x86_64.tar.gz"
revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
cat > "$fixture/source/candidate-plan.json" <<JSON
{"schema":"terlan.release-candidate-plan","version":"0.0.11","revision":"$revision"}
JSON
plan_hash=$(sha256sum < "$fixture/source/candidate-plan.json" | cut -d' ' -f1)
archive_size=$(wc -c < "$fixture/source/dist/terlc-linux-x86_64.tar.gz" | tr -d ' ')
archive_hash=$(sha256sum "$fixture/source/dist/terlc-linux-x86_64.tar.gz" | awk '{print $1}')
cat > "$fixture/source/dist/release-candidate.json" <<JSON
{"schema":"terlan.release-candidate","version":"0.0.11","source_revision":"$revision","seal":{"algorithm":"sha256","digest":"sha256:$archive_hash"},"gate_reports":[{"path":"target/quality/release-candidate-plan.json","sha256":"sha256:$plan_hash"}],"artifacts":[{"path":"dist/terlc-linux-x86_64.tar.gz","size_bytes":$archive_size,"sha256":"sha256:$archive_hash"}]}
JSON
candidate_size=$(wc -c < "$fixture/source/dist/release-candidate.json")
candidate_hash=$(sha256sum "$fixture/source/dist/release-candidate.json" | awk '{print $1}')
cat > "$fixture/source/publication-plan.json" <<JSON
{"schema":"terlan.publication-plan","version":"0.0.11","source_revision":"$revision","candidate_seal":"sha256:$archive_hash","candidate_plan_sha256":"sha256:$plan_hash","artifacts":[{"path":"dist/terlc-linux-x86_64.tar.gz","size_bytes":$archive_size,"sha256":"sha256:$archive_hash"},{"path":"dist/release-candidate.json","size_bytes":$candidate_size,"sha256":"sha256:$candidate_hash"}]}
JSON
(
  cd "$fixture/source"
  find . -type f ! -name bundle.sha256 -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > bundle.sha256
)
cat > "$fixture/bin/gh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "$1 $2" in
  'repo view') echo fixture/repository ;;
  'api repos/fixture/repository/commits/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/status')
    echo '{"state":"success","target_url":"https://github.com/fixture/repository/actions/runs/21"}'
    ;;
  'api repos/fixture/repository/actions/runs/21')
    echo '{"head_sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","conclusion":"success","path":".github/workflows/release.yml"}'
    ;;
  'run download')
    destination=''
    while (( $# > 0 )); do
      if [[ "$1" == --dir ]]; then destination=$2; break; fi
      shift
    done
    cp -a "$PUBLICATION_BUNDLE_SOURCE/." "$destination/"
    ;;
  *) echo "unexpected gh invocation: $*" >&2; exit 91 ;;
esac
SH
chmod 700 "$fixture/bin/gh"
(
  cd "$fixture"
  PATH="$fixture/bin:$PATH" \
    PUBLICATION_BUNDLE_SOURCE="$fixture/source" \
    bash scripts/download_publication_bundle.sh aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
)
cmp "$fixture/source/publication-plan.json" "$fixture/target/publication-bundle/publication-plan.json"
cmp "$fixture/source/dist/terlc-linux-x86_64.tar.gz" "$fixture/dist/terlc-linux-x86_64.tar.gz"

printf corrupt >> "$fixture/source/dist/release-candidate.json"
if (
  cd "$fixture"
  PATH="$fixture/bin:$PATH" \
    PUBLICATION_BUNDLE_SOURCE="$fixture/source" \
    bash scripts/download_publication_bundle.sh aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
) >/dev/null 2>&1; then
  echo 'corrupt publication bundle was accepted' >&2
  exit 1
fi

# Recreate the outer manifest. Internal inconsistencies must still fail
# before the previous accepted directory or installed assets are replaced.
for change in prefix revision plan payload manifest; do
  cp -a "$fixture/target/publication-bundle/." "$fixture/source/"
  (
    cd "$fixture/source"
    case "$change" in
      prefix) sed -i "s/$revision/aaaaaaaaaaaa/" publication-plan.json ;;
      revision) sed -i "s/$revision/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/" publication-plan.json ;;
      plan) printf '\n' >> candidate-plan.json ;;
      payload) printf altered > dist/terlc-linux-x86_64.tar.gz ;;
      manifest) sed -i 's/0.0.11/0.0.12/' dist/release-candidate.json ;;
    esac
    find . -type f ! -name bundle.sha256 -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > bundle.sha256
  )
  if PATH="$fixture/bin:$PATH" PUBLICATION_BUNDLE_SOURCE="$fixture/source" \
      bash "$fixture/scripts/download_publication_bundle.sh" "$revision" >/dev/null 2>&1; then
    echo "accepted mismatched publication $change" >&2
    exit 1
  fi
  test "$(cat "$fixture/dist/terlc-linux-x86_64.tar.gz")" = archive
  (cd "$fixture/target/publication-bundle" && sha256sum --check --strict --quiet bundle.sha256)
done
echo 'Publication bundle download regressions passed.'
