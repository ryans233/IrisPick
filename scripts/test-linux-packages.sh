#!/usr/bin/env bash
# Exercise the shipped files without installing system packages on the runner.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
arch=${2:-$(uname -m)}
case $arch in
    x86_64|amd64) arch=x86_64 deb_arch=amd64 ;;
    aarch64|arm64) arch=aarch64 deb_arch=arm64 ;;
    *)
        echo "unsupported architecture: $arch" >&2
        exit 1
        ;;
esac
name="IrisPick-v${1#v}-linux-$arch"
pkg="$root/target/linux-dist/$name"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work/home" XDG_RUNTIME_DIR="$work/runtime" XDG_CONFIG_HOME="$work/config"
export XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache"
unset IRISPICK_OCR_MODEL_DIR
mkdir -p "$HOME" "$work/rpm"
mkdir -m700 "$XDG_RUNTIME_DIR"
cd "$work"
tar -xzf "$pkg.tar.gz"
dpkg-deb --extract "$pkg.deb" deb
test "$(dpkg-deb -f "$pkg.deb" Architecture)" = "$deb_arch"
test "$(rpm -qp --qf '%{ARCH}' "$pkg.rpm")" = "$arch"
rpm -qp --requires "$pkg.rpm"
(cd rpm && rpm2cpio "$pkg.rpm" | cpio -id --quiet --no-absolute-filenames)
"./$name/install-linux.sh"

verify_install() {
    local binary=$1 data=$2 unit=$3
    local desktop_id=io.github.irispick.IrisPick
    local models="$data/irispick/ocr/ppocrv6-small"
    test -x "$binary"
    desktop-file-validate "$data/applications/$desktop_id.desktop"
    grep -q '^X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2$' "$data/applications/$desktop_id.desktop"
    grep -q '^ExecStart=.*irispick.* --daemon$' "$unit"
    for size in 16 24 32 48 64 128 256 512; do
        test -s "$data/icons/hicolor/${size}x${size}/apps/$desktop_id.png"
    done
    for file in LICENSE CREDIT.md LICENSE-tabler-icons.txt; do
        test -s "$data/licenses/irispick/$file"
    done
    test -s "$models/PaddleOCR-LICENSE.txt"
    python3 "$root/scripts/fetch-ocr-models.py" --dest "$models" --check
    timeout 90s "$binary" --ocr-probe --ocr-file "$root/crates/iris-ocr/tests/data/synthetic_ui.png" > probe.txt
    grep -Fx "model_dir: $models" probe.txt
    grep -E '^  [0-9.]+ +chars=.*IrisPick' probe.txt
    grep -E '^  [0-9.]+ +chars=.*今天天气很好' probe.txt
}

for path in "$name" deb rpm; do
    prefix="$work/$path/usr"
    verify_install "$prefix/bin/irispick" "$prefix/share" "$prefix/lib/systemd/user/irispick.service"
done
binary="$HOME/.local/bin/irispick"
service="$XDG_CONFIG_HOME/systemd/user/irispick.service"
verify_install "$binary" "$XDG_DATA_HOME" "$service"
grep -Fx "Exec=\"$binary\"" "$XDG_DATA_HOME/applications/io.github.irispick.IrisPick.desktop"
grep -Fx "ExecStart=\"$binary\" --daemon" "$service"
systemd-analyze --user --man=no verify "$service"
(
    # Exercise the key-file, Exec argument and systemd escaping rules separately.
    export HOME="$work/home & | %U \"name\" \$cash \`tick\` \\test"
    export XDG_CONFIG_HOME="$work/quoted-config" XDG_DATA_HOME="$work/quoted-data"
    "./$name/install-linux.sh"
    unit="$XDG_CONFIG_HOME/systemd/user/irispick.service"
    verify_install "$HOME/.local/bin/irispick" "$XDG_DATA_HOME" "$unit"
    systemd-analyze --user --man=no verify "$unit"
    dbus-run-session -- xvfb-run -a "$root/scripts/test-linux-desktop.sh" \
        "$HOME/.local/bin/irispick" "$XDG_DATA_HOME/applications/io.github.irispick.IrisPick.desktop"
)
dbus-run-session -- "$root/scripts/test-linux-wayland.sh" "$binary"
dbus-run-session -- xvfb-run -a -s '-screen 0 1280x720x24' \
    "$root/scripts/test-linux-x11.sh" "$binary"
