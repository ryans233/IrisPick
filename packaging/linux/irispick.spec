Name: irispick
Version: %{iris_version}
Release: 1
Summary: Wayland and X11 screenshot, annotation and offline OCR tool
License: MIT AND Apache-2.0
URL: https://github.com/ryans233/IrisPick
%{!?iris_arch:%global iris_arch %{_target_cpu}}
ExclusiveArch: %{iris_arch}
Requires: libvulkan.so.1()(64bit), libxkbcommon.so.0()(64bit), libwayland-client.so.0()(64bit)
Requires: libX11.so.6()(64bit), libX11-xcb.so.1()(64bit), libXcursor.so.1()(64bit)
Requires: libXi.so.6()(64bit), libXrandr.so.2()(64bit), libxkbcommon-x11.so.0()(64bit)
Requires: fontconfig, hicolor-icon-theme, zenity
Recommends: xdg-desktop-portal

%description
Capture, annotate, recognize text and pin images on Wayland and X11 desktops.

%install
mkdir -p "%{buildroot}/usr"
cp -a "%{iris_prefix}/." "%{buildroot}/usr/"

%files
/usr/bin/irispick
/usr/lib/systemd/user/irispick.service
/usr/share/applications/io.github.irispick.IrisPick.desktop
/usr/share/icons/hicolor/*/apps/io.github.irispick.IrisPick.png
/usr/share/irispick
/usr/share/licenses/irispick
