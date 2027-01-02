#!/usr/bin/env bash
# Builds Kandong for Linux and installs it for this user, in ~/.local, then starts it. On GNOME it
# adds its shortcuts the first time.
set -euo pipefail
cd "$(dirname "$0")/.."

command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null || { echo "Needs Rust: https://rustup.rs" >&2; exit 1; }
pkg-config --exists gtk4 libadwaita-1 || { echo "Needs GTK: sudo apt install libgtk-4-dev libadwaita-1-dev" >&2; exit 1; }

scripts/fetch-data.sh
cargo build --release --locked -p kandong-linux

bin="$HOME/.local/bin/kandong"
share="${XDG_DATA_HOME:-$HOME/.local/share}"
# A running Kandong would go on answering with the old version.
if [[ -x "$bin" ]]; then "$bin" quit || true; fi
install -Dm755 target/release/kandong "$bin"
# Found relative to the program, so not in XDG_DATA_HOME.
install -Dm644 -t "$HOME/.local/share/kandong/Data" Data/cedict_ts.u8 Data/hsk.tsv Data/LXGWWenKaiLite-Regular.ttf
install -Dm644 assets/icon.png "$share/icons/hicolor/256x256/apps/com.tiencheng.kandong.png"
mkdir -p "$share/applications"
sed "s|@BIN@|$bin|" linux/kandong.desktop > "$share/applications/com.tiencheng.kandong.desktop"
update-desktop-database "$share/applications" 2>/dev/null || true
echo "Installed $bin"

if [[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]]; then
  echo "Shortcuts: Ctrl+Alt+L selection, Ctrl+Alt+S capture, Ctrl+Alt+V clipboard. Change them in Kandong's Settings."
else
  echo "Add shortcuts in your desktop's settings for: $bin selection, $bin capture, $bin clipboard"
fi
if ! command -v tesseract >/dev/null; then
  echo "To read pictures and screen captures: sudo apt install tesseract-ocr tesseract-ocr-chi-sim"
fi
# Adds the shortcuts and the icon in the top bar.
setsid -f "$bin" background >/dev/null 2>&1
