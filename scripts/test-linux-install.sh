#!/usr/bin/env bash
# BuildKit gives the package manager a disposable root and the probes no network.
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${2:-$(uname -m)}
case $arch in
    x86_64|amd64) arch=x86_64 docker_arch=amd64 ;;
    aarch64|arm64) arch=aarch64 docker_arch=arm64 ;;
    *)
        echo "unsupported architecture: $arch" >&2
        exit 1
        ;;
esac
name="target/linux-dist/IrisPick-v${1#v}-linux-$arch"
context=$(mktemp -d)
trap 'rm -rf "$context"' EXIT
cp crates/iris-ocr/tests/data/synthetic_ui.png scripts/test-linux-desktop.sh "$context"
cp packaging/linux/install.Dockerfile "$context/Dockerfile"

# Match the Ubuntu builder's ABI. Only the package under test and the test
# files enter the build context, never local builds or model caches.
ubuntu=24.04
if [[ -r /etc/os-release ]] && grep -Eq '^ID="?ubuntu"?$' /etc/os-release; then
    ubuntu=$(sed -En 's/^VERSION_ID="?([0-9]+\.[0-9]+)"?$/\1/p' /etc/os-release)
fi
for format in deb rpm; do
    case $format in
        deb) base="ubuntu:$ubuntu" ;;
        rpm) base=fedora:44 ;;
    esac
    cp "$name.$format" "$context/irispick.$format"
    DOCKER_BUILDKIT=1 docker build --no-cache --progress=plain --platform="linux/$docker_arch" \
        --build-arg BASE="$base" --build-arg FORMAT="$format" "$context"
    rm "$context/irispick.$format"
done
