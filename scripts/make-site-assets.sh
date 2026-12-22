#!/bin/bash
# Rebuilds the website's Chinese font subset and pictures. Run it after adding
# Chinese to site/ or changing docs/images. Needs uv and cwebp (brew install webp).
set -euo pipefail
cd "$(dirname "$0")/.."
font=Data/LXGWWenKaiLite-Regular.ttf
[ -f "$font" ] || { echo "Missing $font: see 'Build from source' in README.md" >&2; exit 1; }

# Only the characters the pages use, so the font stays a few KB.
cat site/index.html site/install/index.html site/js/site.js > "${TMPDIR:-/tmp}/kandong-site-text"
uvx --from "fonttools[woff]==4.60.1" pyftsubset "$font" --text-file="${TMPDIR:-/tmp}/kandong-site-text" \
  --unicodes-file=<(echo "U+3001,U+3002,U+FF01,U+FF0C,U+FF1F") --flavor=woff2 --output-file=site/fonts/wenkai-subset.woff2

for name in word explain reverse; do for mode in light dark; do
  cwebp -quiet -q 90 -alpha_q 100 "docs/images/$name-$mode.png" -o "site/img/$name-$mode.webp"
done; done
cwebp -quiet -q 90 -alpha_q 100 docs/images/lookup-dark.png -o site/img/lookup-dark.webp
cwebp -quiet -q 90 docs/images/hero.png -o site/img/lookup.webp
cwebp -quiet -q 88 -resize 1136 0 docs/images/hero.png -o site/img/lookup-small.webp
sips -Z 128 assets/icon.png --out site/img/icon.png >/dev/null
