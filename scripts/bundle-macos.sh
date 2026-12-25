#!/bin/sh
# Build a minimal IrisPick.app.
#
# TCC (Screen Recording / Accessibility) pins each grant to the app's code
# requirement at the moment permission was granted. An ad-hoc signature
# produces a requirement tied to the binary's cdhash, which changes on every
# rebuild — so macOS shows the toggle as ON but silently denies capture.
# Signing with a real identity (stable identifier + certificate chain) avoids
# that. Set CODESIGN_IDENTITY=- to force ad-hoc (expect re-authorization).
set -eu
cd "$(dirname "$0")/.."

cargo build --release -p irispick

app="${1:-target/IrisPick.app}"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/irispick "$app/Contents/MacOS/irispick"
cp apps/irispick/Info.plist "$app/Contents/Info.plist"
cp apps/irispick/assets/IrisPick.icns "$app/Contents/Resources/IrisPick.icns"
cp LICENSE "$app/Contents/Resources/LICENSE"
cp CREDIT.md "$app/Contents/Resources/CREDIT.md"
cp crates/iris-fonts/assets/LICENSE-tabler-icons.txt "$app/Contents/Resources/LICENSE-tabler-icons.txt"
chmod 755 "$app/Contents/MacOS/irispick"
printf 'APPL????' > "$app/Contents/PkgInfo"

ocr_models="target/ocr-models/ppocrv6-small"
if [ ! -f "$ocr_models/det.onnx" ] || [ ! -f "$ocr_models/rec.onnx" ] || [ ! -f "$ocr_models/dict.txt" ]; then
    echo "OCR models missing; run: python3 scripts/fetch-ocr-models.py" >&2
    exit 1
fi
mkdir -p "$app/Contents/Resources/ocr/ppocrv6-small"
cp "$ocr_models/det.onnx" "$ocr_models/rec.onnx" "$ocr_models/dict.txt" \
    "$app/Contents/Resources/ocr/ppocrv6-small/"
if [ -f "$ocr_models/PaddleOCR-LICENSE.txt" ]; then
    cp "$ocr_models/PaddleOCR-LICENSE.txt" "$app/Contents/Resources/ocr/ppocrv6-small/"
fi

# Default to a real signing identity so the TCC grant survives rebuilds.
# CODESIGN_IDENTITY=- keeps the old ad-hoc behaviour for local experiments.
if [ -z "${CODESIGN_IDENTITY:-}" ]; then
    identity=$(security find-identity -v -p codesigning 2>/dev/null \
        | awk '/^[ ]*[0-9]+\)/ {sub(/^[ ]*[0-9]+\) /, ""); sub(/ ".*/, ""); print; exit}')
    if [ -z "$identity" ]; then
        echo "no code-signing identity found; set CODESIGN_IDENTITY or import a certificate" >&2
        exit 1
    fi
else
    identity="$CODESIGN_IDENTITY"
fi

if [ "$identity" = "-" ]; then
    codesign --force --sign - "$app"
else
    codesign --force --options runtime --timestamp --sign "$identity" "$app"
fi

echo "built $app"
