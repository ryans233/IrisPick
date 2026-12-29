#!/bin/sh
# Build, native packaging and headless Wayland checks on the Ubuntu runners.
set -eu
sudo apt-get update
sudo apt-get install -y \
    pkg-config cmake libwayland-dev libxkbcommon-dev libfontconfig1-dev \
    libgl1-mesa-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev \
    libpipewire-0.3-dev libclang-dev fontconfig fonts-noto-cjk \
    dpkg-dev rpm rpm2cpio cpio desktop-file-utils \
    dbus-daemon netcat-openbsd sway mesa-vulkan-drivers \
    xvfb xauth openbox x11-utils xdotool libxkbcommon-x11-0
