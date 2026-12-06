#!/usr/bin/env bash
# Package OpenSpace for Linux x86-64: portable tar.gz, AppImage, .deb, .rpm
# Usage: packaging/linux/package.sh <bin-dir> <version>
#   <bin-dir> contains openspace-client and openspace-server.
set -euo pipefail
BIN=${1:?bin dir}
VER=${2:?version}
VER=${VER#v}
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/dist"
WORK="$(mktemp -d)"
ARCH=x86_64
mkdir -p "$OUT"

# --- portable tarball -------------------------------------------------------
P="$WORK/openspace-$VER-linux-$ARCH"
mkdir -p "$P"
install -m755 "$BIN/openspace-client" "$P/openspace"
install -m755 "$BIN/openspace-server" "$P/openspace-server"
cp -r "$ROOT/content" "$P/content"
cp "$ROOT/LICENSE" "$ROOT/README.md" "$P/"
cp "$ROOT/packaging/icons/openspace.png" "$P/"
cat > "$P/PORTABLE.txt" <<'TXT'
Create an empty file named "portable" next to the openspace executable to keep
all saves and settings in ./data instead of your home directory.
TXT
tar -C "$WORK" -czf "$OUT/openspace-$VER-linux-$ARCH.tar.gz" "openspace-$VER-linux-$ARCH"

# --- shared install tree (used by deb/rpm) ------------------------------------
stage_client() {
  local d=$1
  install -Dm755 "$BIN/openspace-client" "$d/usr/bin/openspace"
  install -Dm644 "$ROOT/packaging/linux/openspace.desktop" "$d/usr/share/applications/openspace.desktop"
  install -Dm644 "$ROOT/packaging/icons/openspace.png" "$d/usr/share/icons/hicolor/512x512/apps/openspace.png"
  install -Dm644 "$ROOT/LICENSE" "$d/usr/share/doc/openspace/LICENSE"
}
stage_server() {
  local d=$1
  install -Dm755 "$BIN/openspace-server" "$d/usr/bin/openspace-server"
  install -Dm644 "$ROOT/packaging/linux/openspace-server.service" "$d/usr/lib/systemd/system/openspace-server.service"
  mkdir -p "$d/usr/share/openspace-server"
  cp -r "$ROOT/content" "$d/usr/share/openspace-server/content"
  install -Dm644 "$ROOT/LICENSE" "$d/usr/share/doc/openspace-server/LICENSE"
}

# --- .deb ------------------------------------------------------------------------
build_deb() {
  local name=$1 desc=$2 deps=$3 stage=$4
  local d="$WORK/deb-$name"
  $stage "$d"
  mkdir -p "$d/DEBIAN"
  cat > "$d/DEBIAN/control" <<CTRL
Package: $name
Version: $VER
Section: games
Priority: optional
Architecture: amd64
Maintainer: OpenSpace contributors <noreply@users.noreply.github.com>
Homepage: https://github.com/AntiSyntax0/OpenSpace
Depends: $deps
Description: $desc
 OpenSpace is an open-source, self-hostable space base-building strategy MMO.
CTRL
  if [ "$name" = openspace-server ]; then
    cat > "$d/DEBIAN/postinst" <<'POST'
#!/bin/sh
set -e
if ! getent passwd openspace >/dev/null; then
  useradd --system --home-dir /var/lib/openspace --create-home --shell /usr/sbin/nologin openspace || true
fi
POST
    chmod 755 "$d/DEBIAN/postinst"
  fi
  dpkg-deb --root-owner-group --build "$d" "$OUT/${name}_${VER}_amd64.deb"
}
build_deb openspace "OpenSpace game client" "libc6, libasound2t64 | libasound2, libudev1, libxkbcommon0, libvulkan1" stage_client
build_deb openspace-server "OpenSpace dedicated game server" "libc6" stage_server

# --- .rpm ------------------------------------------------------------------------
if command -v rpmbuild >/dev/null; then
  build_rpm() {
    local name=$1 summary=$2 requires=$3 stage=$4
    local top="$WORK/rpm-$name"
    mkdir -p "$top"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
    local tree="$WORK/rpmtree-$name"
    $stage "$tree"
    local files
    files=$(cd "$tree" && find . -type f -o -type l | sed 's|^\.||' | sort)
    cat > "$top/SPECS/$name.spec" <<SPEC
Name: $name
Version: ${VER//-/_}
Release: 1
Summary: $summary
License: AGPL-3.0-or-later
URL: https://github.com/AntiSyntax0/OpenSpace
Requires: $requires
AutoReqProv: no
%description
OpenSpace is an open-source, self-hostable space base-building strategy MMO.
%install
mkdir -p %{buildroot}
cp -a $tree/. %{buildroot}/
%files
$files
SPEC
    rpmbuild --define "_topdir $top" --define "_build_id_links none" -bb "$top/SPECS/$name.spec" >/dev/null
    find "$top/RPMS" -name '*.rpm' -exec cp {} "$OUT/" \;
  }
  build_rpm openspace "OpenSpace game client" "alsa-lib, systemd-libs, libxkbcommon, vulkan-loader" stage_client
  build_rpm openspace-server "OpenSpace dedicated game server" "glibc" stage_server
else
  echo "rpmbuild not found: skipping .rpm" >&2
fi

# --- AppImage ---------------------------------------------------------------------
APPDIR="$WORK/OpenSpace.AppDir"
stage_client "$APPDIR"
cp "$ROOT/packaging/linux/openspace.desktop" "$APPDIR/openspace.desktop"
cp "$ROOT/packaging/icons/openspace.png" "$APPDIR/openspace.png"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/openspace" "$@"
RUN
chmod +x "$APPDIR/AppRun"
TOOL="$WORK/appimagetool"
curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
chmod +x "$TOOL"
ARCH=x86_64 "$TOOL" --appimage-extract-and-run --no-appstream "$APPDIR" "$OUT/OpenSpace-$VER-x86_64.AppImage"

ls -la "$OUT"
