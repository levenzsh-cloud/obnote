#!/usr/bin/env bash
# Generate platform icon files from assets/icon.svg (the only icon
# source kept in git; binaries are build artifacts).
#
# Outputs (default: build/icons/):
#   icon-<size>.png   16/32/48/64/128/256/512/1024
#   icon.ico          Windows (needs Python+Pillow or ImageMagick)
#   icon.icns         macOS (needs iconutil, i.e. run on a Mac;
#                     elsewhere the .iconset dir is left ready)
#
# SVG rasterizer, first found wins: rsvg-convert (librsvg),
# resvg, or python3 + cairosvg (pip install cairosvg).
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-build/icons}"
mkdir -p "$OUT"
SVG="assets/icon.svg"

render() { # size dest
  if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w "$1" -h "$1" "$SVG" -o "$2"
  elif command -v resvg >/dev/null 2>&1; then
    resvg -w "$1" -h "$1" "$SVG" "$2"
  elif python3 -c 'import cairosvg' >/dev/null 2>&1; then
    python3 -c "import cairosvg,sys; cairosvg.svg2png(url='$SVG', write_to='$2', output_width=$1, output_height=$1)"
  else
    echo "error: no SVG rasterizer found. Install one of:" >&2
    echo "  librsvg (rsvg-convert) / resvg / pip install cairosvg" >&2
    exit 1
  fi
}

for size in 16 32 48 64 128 256 512 1024; do
  render "$size" "$OUT/icon-$size.png"
done
echo "png set -> $OUT"

# Windows .ico (multi-size).
if python3 -c 'import PIL' >/dev/null 2>&1; then
  python3 - "$OUT" <<'PY'
import sys
from PIL import Image
out = sys.argv[1]
img = Image.open(f"{out}/icon-256.png")
img.save(f"{out}/icon.ico", sizes=[(16,16),(32,32),(48,48),(64,64),(128,128),(256,256)])
print(f"ico -> {out}/icon.ico")
PY
elif command -v magick >/dev/null 2>&1; then
  magick "$OUT/icon-16.png" "$OUT/icon-32.png" "$OUT/icon-48.png" \
         "$OUT/icon-64.png" "$OUT/icon-128.png" "$OUT/icon-256.png" \
         "$OUT/icon.ico"
  echo "ico -> $OUT/icon.ico"
else
  echo "warn: skipping icon.ico (need Python+Pillow or ImageMagick)" >&2
fi

# macOS .icns via iconset + iconutil (macOS only).
ICONSET="$OUT/icon.iconset"
mkdir -p "$ICONSET"
cp "$OUT/icon-16.png"   "$ICONSET/icon_16x16.png"
cp "$OUT/icon-32.png"   "$ICONSET/icon_16x16@2x.png"
cp "$OUT/icon-32.png"   "$ICONSET/icon_32x32.png"
cp "$OUT/icon-64.png"   "$ICONSET/icon_32x32@2x.png"
cp "$OUT/icon-128.png"  "$ICONSET/icon_128x128.png"
cp "$OUT/icon-256.png"  "$ICONSET/icon_128x128@2x.png"
cp "$OUT/icon-256.png"  "$ICONSET/icon_256x256.png"
cp "$OUT/icon-512.png"  "$ICONSET/icon_256x256@2x.png"
cp "$OUT/icon-512.png"  "$ICONSET/icon_512x512.png"
cp "$OUT/icon-1024.png" "$ICONSET/icon_512x512@2x.png"
if command -v iconutil >/dev/null 2>&1; then
  iconutil -c icns "$ICONSET" -o "$OUT/icon.icns"
  echo "icns -> $OUT/icon.icns"
else
  echo "warn: iconutil not found (not macOS); iconset left at $ICONSET" >&2
fi
