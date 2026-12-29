#!/bin/sh
# Build, native packaging and headless Wayland checks on the Ubuntu runners.
set -eu
sudo apt-get update
sudo apt-get install -y \
    pkg-config cmake libwayland-dev libxkbcommon-dev libfontconfig1-dev \
    libgl1-mesa-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev \
    libpipewire-0.3-dev libclang-dev fontconfig fonts-noto-cjk \
    dpkg-dev rpm rpm2cpio cpio desktop-file-utils \
    dbus-daemon libglib2.0-bin netcat-openbsd sway swaybg wtype mesa-vulkan-drivers zenity \
    xvfb xauth xfonts-base openbox x11-utils x11-xserver-utils xdotool libxkbcommon-x11-0
