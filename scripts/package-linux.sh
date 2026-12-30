#!/usr/bin/env bash
# Package a previously built native binary with the pinned OCR models.
set -euo pipefail
cd "$(dirname "$0")/.."
version=${1:-}
version=${version#v}
binary=${2:-target/release/irispick}
if [[ ! $version =~ ^[0-9]+(\.[0-9]+)*([-+][0-9A-Za-z.+-]+)?$ ]]; then
    echo "usage: scripts/package-linux.sh VERSION [BINARY]" >&2
    exit 1
fi
if [[ ! -x $binary ]]; then
    echo "expected a Linux executable at $binary" >&2
    exit 1
fi
file_info=$(LC_ALL=C file -b "$binary" 2>/dev/null || true)
case $file_info in
    'ELF 64-bit'*x86-64*)
        arch=x86_64
        deb_arch=amd64
        rpm_arch=x86_64
        ;;
    'ELF 64-bit'*aarch64*|'ELF 64-bit'*AArch64*)
        arch=aarch64
        deb_arch=arm64
        rpm_arch=aarch64
        ;;
    *)
        echo "expected an x86_64 or aarch64 Linux executable at $binary (found: $file_info)" >&2
        exit 1
        ;;
esac
python3 scripts/fetch-ocr-models.py --check
dist="$PWD/target/linux-dist"
name="IrisPick-v$version-linux-$arch"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
prefix="$work/$name/usr"
assets=crates/iris-platform-linux/assets
desktop_id=io.github.irispick.IrisPick
mkdir -p "$dist" "$prefix/share/licenses/irispick" "$prefix/share/irispick/ocr/ppocrv6-small"
install -Dm755 "$binary" "$prefix/bin/irispick"
strip --strip-debug "$prefix/bin/irispick"
install -Dm644 "$assets/$desktop_id.desktop" "$prefix/share/applications/$desktop_id.desktop"
install -Dm644 "$assets/irispick.service" "$prefix/lib/systemd/user/irispick.service"
for size in 16 24 32 48 64 128 256 512; do
    icon="icons/hicolor/${size}x${size}/apps/$desktop_id.png"
    install -Dm644 "$assets/$icon" "$prefix/share/$icon"
done
install -m644 LICENSE CREDIT.md crates/iris-fonts/assets/LICENSE-tabler-icons.txt \
    "$prefix/share/licenses/irispick/"
install -m644 target/ocr-models/ppocrv6-small/{det.onnx,rec.onnx,dict.txt,PaddleOCR-LICENSE.txt} \
    "$prefix/share/irispick/ocr/ppocrv6-small/"

install -m755 scripts/install-linux.sh "$work/$name/install-linux.sh"
tar --owner=0 --group=0 -C "$work" -czf "$dist/$name.tar.gz" "$name"

# Keep prereleases ordered below the final version in both package managers.
pkg_version=${version//-/\~}
# dpkg-shlibdeps resolves the actual libc, C++ and PipeWire ABI requirements.
# Vulkan and keyboard libraries can also be opened at runtime.
mkdir -p "$work/deb/DEBIAN" "$work/debian"
cp -a "$prefix" "$work/deb/usr"
cat > "$work/debian/control" <<CONTROL
Source: irispick

Package: irispick
Architecture: $deb_arch
CONTROL
deps=$(cd "$work" && dpkg-shlibdeps -O -edeb/usr/bin/irispick)
cat > "$work/deb/DEBIAN/control" <<CONTROL
Package: irispick
Version: $pkg_version-1
Architecture: $deb_arch
Maintainer: IrisPick contributors <noreply@github.com>
Homepage: https://github.com/ryans233/IrisPick
Depends: ${deps#shlibs:Depends=}, libvulkan1, libxkbcommon0, libwayland-client0, fontconfig, hicolor-icon-theme,
 libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libxkbcommon-x11-0, zenity
Recommends: xdg-desktop-portal, fonts-noto-cjk
Description: Wayland and X11 screenshot, annotation and offline OCR tool
CONTROL
dpkg-deb --root-owner-group --build "$work/deb" "$dist/$name.deb"

rpmbuild -bb --define "_topdir $work/rpmbuild" --define "iris_prefix $prefix" \
    --define "iris_version $pkg_version" --define "iris_arch $rpm_arch" \
    --target "$rpm_arch" packaging/linux/irispick.spec
cp "$work/rpmbuild/RPMS/$rpm_arch/irispick-$pkg_version-1.$rpm_arch.rpm" "$dist/$name.rpm"
echo "Linux packages written to $dist"
