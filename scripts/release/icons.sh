#!/usr/bin/env bash
# Generates the installers' icons from the brand marks: merle-<size>.png for Linux, merle.icns for macOS and
# merle.ico for Windows. Run it again whenever docs/brand/merle-mark.svg or mark-small.svg changes, and commit
# the output. Needs rsvg-convert (librsvg) and python3 with Pillow.
#   scripts/release/icons.sh [out-dir]    default packaging/icons
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
out=${1:-packaging/icons}
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# BRAND.md: the master mark from 48 px up, the small mark (bolder glyph, no lower wave) below that.
mark() { if [ "$1" -ge 48 ]; then echo docs/brand/merle-mark.svg; else echo docs/brand/mark-small.svg; fi; }

for size in 16 32 48 64 128 256 512; do
  rsvg-convert -w "$size" -h "$size" "$(mark "$size")" -o "$out/merle-$size.png"
done

# macOS draws app icons on Apple's grid: the tile fills 824 of 1024 px, centred, so the Dock shows Merle at
# the same size as its neighbours.
for size in 32 64 128 256 512 1024; do
  tile=$(( (size * 824 + 512) / 1024 )) gap=$(( size - tile ))
  rsvg-convert -w "$tile" -h "$tile" --page-width "$size" --page-height "$size" \
    --left "$(( gap / 2 )).$(( gap % 2 * 5 ))" --top "$(( gap / 2 )).$(( gap % 2 * 5 ))" \
    "$(mark "$size")" -o "$work/icns-$size.png"
done

python3 - "$out" "$work" <<'PY'
import sys
from PIL import Image

out, work = sys.argv[1:]
def images(pattern, sizes):
    return [Image.open(pattern.format(size)) for size in sizes]

ico = images(out + "/merle-{}.png", (256, 16, 32, 48, 64, 128))
ico[0].save(out + "/merle.ico", sizes=[image.size for image in ico], append_images=ico[1:])
icns = images(work + "/icns-{}.png", (1024, 32, 64, 128, 256, 512))
icns[0].save(out + "/merle.icns", append_images=icns[1:])
PY
