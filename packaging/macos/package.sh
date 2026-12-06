#!/usr/bin/env bash
# Package OpenSpace for macOS (Apple Silicon): OpenSpace.app in a .dmg + portable tar.gz
# Usage: packaging/macos/package.sh <bin-dir> <version>
set -euo pipefail
BIN=${1:?bin dir}
VER=${2:?version}
VER=${VER#v}
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/dist"
WORK="$(mktemp -d)"
mkdir -p "$OUT"

APP="$WORK/OpenSpace.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
install -m755 "$BIN/openspace-client" "$APP/Contents/MacOS/openspace"
install -m755 "$BIN/openspace-server" "$APP/Contents/MacOS/openspace-server"
cp -r "$ROOT/content" "$APP/Contents/Resources/content"
cp "$ROOT/LICENSE" "$APP/Contents/Resources/LICENSE"

# Icon (.icns) from the 512px PNG
ICONSET="$WORK/OpenSpace.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$ROOT/packaging/icons/openspace.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  if [ $d -le 512 ]; then
    sips -z $d $d "$ROOT/packaging/icons/openspace.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
  fi
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/OpenSpace.icns"

sed "s/__VERSION__/$VER/g" "$ROOT/packaging/macos/Info.plist" > "$APP/Contents/Info.plist"

# Ad-hoc signature (no Apple Developer ID). Users may need to right-click > Open
# the first time, or run: xattr -dr com.apple.quarantine /Applications/OpenSpace.app
codesign --force --deep --sign - "$APP"

# Portable archive
tar -C "$WORK" -czf "$OUT/openspace-$VER-macos-arm64.tar.gz" OpenSpace.app

# DMG with an Applications shortcut
DMG_SRC="$WORK/dmg"
mkdir -p "$DMG_SRC"
cp -R "$APP" "$DMG_SRC/"
ln -s /Applications "$DMG_SRC/Applications"
hdiutil create -volname "OpenSpace" -srcfolder "$DMG_SRC" -ov -format UDZO "$OUT/OpenSpace-$VER-macos-arm64.dmg"

# Standalone server binary
tar -C "$BIN" -czf "$OUT/openspace-server-$VER-macos-arm64.tar.gz" openspace-server
ls -la "$OUT"
