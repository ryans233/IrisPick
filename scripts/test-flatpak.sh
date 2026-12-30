#!/usr/bin/env bash
# Build the Flatpak manifest and smoke-test the sandboxed app.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
manifest=packaging/flatpak/io.github.irispick.IrisPick.yml
builddir=${1:-target/flatpak-build}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export LC_ALL=C.UTF-8
app_id=io.github.irispick.IrisPick

flatpak-builder --force-clean --user --install "$builddir" "$manifest"

location=$(flatpak info --user --show-location "$app_id")
files="$location/files"
test -x "$files/bin/irispick"
test -f "$files/share/irispick/ocr/ppocrv6-small/det.onnx"
test -f "$files/share/irispick/ocr/ppocrv6-small/rec.onnx"
test -f "$files/share/irispick/ocr/ppocrv6-small/dict.txt"
test -f "$files/share/irispick/ocr/ppocrv6-small/PaddleOCR-LICENSE.txt"
test -f "$files/share/applications/$app_id.desktop"
test -f "$files/share/metainfo/$app_id.metainfo.xml"

# The manifest grants read/write access to the host autostart directory, so
# use it to pass the fixture image into the sandbox.
autostart_dir="$HOME/.config/autostart"
fixture="$autostart_dir/irispick-synthetic-ui.png"
mkdir -p "$autostart_dir"
cp "$root/crates/iris-ocr/tests/data/synthetic_ui.png" "$fixture"
timeout 120s flatpak run --env=IRISPICK_LANGUAGE=en-US --command=irispick "$app_id" \
    --ocr-probe --ocr-file "$fixture" > "$work/probe"
rm -f "$fixture"
grep -Fx 'model_dir: /app/share/irispick/ocr/ppocrv6-small' "$work/probe"
grep -E '^  [0-9.]+ +chars=.*IrisPick' "$work/probe"
grep -E '^  [0-9.]+ +chars=.*今天天气很好' "$work/probe"

# Headless diagnostics exercise the portal queries and degrade cleanly when
# no desktop session is available.
timeout 60s flatpak run --env=IRISPICK_LANGUAGE=en-US --command=irispick "$app_id" \
    --diagnostics-probe > "$work/diagnostics"
grep -E '^version: ' "$work/diagnostics"
grep -E '^session: ' "$work/diagnostics"
grep -E '^\[[a-z]+\] Global shortcuts: ' "$work/diagnostics"
grep -E '^\[[a-z]+\] Resident IPC: ' "$work/diagnostics"
