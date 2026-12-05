#!/usr/bin/env bash
# Stage the pinned netcoredbg fork release into the VS Code extension.
# Implements [DIST-DEBUGGER-BUNDLE].
#
# This script does NOT decide how the adapter is obtained. That is
# src/build/netcoredbg/provide.mjs, which downloads the SHA-256-pinned release of
# the Nimblesite/netcoredbg fork named in netcoredbg.lock.json. The debugger is
# never compiled here.
#
# netcoredbg is MIT-licensed (© 2017 Samsung Electronics Co., LTD) — attribution
# is in docs/specs/THIRD-PARTY-NOTICES.md. Platforms the fork release publishes no build
# for skip cleanly and fall back to PATH / sharplsp.debug.netcoredbgPath.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
VSCODE_BIN="$ROOT/src/editors/vscode/bin"
PLATFORM="${1:-$(node -e "process.stdout.write(process.platform + '-' + process.arch)")}"

case "$PLATFORM" in
  win32-x64) EXE_EXT=".exe" ;;
  linux-x64|linux-arm64|darwin-arm64) EXE_EXT="" ;;
  win32-arm64|darwin-x64)
    echo "netcoredbg: no upstream build for '$PLATFORM' — using configured/PATH fallback" >&2
    exit 0 ;;
  *)
    echo "netcoredbg: unknown platform '$PLATFORM'" >&2
    exit 1 ;;
esac

# An adapter is current only when its marker names the release AND the digest
# the lock file pins. Existence is not enough: after a release bump, or after
# the fork re-publishes bytes under the same tag, an adapter from the previous
# lock still exists and is the wrong one.
BUILD_ID="$(node "$ROOT/src/build/netcoredbg/read-lock.mjs" buildId "$PLATFORM")"
is_current() {
  [ -f "$1/netcoredbg$EXE_EXT" ] &&
    [ "$(tr -d '\r\n' < "$1/.sharplsp-netcoredbg-release" 2>/dev/null || true)" = "$BUILD_ID" ]
}

DEST="$VSCODE_BIN/$PLATFORM"
EXE="$DEST/netcoredbg/netcoredbg$EXE_EXT"
if is_current "$DEST/netcoredbg"; then
  echo "netcoredbg: already staged at $EXE"
  exit 0
fi

# provide.mjs returns at once when target/ already holds this release.
BUILT="$ROOT/target/netcoredbg/$PLATFORM/netcoredbg"
node "$ROOT/src/build/netcoredbg/provide.mjs" "$PLATFORM"
if ! is_current "$BUILT"; then
  echo "netcoredbg: release $BUILD_ID missing at $BUILT" >&2
  exit 1
fi

rm -rf "$DEST/netcoredbg"
mkdir -p "$DEST/netcoredbg"
cp -r "$BUILT/." "$DEST/netcoredbg/"
if [ ! -f "$EXE" ]; then
  echo "netcoredbg: expected binary at $EXE after staging; contents:" >&2
  ls -laR "$DEST" >&2
  exit 1
fi
chmod +x "$EXE" 2>/dev/null || true

echo "netcoredbg: staged release $BUILD_ID for $PLATFORM -> $EXE"
"$EXE" --version 2>&1 | head -2 || echo "netcoredbg: (binary staged; --version not run)"
