#!/usr/bin/env bash
# Builds build/kandong_VERSION_ARCH.deb. It runs on this version of Ubuntu or Debian and later ones.
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"

scripts/fetch-data.sh
cargo build --release --locked -p kandong-linux

version="$(sed -n 's/^version = "\(.*\)"/\1/p' linux/Cargo.toml | head -1)"
arch="$(dpkg --print-architecture)"
root="$(mktemp -d build/deb.XXXXXX)"
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"
install -Dsm755 "${CARGO_TARGET_DIR:-target}/release/kandong" "$root/usr/bin/kandong"
install -Dm644 -t "$root/usr/share/kandong/Data" Data/cedict_ts.u8 Data/hsk.tsv Data/LXGWWenKaiLite-Regular.ttf
install -Dm644 assets/icon.png "$root/usr/share/icons/hicolor/256x256/apps/com.tiencheng.kandong.png"
install -dm755 "$root/usr/share/applications" "$root/DEBIAN"
sed "s|@BIN@|/usr/bin/kandong|" linux/kandong.desktop > "$root/usr/share/applications/com.tiencheng.kandong.desktop"
mkdir -p "$root/usr/share/doc/kandong"
{ cat LICENSE; printf '\nThe data has its own licences:\n\n'; sed -n '/^## Data$/,/^## License$/{/^## /d;p}' README.md; } > "$root/usr/share/doc/kandong/copyright"

# The libraries it was linked with, from the package each one is in.
mkdir "$root/debian" && touch "$root/debian/control"
depends="$(cd "$root" && dpkg-shlibdeps -O usr/bin/kandong 2>/dev/null | sed -n 's/^shlibs:Depends=//p')"
rm -r "$root/debian"
[[ -n "$depends" ]] || { echo "Couldn't tell which packages Kandong needs." >&2; exit 1; }
cat > "$root/DEBIAN/control" <<CONTROL
Package: kandong
Version: $version
Architecture: $arch
Maintainer: Kandong <noreply@github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $depends
Recommends: tesseract-ocr, tesseract-ocr-chi-sim, libsecret-tools, speech-dispatcher, xdg-desktop-portal
Section: education
Priority: optional
Homepage: https://github.com/Tien-Cheng/kandong
Description: Read the Chinese you have highlighted
 Shows pinyin, the meaning of each word and a translation for Chinese text
 in any app, from a keyboard shortcut.
CONTROL
deb="build/kandong_${version}_$arch.deb"
dpkg-deb --root-owner-group --build "$root" "$deb"
echo "Install it with: sudo apt install ./$deb"
