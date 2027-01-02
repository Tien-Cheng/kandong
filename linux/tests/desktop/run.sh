#!/usr/bin/env bash
# Drives Kandong in a GNOME session of its own: headless, with its own home folder, settings and D-Bus,
# so nothing it does reaches the real desktop.
#
#   linux/tests/desktop/run.sh SCENARIO.py [OUTPUT_FOLDER]     (see drive.py and smoke.py)
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"; cd "$here/../../.."
scenario="$(realpath "$1")"; out="${2:-build/desktop}"; mkdir -p "$out"; out="$(realpath "$out")"
# A socket's path must be short, so not in the repository.
run="$(mktemp -d "$XDG_RUNTIME_DIR/kandong-test.XXXXXX")"
# The document portal's folder there is a mount, which goes a moment after the session does.
trap 'for _ in 1 2 3 4 5 6; do rm -rf "$run" 2>/dev/null && break; sleep .5; done' EXIT
mkdir -p "$run/home/.config/kandong" "$run/rt" "$run/bin"; chmod 700 "$run/rt"
# The real keyring belongs to the real session: this one is a file.
cp "$here/secret-tool" "$run/bin/"
export KANDONG_REPO="$PWD" KANDONG_OUT="$out" KANDONG_TEST_HOME="$run/home"
export KANDONG_BIN="${KANDONG_BIN:-$(realpath "${CARGO_TARGET_DIR:-target}")/debug/kandong}"
unset DISPLAY DBUS_SESSION_BUS_ADDRESS OPENROUTER_API_KEY ANTHROPIC_API_KEY OPENAI_API_KEY KANDONG_API_KEY
export HOME="$run/home" XDG_CONFIG_HOME="$run/home/.config" XDG_DATA_HOME="$run/home/.local/share" XDG_CACHE_HOME="$run/home/.cache" \
  XDG_STATE_HOME="$run/home/.state" XDG_RUNTIME_DIR="$run/rt" XDG_CURRENT_DESKTOP=GNOME XDG_SESSION_TYPE=wayland GIO_USE_VFS=local \
  PATH="$run/bin:$PATH" PYTHONPATH="$here"
timeout "${KANDONG_TIMEOUT:-90}" dbus-run-session -- bash -c '
  gnome-shell --headless --unsafe-mode --virtual-monitor 1280x900 --wayland-display kd-0 >"$KANDONG_OUT/shell.log" 2>&1 & shell=$!
  export WAYLAND_DISPLAY=kd-0
  for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/kd-0" ] && break; sleep .1; done
  dbus-update-activation-environment WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_RUNTIME_DIR HOME PATH
  python3 "$1"; code=$?
  kill $shell; wait $shell 2>/dev/null; exit $code' _ "$scenario" 2> >(grep -vE "^dbus-|portal|Gdk-Message|evolution|edbus|goa-|SpiReg|calendar-server|^$|keyring" >&2)
