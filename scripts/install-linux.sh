#!/bin/sh
# Build and install IrisPick into the current user's XDG directories.
set -eu
cd "$(dirname "$0")/.."

profile="${IRISPICK_PROFILE:-release}"
case "$profile" in
    release) cargo_args="--release" ;;
    debug) cargo_args="" ;;
    *)
        echo "IRISPICK_PROFILE must be release or debug" >&2
        exit 1
        ;;
esac

if [ -z "${IRISPICK_SKIP_BUILD:-}" ]; then
    # shellcheck disable=SC2086
    cargo build $cargo_args -p irispick
fi

binary="target/$profile/irispick"
if [ ! -x "$binary" ]; then
    echo "missing $binary; run without IRISPICK_SKIP_BUILD" >&2
    exit 1
fi

bin_dir="$HOME/.local/bin"
data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
config_home="${XDG_CONFIG_HOME:-$HOME/.config}"
desktop_id="io.github.irispick.IrisPick"

install -Dm755 "$binary" "$bin_dir/irispick"
desktop_path="$data_home/applications/$desktop_id.desktop"
install -d "$(dirname "$desktop_path")"
sed "s|^Exec=irispick$|Exec=$bin_dir/irispick|" \
    "crates/iris-platform-linux/assets/$desktop_id.desktop" > "$desktop_path"
chmod 644 "$desktop_path"
for size in 16 24 32 48 64 128 256 512; do
    install -Dm644 \
        "crates/iris-platform-linux/assets/icons/hicolor/${size}x${size}/apps/$desktop_id.png" \
        "$data_home/icons/hicolor/${size}x${size}/apps/$desktop_id.png"
done
install -Dm644 crates/iris-platform-linux/assets/irispick.service \
    "$config_home/systemd/user/irispick.service"
sed -i "s|/usr/bin/irispick|$bin_dir/irispick|" \
    "$config_home/systemd/user/irispick.service"

models="target/ocr-models/ppocrv6-small"
if [ -f "$models/det.onnx" ] && [ -f "$models/rec.onnx" ] && [ -f "$models/dict.txt" ]; then
    ocr_dir="$data_home/irispick/ocr/ppocrv6-small"
    install -Dm644 "$models/det.onnx" "$ocr_dir/det.onnx"
    install -Dm644 "$models/rec.onnx" "$ocr_dir/rec.onnx"
    install -Dm644 "$models/dict.txt" "$ocr_dir/dict.txt"
    if [ -f "$models/PaddleOCR-LICENSE.txt" ]; then
        install -Dm644 "$models/PaddleOCR-LICENSE.txt" "$ocr_dir/PaddleOCR-LICENSE.txt"
    fi
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data_home/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$data_home/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "installed $bin_dir/irispick"
echo "installed $desktop_path"
echo "installed icons under $data_home/icons/hicolor"
echo "run: systemctl --user daemon-reload && systemctl --user enable --now irispick.service"
