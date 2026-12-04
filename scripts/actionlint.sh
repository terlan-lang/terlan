#!/usr/bin/env bash
set -euo pipefail

version=1.7.12
shellcheck_version=0.10.0
case "$(uname -s):$(uname -m)" in
  Linux:x86_64)
    platform=linux_amd64
    expected=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8
    shellcheck_platform=linux.x86_64
    shellcheck_expected=6c881ab0698e4e6ea235245f22832860544f17ba386442fe7e9d629f8cbedf87
    ;;
  Linux:aarch64)
    platform=linux_arm64
    expected=325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6
    shellcheck_platform=linux.aarch64
    shellcheck_expected=324a7e89de8fa2aed0d0c28f3dab59cf84c6d74264022c00c22af665ed1a09bb
    ;;
  Darwin:x86_64)
    platform=darwin_amd64
    expected=5b44c3bc2255115c9b69e30efc0fecdf498fdb63c5d58e17084fd5f16324c644
    shellcheck_platform=darwin.x86_64
    shellcheck_expected=ef27684f23279d112d8ad84e0823642e43f838993bbb8c0963db9b58a90464c2
    ;;
  Darwin:arm64)
    platform=darwin_arm64
    expected=aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f
    shellcheck_platform=darwin.aarch64
    shellcheck_expected=bbd2f14826328eee7679da7221f2bc3afb011f6a928b848c80c321f6046ddf81
    ;;
  *) echo "actionlint does not provide a pinned archive for $(uname -s)/$(uname -m)" >&2; exit 1 ;;
esac

archive="actionlint_${version}_${platform}.tar.gz"
shellcheck_archive="shellcheck-v${shellcheck_version}.${shellcheck_platform}.tar.xz"
cache_dir="${TERLAN_ACTIONLINT_CACHE_DIR:-target/tools/actionlint}"
archive_path="$cache_dir/$archive"
shellcheck_archive_path="$cache_dir/$shellcheck_archive"
mkdir -p "$cache_dir"

if [[ ! -f "$archive_path" ]]; then
  partial=$(mktemp "$cache_dir/.actionlint.XXXXXX")
  trap 'rm -f "$partial"' EXIT
  curl --fail --location --silent --show-error \
    "https://github.com/rhysd/actionlint/releases/download/v${version}/${archive}" \
    --output "$partial"
  mv "$partial" "$archive_path"
  trap - EXIT
fi

if [[ ! -f "$shellcheck_archive_path" ]]; then
  partial=$(mktemp "$cache_dir/.shellcheck.XXXXXX")
  trap 'rm -f "$partial"' EXIT
  curl --fail --location --silent --show-error \
    "https://github.com/koalaman/shellcheck/releases/download/v${shellcheck_version}/${shellcheck_archive}" \
    --output "$partial"
  mv "$partial" "$shellcheck_archive_path"
  trap - EXIT
fi

if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "$archive_path" | awk '{print $1}')
else
  actual=$(shasum -a 256 "$archive_path" | awk '{print $1}')
fi
[[ "$actual" == "$expected" ]] || {
  echo "actionlint archive checksum mismatch: $archive_path" >&2
  exit 1
}
if command -v sha256sum >/dev/null 2>&1; then
  shellcheck_actual=$(sha256sum "$shellcheck_archive_path" | awk '{print $1}')
else
  shellcheck_actual=$(shasum -a 256 "$shellcheck_archive_path" | awk '{print $1}')
fi
[[ "$shellcheck_actual" == "$shellcheck_expected" ]] || {
  echo "shellcheck archive checksum mismatch: $shellcheck_archive_path" >&2
  exit 1
}

run_dir=$(mktemp -d "${TMPDIR:-/tmp}/terlan-actionlint.XXXXXX")
trap 'rm -rf "$run_dir"' EXIT
tar -xzf "$archive_path" -C "$run_dir" actionlint
tar -xJf "$shellcheck_archive_path" -C "$run_dir" \
  "shellcheck-v${shellcheck_version}/shellcheck"
"$run_dir/actionlint" \
  -shellcheck "$run_dir/shellcheck-v${shellcheck_version}/shellcheck" \
  "$@"
