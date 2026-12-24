#!/usr/bin/env bash
# Build Linux release artifacts:
#   build/ObNote-<version>-linux-x86_64.tar.gz   (always)
#   build/ObNote-<version>-x86_64.AppImage       (with --appimage,
#                                                 needs appimagetool)
#   build/obnote_<version>_amd64.deb             (with --deb,
#                                                 needs dpkg-deb)
#
# Runtime library dependencies of the binary (GPUI platform layer):
#   libxkbcommon, libxkbcommon-x11, libwayland-client, libfontconfig,
#   Vulkan or OpenGL driver. Debian/Ubuntu:
#     sudo apt install libxkbcommon0 libxkbcommon-x11-0 \
#       libwayland-client0 libfontconfig1
# The tarball ships an install.sh that copies the binary, desktop
# entry and icons into ~/.local (no root needed).
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')"
ARCH="$(uname -m)"
MAKE_APPIMAGE=0
MAKE_DEB=0
SKIP_BUILD=0
for arg in "$@"; do
  case "$arg" in
    --appimage) MAKE_APPIMAGE=1 ;;
    --deb) MAKE_DEB=1 ;;
    --skip-build) SKIP_BUILD=1 ;;
    *) echo "unknown arg: $arg" >&2; exit 2 ;;
  esac
done

if [ "$SKIP_BUILD" = "0" ]; then
  cargo build --release
fi
BIN="target/release/obnote"
[ -x "$BIN" ] || { echo "error: $BIN missing (build first)" >&2; exit 1; }

bash scripts/generate-icons.sh build/icons

STAGE="build/linux-stage/ObNote-$VERSION"
rm -rf build/linux-stage
mkdir -p "$STAGE"
cp "$BIN" "$STAGE/obnote"
cp -R sample-vault "$STAGE/sample-vault"
rm -rf "$STAGE/sample-vault/.obnote"
cp packaging/linux/obnote.desktop "$STAGE/obnote.desktop"
mkdir -p "$STAGE/icons"
for size in 16 32 48 64 128 256 512; do
  cp "build/icons/icon-$size.png" "$STAGE/icons/obnote-$size.png"
done
cp assets/icon.svg "$STAGE/icons/obnote.svg"
cat > "$STAGE/install.sh" <<'EOS'
#!/usr/bin/env bash
# Install ObNote into ~/.local (binary, desktop entry, icons).
set -euo pipefail
cd "$(dirname "$0")"
PREFIX="${PREFIX:-$HOME/.local}"
mkdir -p "$PREFIX/bin" "$PREFIX/share/applications" \
  "$PREFIX/share/obnote"
cp obnote "$PREFIX/bin/obnote"
cp -R sample-vault "$PREFIX/share/obnote/sample-vault"
sed "s|^Exec=obnote|Exec=$PREFIX/bin/obnote|" obnote.desktop \
  > "$PREFIX/share/applications/obnote.desktop"
for f in icons/obnote-*.png; do
  size="$(basename "$f" | sed 's/obnote-\([0-9]*\)\.png/\1/')"
  dir="$PREFIX/share/icons/hicolor/${size}x${size}/apps"
  mkdir -p "$dir"
  cp "$f" "$dir/obnote.png"
done
mkdir -p "$PREFIX/share/icons/hicolor/scalable/apps"
cp icons/obnote.svg "$PREFIX/share/icons/hicolor/scalable/apps/obnote.svg"
echo "installed: $PREFIX/bin/obnote"
echo "runtime deps (Debian/Ubuntu): sudo apt install libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libfontconfig1"
EOS
chmod +x "$STAGE/install.sh"
cat > "$STAGE/README-linux.txt" <<EOF
ObNote $VERSION (Linux $ARCH)

Run ./obnote directly, or ./install.sh to install into ~/.local.
First run without arguments opens the vault launcher; pass a vault
folder path to open it directly: ./obnote /path/to/vault

Runtime dependencies: libxkbcommon, libxkbcommon-x11,
libwayland-client, libfontconfig, Vulkan or OpenGL driver.
EOF

TARBALL="build/ObNote-$VERSION-linux-$ARCH.tar.gz"
tar -czf "$TARBALL" -C build/linux-stage "ObNote-$VERSION"
echo "tarball -> $TARBALL"

if [ "$MAKE_DEB" = "1" ]; then
  command -v dpkg-deb >/dev/null || { echo "error: dpkg-deb not found" >&2; exit 1; }
  DEB_ROOT="build/deb-root"
  rm -rf "$DEB_ROOT"
  mkdir -p "$DEB_ROOT/DEBIAN" "$DEB_ROOT/usr/bin" \
    "$DEB_ROOT/usr/share/applications" \
    "$DEB_ROOT/usr/share/obnote" \
    "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps"
  cp "$BIN" "$DEB_ROOT/usr/bin/obnote"
  cp -R sample-vault "$DEB_ROOT/usr/share/obnote/sample-vault"
  rm -rf "$DEB_ROOT/usr/share/obnote/sample-vault/.obnote"
  cp packaging/linux/obnote.desktop "$DEB_ROOT/usr/share/applications/"
  cp assets/icon.svg "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/obnote.svg"
  for size in 16 32 48 64 128 256 512; do
    dir="$DEB_ROOT/usr/share/icons/hicolor/${size}x${size}/apps"
    mkdir -p "$dir"
    cp "build/icons/icon-$size.png" "$dir/obnote.png"
  done
  cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: obnote
Version: $VERSION
Section: editors
Priority: optional
Architecture: amd64
Depends: libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libfontconfig1
Maintainer: ObNote contributors
Description: Local-first, AI-native notes and data workspace
 Pure-Rust GPUI desktop notes app: Markdown vaults, plugin sandbox,
 Bases-style database views, AI sidebar and MCP.
EOF
  chmod 0755 "$DEB_ROOT" "$DEB_ROOT/DEBIAN" && chmod g-s "$DEB_ROOT" "$DEB_ROOT/DEBIAN"
  DEB="build/obnote_${VERSION}_amd64.deb"
  dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DEB"
  echo "deb -> $DEB"
fi

if [ "$MAKE_APPIMAGE" = "1" ]; then
  command -v appimagetool >/dev/null || {
    echo "error: appimagetool not found." >&2
    echo "Get it from https://github.com/AppImage/appimagetool/releases" >&2
    exit 1
  }
  APPDIR="build/ObNote.AppDir"
  rm -rf "$APPDIR"
  mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/obnote"
  cp "$BIN" "$APPDIR/usr/bin/obnote"
  cp -R sample-vault "$APPDIR/usr/share/obnote/sample-vault"
  rm -rf "$APPDIR/usr/share/obnote/sample-vault/.obnote"
  cp packaging/linux/obnote.desktop "$APPDIR/obnote.desktop"
  cp build/icons/icon-256.png "$APPDIR/obnote.png"
  cat > "$APPDIR/AppRun" <<'EOS'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/obnote" "$@"
EOS
  chmod +x "$APPDIR/AppRun"
  ARCH="$ARCH" appimagetool "$APPDIR" "build/ObNote-$VERSION-$ARCH.AppImage"
  echo "appimage -> build/ObNote-$VERSION-$ARCH.AppImage"
fi
echo "done (version $VERSION)"
