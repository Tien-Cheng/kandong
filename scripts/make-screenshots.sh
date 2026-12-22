#!/usr/bin/env bash
# Regenerates the README's pictures in docs/images from the app's own views (PanelSnapshots.swift),
# offscreen: no windows, and your settings, Workspace and History aren't touched.
# Run it after changing the Result panel's look and commit the results.
set -euo pipefail
cd "$(dirname "$0")/.."

./scripts/fetch-data.sh
swift build --product Kandong
"$(swift build --show-bin-path)/Kandong" --render-readme docs/images
