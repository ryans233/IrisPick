# Changelog

All notable changes to IrisPick are documented in this file. The format is
based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this
project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.1.0] - 2026-12-30

### Added

- **Linux support (Wayland and X11, x86_64 and aarch64)**:
  - Native capture through PipeWire ScreenCast and screenshot portals, wlroots
    ext-image-copy-capture/wlr-screencopy, KWin ScreenShot2, and X11
    RandR/GetImage.
  - HDR capture on GNOME and compatible Wayland compositors: PQ/BT.2020 and
    linear scRGB DMA-BUF import with GPU conversion and CPU fallback,
    EDID-based defaults, `IRISPICK_FORCE_SDR=1`, and KDE display mode versus
    captured frame encoding diagnostics.
  - Window and UI element detection for X11, Niri, Hyprland, Sway, KWin, and
    GNOME Wayland (consent-based user extension). Detection defaults to
    window-only; AT-SPI controls are opt-in or per-capture via `Shift+Tab`,
    activate accessibility on demand, and release those resources when no
    longer needed.
  - Desktop integration: XDG GlobalShortcuts portal, stored GNOME bindings and
    X11 passive grabs, persistent clipboard ownership, tray, startup
    integration, native pin menus (GNOME extension and layer-shell),
    single-instance IPC with `--daemon`, and a systemd user unit.
  - Linux packaging and docs: `.tar.gz`, `.deb` and `.rpm` for x86_64 and
    aarch64, Flatpak manifest, AUR recipes, Nix flake and Home Manager module,
    Linux install script, support matrix and verification docs.
- **Update checks**: `Check for updates` in About with checking, up-to-date,
  available-release and failure states (each About window starts fresh);
  background check on startup (on by default) with OS notifications on Windows,
  macOS and Linux; `IRISPICK_CHECK_UPDATES_ON_STARTUP=0` disables the startup
  request. The GitHub release check is the only runtime network request.
- **System Diagnostics**: Settings → System → Diagnostics on Windows, macOS
  and Linux with version, platform/session summary, capability rows, refresh,
  and copy-to-clipboard for bug reports; macOS permission guidance and actions.
  `--diagnostics-probe` exposes the same report on the command line.
- **Color picker formats**: choose up to eight formats in Settings with output
  previews (`rgb`, `bgr`, `hex`, `#hex`, `HEX`, `#HEX`, `hsv`, `hsl`);
  uppercase and lowercase hex are distinct entries. Existing six-slot settings
  files are migrated automatically.
- **Save format menus**: the Save button's corner menu and pin Save as
  submenus choose a temporary format and retarget the filename suffix before
  the native dialog opens; typed supported extensions are still honored.

### Changed

- Manual saves open one native dialog using the configured format and a
  matching suffix; all supported image extensions share a single filter.
- SDR frames hide the HDR curve button, panel and exposure/HDR shortcut hints,
  even on HDR displays; `--capture-probe` reports capture mode and unmodified
  SDR colors.
- Settings and About window sizes use logical points for consistent HiDPI
  placement. Platform-specific settings cards appear only on their platform
  (Windows UIA refinement on Windows; Linux element detection and AT-SPI on
  Linux).
- Existing pins refresh their save settings when settings are applied.
- Image pins keep their native pixel grid at 100% zoom (no dithering) across
  window-size rounding.
- Global hotkey recording accepts modifier combinations.
- macOS HDR capture is selected when the display reports EDR above 1.0
  (including Intel Macs with EDR-capable displays).

### Fixed

- macOS: fixed stuck selection resize after quick-select; gave the menu-bar
  status item a stable accessibility identity; moved update notifications to
  UserNotifications; reused frame bytes for the overlay cover and bounded HDR
  preview readback.
- Linux: preserved X11 hotkey grabs across unrelated keymap edits; kept X11
  pins open when Escape dismissed a native menu; aligned AT-SPI controls with
  scaled client and surface bounds; fixed GNOME pin anchor placement, KWin
  stacking order for visible window detection, Plasma fractional-scale pin
  restore, GNOME/Sway HiDPI geometry, Fedora CJK variable font loading, portal
  app id, Linux OCR data-dir model discovery, and wgpu simple-window resize
  without a `Resized` event.
- Linux capture hardening: bounded Wayland sync waits, closed PipeWire sessions,
  bounded D-Bus/fd/read paths, capture worker timeouts and shutdown, private
  per-UID fallback IPC sockets, and desktop entry `Exec=` path escaping.
- Shared capture: frame producers can prevent a second capture session and
  keep their retry policy for both resident and standalone overlays.
- GNOME pin menus dismiss on outside clicks and Escape.

### Internal

- Added the `iris-update` crate with atomic update state, capped GitHub release
  response bodies and shared release parsing.
- Tightened platform seams: platform-resolved capabilities, `iris-native`
  selection, `iris-render-api` simple-window host, and Linux adapter layout;
  documented architecture, diagnostics and the Linux verification matrix.
- Expanded tests and CI for Linux packaging/desktop checks, aarch64 builds,
  Flatpak smoke tests, save-dialog helpers, color format migration and update
  parsing.

## [1.0.0] - 2026-12-25

Initial release.

[Unreleased]: https://github.com/ryans233/IrisPick/compare/v1.1.0...HEAD
[1.1.0]: https://github.com/ryans233/IrisPick/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/ryans233/IrisPick/releases/tag/v1.0.0
