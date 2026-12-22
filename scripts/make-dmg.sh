#!/usr/bin/env bash
# Packages a built Kandong.app as the disk image new users download: the app, an Applications
# shortcut and the first-launch steps (scripts/dmg/make-background.swift draws them).
#   scripts/make-dmg.sh [path/to/Kandong.app] [output.dmg]
# Self-update and Homebrew use the zip instead. Needs Python 3.11+; opens no Finder windows.
set -euo pipefail
cd "$(dirname "$0")/.."

APP="${1:-build/Kandong.app}"
DMG="${2:-build/Kandong.dmg}"
[[ -d "$APP" ]] || { echo "$APP not found: run scripts/build-app.sh first" >&2; exit 1; }

tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
python3 -m venv "$tmp/venv"
"$tmp/venv/bin/pip" install --quiet --disable-pip-version-check --require-hashes -r scripts/dmg/requirements.txt
rm -f "$DMG"
# dmgbuild picks up background@2x.png itself.
"$tmp/venv/bin/dmgbuild" -s scripts/dmg/settings.py -D app="$APP" -D background=scripts/dmg/background.png Kandong "$DMG"
hdiutil verify -quiet "$DMG"
# The packaged copy must still carry a valid signature, or macOS calls the app damaged.
mkdir "$tmp/mnt"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$tmp/mnt" "$DMG"
status=0
codesign --verify --deep --strict "$tmp/mnt/$(basename "$APP")" || status=$?
hdiutil detach -quiet "$tmp/mnt"
[[ $status -eq 0 ]] || { echo "The app in $DMG has a broken signature" >&2; exit 1; }
echo "Built $DMG"
