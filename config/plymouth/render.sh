#!/bin/bash
# Draws the theme's pictures in its four sizes: render.sh <folder>. Needs rsvg-convert (librsvg).
# The logo is branding/skyarch-mark.svg without its margin, the rest is in pictures/.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$1
mkdir -p "$out"

logo=$(mktemp)
trap 'rm -f "$logo"' EXIT
# 115 high, as the drawing has it: the logo's own box is 72 x 79.
sed 's|width="128" height="128" viewBox="[^"]*"|width="104.81" height="115" viewBox="28 25 72 79"|' \
  "$here/../../branding/skyarch-mark.svg" >"$logo"
grep -q 'viewBox="28 25 72 79"' "$logo" || { echo "skyarch-mark.svg has another shape now" >&2; exit 1; }

for size in 100 150 200 300; do
  zoom=$(printf '%d.%02d' $((size / 100)) $((size % 100)))
  rsvg-convert --zoom "$zoom" --output "$out/logo-$size.png" "$logo"
  for picture in "$here"/pictures/*.svg; do
    name=$(basename "$picture" .svg)
    rsvg-convert --zoom "$zoom" --output "$out/$name-$size.png" "$picture"
  done
done
