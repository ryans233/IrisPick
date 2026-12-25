#!/bin/sh
# Release build + macOS .app bundle + replace the locally installed /Applications/IrisPick.app.
set -eu
cd "$(dirname "$0")/.."

app="target/IrisPick.app"
dest="/Applications/IrisPick.app"

# 1. Release build + bundle + sign (uses scripts/bundle-macos.sh, which picks
#    a signing identity so TCC grants survive rebuilds).
sh scripts/bundle-macos.sh "$app"

# 2. Stop the running installed instance so the binary can be replaced.
pkill -x irispick 2>/dev/null || true
i=0
while pgrep -x irispick >/dev/null 2>&1; do
    i=$((i + 1))
    if [ "$i" -ge 50 ]; then
        pkill -9 -x irispick 2>/dev/null || true
        break
    fi
    sleep 0.1
done

# 3. Install over the existing app (ditto preserves bundle metadata/signature).
rm -rf "$dest"
ditto "$app" "$dest"
codesign --verify --deep --strict --verbose=2 "$dest"

echo "installed $dest"
