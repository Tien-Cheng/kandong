#!/usr/bin/env bash
# Builds Kandong for Linux and installs it for this user, in ~/.local. On GNOME it also adds the
# shortcuts, unless --no-shortcuts is given; ones you have changed are kept.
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

if [[ "${1:-}" != "--no-shortcuts" && "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]]; then
  python3 -I - "$bin" <<'PY'
import ast, subprocess, sys
KEYS = "org.gnome.settings-daemon.plugins.media-keys"
FOLDER = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/"
def gsettings(*args):
    return subprocess.run(["gsettings", *args], check=True, capture_output=True, text=True).stdout.strip()
paths = ast.literal_eval(gsettings("get", KEYS, "custom-keybindings").removeprefix("@as "))
for command, name, binding in [
    ("selection", "Kandong: look up the selection", "<Control><Alt>l"),
    ("capture", "Kandong: capture a region", "<Control><Alt>s"),
    ("clipboard", "Kandong: look up the clipboard", "<Control><Alt>v"),
]:
    path = f"{FOLDER}kandong-{command}/"
    if path in paths:
        continue
    for key, value in [("name", name), ("command", f"{sys.argv[1]} {command}"), ("binding", binding)]:
        gsettings("set", f"{KEYS}.custom-keybinding:{path}", key, value)
    paths.append(path)
gsettings("set", KEYS, "custom-keybindings", str(paths))
PY
  echo "Shortcuts: Ctrl+Alt+L selection, Ctrl+Alt+S capture, Ctrl+Alt+V clipboard (Settings → Keyboard → Custom Shortcuts)"
else
  echo "Add shortcuts in your desktop's settings for: $bin selection, $bin capture, $bin clipboard"
fi
if ! command -v tesseract >/dev/null; then
  echo "To read pictures and screen captures: sudo apt install tesseract-ocr tesseract-ocr-chi-sim"
fi
