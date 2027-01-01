#!/usr/bin/env sh
set -eu

VERSION="${TERLAN_VERSION:-v0.0.11}"
INSTALL_DIR="${TERLAN_INSTALL_DIR:-/usr/local/bin}"
SHARE_DIR="${TERLAN_INSTALL_SHARE_DIR:-$(dirname "$INSTALL_DIR")/share/terlan}"
RELEASE_BASE_URL="${TERLAN_RELEASE_BASE_URL:-https://github.com/terlan-lang/terlan/releases/download}"
DETECTED_OS="${TERLAN_INSTALL_OS:-$(uname -s)}"
DETECTED_ARCH="${TERLAN_INSTALL_ARCH:-$(uname -m)}"

if ! printf '%s\n' "$VERSION" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.-]+)?$'; then
  echo "invalid Terlan release version: $VERSION" >&2
  exit 1
fi

case "$INSTALL_DIR" in
  /*) ;;
  *)
    echo "TERLAN_INSTALL_DIR must be an absolute path: $INSTALL_DIR" >&2
    exit 1
    ;;
esac
case "$SHARE_DIR" in
  /*) ;;
  *)
    echo "TERLAN_INSTALL_SHARE_DIR must be an absolute path: $SHARE_DIR" >&2
    exit 1
    ;;
esac
for destination in "$INSTALL_DIR" "$SHARE_DIR"; do
  case "$destination" in
    *//*|*/|*/./*|*/.|*/../*|*/..)
      echo "installer destinations must not contain redundant or parent path segments: $destination" >&2
      exit 1
      ;;
  esac
done
if [ "$INSTALL_DIR" = "/" ] || [ "$SHARE_DIR" = "/" ] || [ "$INSTALL_DIR" = "$SHARE_DIR" ]; then
  echo "installer destinations must be distinct, non-root directories" >&2
  exit 1
fi
case "$INSTALL_DIR/" in
  "$SHARE_DIR/"*)
    echo "TERLAN_INSTALL_SHARE_DIR must not contain TERLAN_INSTALL_DIR" >&2
    exit 1
    ;;
esac

case "$DETECTED_OS" in
  Linux)
    TERLAN_OS="linux"
    ;;
  Darwin)
    TERLAN_OS="macos"
    ;;
  *)
    echo "unsupported operating system for install.sh: $DETECTED_OS" >&2
    echo "Windows users should use install.ps1." >&2
    exit 1
    ;;
esac

case "$DETECTED_ARCH" in
  x86_64|amd64|AMD64)
    TERLAN_ARCH="x86_64"
    ;;
  aarch64|arm64|ARM64)
    TERLAN_ARCH="aarch64"
    ;;
  *)
    echo "unsupported architecture for install.sh: $DETECTED_ARCH" >&2
    exit 1
    ;;
esac

ARTIFACT="terlc-${TERLAN_OS}-${TERLAN_ARCH}.tar.gz"
URL="${RELEASE_BASE_URL}/${VERSION}/${ARTIFACT}"

if [ "${TERLAN_INSTALL_DRY_RUN:-0}" = "1" ]; then
  printf 'version=%s\n' "$VERSION"
  printf 'os=%s\n' "$TERLAN_OS"
  printf 'arch=%s\n' "$TERLAN_ARCH"
  printf 'artifact=%s\n' "$ARTIFACT"
  printf 'url=%s\n' "$URL"
  printf 'install_dir=%s\n' "$INSTALL_DIR"
  printf 'share_dir=%s\n' "$SHARE_DIR"
  exit 0
fi

USE_SUDO=0
as_root() {
  if [ "$USE_SUDO" = "1" ]; then
    sudo "$@"
  else
    "$@"
  fi
}
# Each executable resolves through one selector. Keep old generations available
# to processes which have already resolved their executable or installed share.
replace_link() {
  # Do not let mv follow a destination link to a directory. Use the actual host,
  # not the target OS supplied to the release artifact selector.
  case "$(uname -s)" in
    Darwin) as_root mv -fh "$1" "$2" ;;
    Linux) as_root mv -fT "$1" "$2" ;;
    *) echo "unsupported publication host" >&2; exit 1 ;;
  esac
}

finish() {
  status=$?
  trap - EXIT INT TERM
  if [ -n "$LOCK" ]; then
    # A signal can arrive after rename and before the next shell instruction.
    # A selected generation must never be treated as abandoned staging.
    if [ -n "$STAGE" ] && [ "$(readlink "$STORE/current" || :)" != "${STAGE##*/}" ]; then
      as_root rm -rf "$STAGE"
    fi
    as_root rm -f "$LOCK/next"
    as_root rmdir "$LOCK"
  fi
  rm -rf "$TMP_DIR"
  exit "$status"
}

select_generation() {
  as_root ln -s "${1##*/}" "$LOCK/next"
  replace_link "$LOCK/next" "$STORE/current"
}

# Existing installations first get links to the old generation. Only after
# every public name is ready does one rename expose the staged generation.
public_link() {
  target="$STORE/current/$1"
  public=$2
  if [ -L "$public" ] && [ "$(readlink "$public")" = "$target" ]; then return; fi
  parent=$(dirname "$public")
  temporary=$(as_root mktemp -d "$parent/.terlan-link.XXXXXXXX")
  as_root ln -s "$target" "$temporary/link"
  if [ -d "$public" ] && [ ! -L "$public" ]; then
    case "$1" in
      share/terlan/std|share/terlan/editors|share/terlan/tree-sitter-terlan|share/terlan/runtime|share/terlan/tests) ;;
      *) echo "refusing to replace unrelated directory: $public" >&2; exit 1 ;;
    esac
    # POSIX rename cannot replace a real directory with a symlink. This is
    # needed only once when adopting a legacy share directory.
    as_root mv "$public" "$temporary/old"
    if ! replace_link "$temporary/link" "$public"; then
      as_root mv "$temporary/old" "$public"
      as_root rm -f "$temporary/link"
      as_root rmdir "$temporary"
      return 1
    fi
    as_root rm -rf "$temporary/old"
  else
    replace_link "$temporary/link" "$public"
  fi
  as_root rmdir "$temporary"
}

publish() {
  for destination in "$COMPILER" "$VM" "$WORKER" "$INSTALL_DIR/terlan-lsp"; do
    if [ -d "$destination" ]; then echo "refusing directory as tool path: $destination" >&2; exit 1; fi
  done
  STORE="$INSTALL_DIR/.terlan-generations"
  if [ -L "$STORE" ]; then echo "refusing linked toolchain store" >&2; exit 1; fi
  as_root mkdir -p "$STORE"
  if ! as_root mkdir "$STORE/publishing"; then
    echo "cannot acquire toolchain publication lock in $STORE" >&2
    exit 1
  fi
  LOCK="$STORE/publishing"
  STAGE=$(as_root mktemp -d "$STORE/g.XXXXXXXX")
  as_root chmod 0755 "$STAGE"
  as_root mkdir -p "$STAGE/share/terlan"
  for tool in terlc terlan-vm terlan-native-worker; do
    as_root install -m 0755 "$PAYLOAD/$tool" "$STAGE/$tool"
    "$STAGE/$tool" --version
  done
  if [ "$LOCAL" = 1 ]; then
    as_root cp -R "$STD" "$STAGE/share/terlan/std"
  else
    as_root install -m 0755 "$PAYLOAD/terlan-lsp" "$STAGE/terlan-lsp"
    as_root cp -R "$PAYLOAD/share/terlan/." "$STAGE/share/terlan/"
    as_root cp "$PAYLOAD/terlan-release.json" "$PAYLOAD/SHA256SUMS" "$PAYLOAD/terlan-install-manifest.json" "$STAGE/share/terlan/"
    "$STAGE/terlan-lsp" --help >/dev/null
    "$STAGE/terlan-vm" validate-package "$STAGE/share/terlan"
  fi

  # A concurrent local rebuild must not mutate inputs while they are staged.
  for tool in terlc terlan-vm terlan-native-worker; do
    if ! cmp -s "$PAYLOAD/$tool" "$STAGE/$tool"; then
      echo "toolchain changed during publication: $tool" >&2
      exit 1
    fi
  done

  if [ -L "$STORE/current" ]; then
    selected=$(readlink "$STORE/current")
    case "$selected" in
      */*|*[!0-9A-Za-z.]*|'') echo "invalid generation selector" >&2; exit 1 ;;
      g.*) test -d "$STORE/current" && test ! -L "$STORE/$selected" || exit 1 ;;
      *) echo "invalid generation selector" >&2; exit 1 ;;
    esac
  elif [ -e "$STORE/current" ]; then
    echo "invalid generation selector" >&2
    exit 1
  elif [ -f "$COMPILER" ] || [ -f "$VM" ] || [ -f "$WORKER" ] || [ -f "$INSTALL_DIR/terlan-lsp" ]; then
    previous=$(as_root mktemp -d "$STORE/g.XXXXXXXX")
    as_root chmod 0755 "$previous"
    as_root mkdir -p "$previous/share/terlan"
    for role in terlc terlan-vm terlan-native-worker terlan-lsp; do
      case "$role" in
        terlc) path=$COMPILER ;;
        terlan-vm) path=$VM ;;
        terlan-native-worker) path=$WORKER ;;
        terlan-lsp) path=$INSTALL_DIR/terlan-lsp ;;
      esac
      if [ -f "$path" ]; then as_root install -m 0755 "$path" "$previous/$role"; fi
    done
    if [ -d "$SHARE_DIR" ]; then
      for entry in "$STAGE"/share/terlan/*; do
        original="$SHARE_DIR/${entry##*/}"
        if [ -e "$original" ]; then as_root cp -R "$original" "$previous/share/terlan/"; fi
      done
    fi
    select_generation "$previous"
  fi
  # A local build supplies only the three native tools and std. Retain the
  # previously installed editor and release resources across a local upgrade.
  if [ "$LOCAL" = 1 ] && [ -f "$STORE/current/terlan-lsp" ]; then
    as_root install -m 0755 "$STORE/current/terlan-lsp" "$STAGE/terlan-lsp"
    for entry in "$STORE"/current/share/terlan/*; do
      if [ -e "$entry" ] && [ "${entry##*/}" != std ]; then
        as_root cp -R "$entry" "$STAGE/share/terlan/"
      fi
    done
  fi
  if [ "$LOCAL" = 1 ] && [ -f "$STORE/current/share-path" ]; then
    SHARE_DIR=$(cat "$STORE/current/share-path")
  fi
  printf '%s' "$SHARE_DIR" > "$TMP_DIR/share-path"
  as_root install -m 0644 "$TMP_DIR/share-path" "$STAGE/share-path"
  public_link terlan-vm "$VM"
  public_link terlan-native-worker "$WORKER"
  if [ "$LOCAL" = 0 ]; then
    public_link terlan-lsp "$INSTALL_DIR/terlan-lsp"
    for entry in "$STAGE"/share/terlan/*; do
      public_link "share/terlan/${entry##*/}" "$SHARE_DIR/${entry##*/}"
    done
  fi
  public_link terlc "$COMPILER"
  select_generation "$STAGE"
  STAGE=
}

LOCK=
STAGE=
TMP_DIR=$(mktemp -d)
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
LOCAL=0

if [ "${1:-}" = --local ]; then
  [ "$#" = 6 ] || { echo "expected build, std, compiler, VM and worker paths" >&2; exit 1; }
  LOCAL=1
  PAYLOAD=$(cd "$2" && pwd -P)
  STD=$(cd "$3" && pwd -P)
  destination() {
    case "$1" in ''|*/|*/.|*/..) echo "invalid tool path: $1" >&2; return 1 ;; esac
    mkdir -p "$(dirname "$1")"
    printf '%s/%s' "$(cd "$(dirname "$1")" && pwd -P)" "$(basename "$1")"
  }
  COMPILER=$(destination "$4")
  VM=$(destination "$5")
  WORKER=$(destination "$6")
  INSTALL_DIR=$(dirname "$COMPILER")
  SHARE_DIR=$(dirname "$INSTALL_DIR")/share/terlan
  if [ "$COMPILER" = "$VM" ] || [ "$VM" = "$WORKER" ] || [ "$WORKER" = "$COMPILER" ]; then
    echo "tool destinations must be distinct" >&2
    exit 1
  fi
  publish
  exit 0
fi

if ! mkdir -p "$INSTALL_DIR" "$SHARE_DIR" 2>/dev/null || [ ! -w "$INSTALL_DIR" ] || [ ! -w "$SHARE_DIR" ]; then
  USE_SUDO=1
fi
as_root mkdir -p "$INSTALL_DIR" "$SHARE_DIR"
INSTALL_DIR="$(cd "$INSTALL_DIR" && pwd -P)"
SHARE_DIR="$(cd "$SHARE_DIR" && pwd -P)"
if [ "$INSTALL_DIR" = "/" ] || [ "$SHARE_DIR" = "/" ] || [ "$INSTALL_DIR" = "$SHARE_DIR" ]; then
  echo "resolved installer destinations must be distinct, non-root directories" >&2
  exit 1
fi
case "$INSTALL_DIR/" in
  "$SHARE_DIR/"*)
    echo "resolved TERLAN_INSTALL_SHARE_DIR must not contain TERLAN_INSTALL_DIR" >&2
    exit 1
    ;;
esac
cd "$TMP_DIR"
fetch() {
  case "$1" in
    https://*)
      curl --fail --location --proto '=https' --tlsv1.2 \
        --retry 4 --retry-all-errors --connect-timeout 15 --max-time 600 \
        "$1" -o "$2"
      ;;
    file://*)
      curl --fail --silent --show-error --location "$1" -o "$2"
      ;;
    *)
      echo "release URL must use https:// or file://: $1" >&2
      exit 1
      ;;
  esac
}
fetch "$URL" "$ARTIFACT"
fetch "$URL.sha256" "$ARTIFACT.sha256"
expected_checksum="$({
  awk -v expected="$ARTIFACT" '
    NF == 2 && length($1) == 64 && $2 == expected && NR == 1 { digest = $1 }
    END { if (NR == 1 && digest != "") print digest; else exit 1 }
  ' "$ARTIFACT.sha256"
} || true)"
case "$expected_checksum" in
  *[!0-9a-fA-F]*|'')
    echo "invalid SHA-256 file for $ARTIFACT" >&2
    exit 1
    ;;
esac
if [ "${#expected_checksum}" -ne 64 ]; then
  echo "invalid SHA-256 length for $ARTIFACT" >&2
  exit 1
fi
expected_checksum="$(printf '%s' "$expected_checksum" | tr 'A-F' 'a-f')"
if command -v sha256sum >/dev/null 2>&1; then
  actual_checksum="$(sha256sum "$ARTIFACT" | awk '{ print $1 }')"
elif command -v shasum >/dev/null 2>&1; then
  actual_checksum="$(shasum -a 256 "$ARTIFACT" | awk '{ print $1 }')"
else
  echo "installer requires sha256sum or shasum to verify $ARTIFACT" >&2
  exit 1
fi
if [ "$actual_checksum" != "$expected_checksum" ]; then
  echo "checksum verification failed for $ARTIFACT" >&2
  exit 1
fi
if tar -tzf "$ARTIFACT" | grep -Eq '(^/|(^|/)\.\.(/|$))'; then
  echo "release artifact contains an unsafe path: $ARTIFACT" >&2
  exit 1
fi
if tar -tvzf "$ARTIFACT" | awk 'substr($1, 1, 1) != "-" && substr($1, 1, 1) != "d" { found = 1 } END { exit !found }'; then
  echo "release artifact contains a link or special filesystem entry: $ARTIFACT" >&2
  exit 1
fi
tar -xzf "$ARTIFACT"
chmod +x terlc
if [ ! -f terlan-vm ]; then
  echo "release artifact $ARTIFACT did not contain terlan-vm" >&2
  exit 1
fi
chmod +x terlan-vm
if [ ! -f terlan-native-worker ]; then
  echo "release artifact $ARTIFACT did not contain terlan-native-worker" >&2
  exit 1
fi
chmod +x terlan-native-worker
if [ ! -f terlan-lsp ]; then
  echo "release artifact $ARTIFACT did not contain terlan-lsp" >&2
  exit 1
fi
chmod +x terlan-lsp
for required in share/terlan/std share/terlan/editors/vscode share/terlan/tree-sitter-terlan share/terlan/runtime/release-self-test.tvm SHA256SUMS terlan-install-manifest.json terlan-release.json; do
  if [ ! -e "$required" ]; then
    echo "release artifact $ARTIFACT did not contain $required" >&2
    exit 1
  fi
done
internal_paths="$TMP_DIR/internal-checksum-paths"
: > "$internal_paths"
internal_count=0
while IFS= read -r row || [ -n "$row" ]; do
  digest=${row%%  *}
  relative=${row#*  }
  if [ "$digest" = "$row" ] || [ "$relative" = "$row" ]; then
    echo "release artifact contains an invalid SHA256SUMS row" >&2
    exit 1
  fi
  case "$digest" in
    *[!0-9a-fA-F]*|'')
      echo "release artifact contains an invalid SHA256SUMS digest" >&2
      exit 1
      ;;
  esac
  if [ "${#digest}" -ne 64 ]; then
    echo "release artifact contains an invalid SHA256SUMS digest length" >&2
    exit 1
  fi
  case "$relative" in
    ''|/*|../*|*/../*|*/..|..|*\\*)
      echo "SHA256SUMS contains an unsafe path: $relative" >&2
      exit 1
      ;;
  esac
  if [ ! -f "$relative" ] || [ -L "$relative" ]; then
    echo "SHA256SUMS references a missing or unsafe file: $relative" >&2
    exit 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    internal_actual="$(sha256sum "$relative" | awk '{ print $1 }')"
  else
    internal_actual="$(shasum -a 256 "$relative" | awk '{ print $1 }')"
  fi
  digest="$(printf '%s' "$digest" | tr 'A-F' 'a-f')"
  if [ "$internal_actual" != "$digest" ]; then
    echo "internal checksum verification failed for $relative" >&2
    exit 1
  fi
  printf '%s\n' "$relative" >> "$internal_paths"
  internal_count=$((internal_count + 1))
done < SHA256SUMS
if [ "$internal_count" -eq 0 ]; then
  echo "release artifact contains an empty SHA256SUMS manifest" >&2
  exit 1
fi
if [ -n "$(LC_ALL=C sort "$internal_paths" | uniq -d)" ]; then
  echo "release artifact contains duplicate SHA256SUMS paths" >&2
  exit 1
fi

# Starting with the self-hosted release, the VM needs the portable compiler.
image=share/terlan/runtime/compiler.bin
patch=${VERSION#v0.0.}
if [ "$patch" = "$VERSION" ] || ! [ "${patch%%[.-]*}" -lt 11 ]; then
  if [ ! -s "$image" ] || ! grep -Fxq "$image" "$internal_paths"; then
    echo "release artifact requires a nonempty checksum-verified $image" >&2
    exit 1
  fi
fi

# This metadata is checksum-verified above. Reject incompatible libc before
# replacing any installed payload; the executable preflight also catches other
# missing dynamic libraries on the actual destination host.
# Releases through 0.0.9 predate minimum_glibc metadata. Their binaries must
# still pass the same executable preflight before any installed files change.
legacy_glibc_metadata=false
case "$VERSION" in
  v0.0.[1-9])
    if ! grep -q '"minimum_glibc"' terlan-release.json; then
      legacy_glibc_metadata=true
    fi
    ;;
esac
if [ "$TERLAN_OS" = linux ] && [ "$legacy_glibc_metadata" != true ]; then
  minimum_glibc="$(sed -n 's/.*"minimum_glibc"[[:space:]]*:[[:space:]]*"\([0-9][0-9]*\.[0-9][0-9]*\)".*/\1/p' terlan-release.json)"
  if ! printf '%s\n' "$minimum_glibc" | grep -Eq '^[0-9]+\.[0-9]+$' || [ "$(printf '%s\n' "$minimum_glibc" | wc -l | tr -d ' ')" != 1 ]; then
    echo "Linux release metadata must declare minimum_glibc (major.minor)." >&2
    exit 1
  fi
  host_libc="$(getconf GNU_LIBC_VERSION 2>/dev/null || true)"
  case "$host_libc" in
    glibc\ *) host_glibc=${host_libc#glibc } ;;
    *) echo "This Linux artifact requires glibc $minimum_glibc or newer; glibc was not detected." >&2; exit 1 ;;
  esac
  if ! awk -v host="$host_glibc" -v required="$minimum_glibc" 'BEGIN {
      if (host !~ /^[0-9]+\.[0-9]+$/) exit 1;
      split(host, h, "."); split(required, r, ".");
      exit !(h[1]+0 > r[1]+0 || (h[1]+0 == r[1]+0 && h[2]+0 >= r[2]+0));
    }'; then
    echo "Terlan $VERSION requires glibc $minimum_glibc or newer; this machine has $host_glibc. Existing installation unchanged." >&2
    exit 1
  fi
fi
for executable in terlc terlan-vm terlan-native-worker terlan-lsp; do
  argument=--version
  if [ "$executable" = terlan-lsp ]; then argument=--help; fi
  if ! "./$executable" "$argument" > "$TMP_DIR/preflight.log" 2>&1; then
    echo "Release executable $executable cannot run on this machine. Existing installation unchanged." >&2
    cat "$TMP_DIR/preflight.log" >&2
    exit 1
  fi
done

# Publish only the validated package. A failed stage leaves current unchanged.
PAYLOAD=$TMP_DIR
COMPILER=$INSTALL_DIR/terlc
VM=$INSTALL_DIR/terlan-vm
WORKER=$INSTALL_DIR/terlan-native-worker
publish
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "Add $INSTALL_DIR to PATH to run terlc from your shell." ;;
esac
