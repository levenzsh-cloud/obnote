#!/usr/bin/env bash
# Build ObNote.app (+ optional .dmg) on macOS.
#
# Usage:
#   scripts/package-macos.sh [--dmg] [--sign "Developer ID Application: …"]
#
# Without --sign the bundle is ad-hoc signed (runs locally; other
# Macs will show Gatekeeper warnings). Public distribution needs a
# paid Apple Developer account: sign with a Developer ID identity
# and notarize — exact commands are in docs/release.md.
#
# Universal binary: build both targets first, then lipo:
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
#   OBNOTE_UNIVERSAL=1 scripts/package-macos.sh --dmg
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')"
MAKE_DMG=0
SIGN_IDENTITY="-"   # ad-hoc
while [ $# -gt 0 ]; do
  case "$1" in
    --dmg) MAKE_DMG=1; shift ;;
    --sign) SIGN_IDENTITY="$2"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done

if [ "${OBNOTE_UNIVERSAL:-0}" = "1" ]; then
  cargo build --release --target aarch64-apple-darwin
  cargo build --release --target x86_64-apple-darwin
  mkdir -p target/universal
  lipo -create \
    target/aarch64-apple-darwin/release/obnote \
    target/x86_64-apple-darwin/release/obnote \
    -output target/universal/obnote
  BIN="target/universal/obnote"
else
  cargo build --release
  BIN="target/release/obnote"
fi

bash scripts/generate-icons.sh build/icons

APP="build/ObNote.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/obnote"
cp build/icons/icon.icns "$APP/Contents/Resources/icon.icns"
# Sample vault ships inside the bundle; the welcome launcher finds
# it at Contents/Resources/sample-vault (see src/release.rs).
cp -R sample-vault "$APP/Contents/Resources/sample-vault"
rm -rf "$APP/Contents/Resources/sample-vault/.obnote"
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist \
  > "$APP/Contents/Info.plist"

# Sign (ad-hoc by default). Hardened runtime is required for
# notarization; ad-hoc local builds keep it simple.
if [ "$SIGN_IDENTITY" = "-" ]; then
  codesign --force --deep --sign - "$APP"
  echo "ad-hoc signed: $APP (local use only; see docs/release.md)"
else
  codesign --force --deep --options runtime --timestamp \
    --sign "$SIGN_IDENTITY" "$APP"
  echo "signed with: $SIGN_IDENTITY"
  echo "next: notarize + staple (commands in docs/release.md)"
fi
codesign --verify --deep --strict "$APP" && echo "codesign verify ok"

if [ "$MAKE_DMG" = "1" ]; then
  STAGE="build/dmg-stage"
  rm -rf "$STAGE" && mkdir -p "$STAGE"
  cp -R "$APP" "$STAGE/"
  ln -s /Applications "$STAGE/Applications"
  DMG="build/ObNote-$VERSION.dmg"
  rm -f "$DMG"
  hdiutil create -volname "ObNote" -srcfolder "$STAGE" \
    -ov -format UDZO "$DMG"
  echo "dmg -> $DMG"
fi
echo "done: $APP (version $VERSION)"
