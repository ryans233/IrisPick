# IrisPick

[简体中文](README.zh-CN.md)

IrisPick is a screenshot, annotation and OCR tool for Windows, macOS 26+ and
Linux (Wayland).
It sits in the system tray or menu bar and opens an overlay over the monitor
you're capturing, so you can crop, mark things up, copy text out of the image
or turn the shot into a floating pin without opening another app.

## What it does well

### Fast repeat screenshots

IrisPick is designed for taking several screenshots in a row. It starts idle in
the tray and prepares what it can in the background so the first capture is
responsive.

After you close the overlay, IrisPick keeps its rendering setup warm for 30
seconds by default, and on Windows the capture session as well, so the next
screenshot skips most of the startup work. A few seconds into that window,
large GPU buffers and textures are released to reduce memory use. When the
warm window expires, the capture session is closed and the remaining GPU
memory is freed after at most five minutes. The timings are adjustable, so you
can choose between faster repeat screenshots and lower resource usage.

### HDR capture with a live tone curve

On an HDR display IrisPick captures the full HDR range and converts it to a
standard image for the overlay and exports. Press `H` or click the sliders
button to open the HDR curve panel on the frozen screenshot: adjust paper
white, peak brightness, exposure, highlight knee/shoulder, shadow toe and
contrast. The preview updates live, and curves can be saved and reloaded for
later shots.

Default settings leave SDR content unchanged — normal white stays white — and
all copied or saved images are standard sRGB files. HDR capture is available on
Windows, on Apple Silicon Macs, and on Linux GNOME sessions (via the ScreenCast
portal).

### Local OCR, directly on the screenshot

OCR runs entirely on your machine using a local PP-OCRv6 model. No account or
network connection is needed, and the models are included in the release
downloads.

After recognition, blue boxes appear over the recognized lines in the
screenshot. Drag to select characters, double-click to select a word, or
triple-click to select a line. Right-click inside the boxes to copy the
selected text or select all recognized text. The OCR button stays active
while you select text, and both the inline boxes and the result window give
you copy controls. OCR boxes and highlights are preview-only:
they are never drawn into exported images. Switching to another tool removes
the OCR overlays while keeping the current screenshot selection.

### Annotation, element detection and pins

The overlay includes rectangles, ellipses, spotlight, arrows, polylines,
pencil, highlighter, text, serial numbers, mosaic, blur, solid fill and
eraser, with undo/redo, movable/resizable annotations and a magnifier/color
picker. Screenshot regions can also be pinned as floating windows that support
zoom, opacity, mouse pass-through, image edits and saving.

Window and UI element detection is available from the overlay: hover over a
window or control and click to crop it. On macOS, allow Accessibility
permission for this feature.

## Quick start

The easiest way to install IrisPick is to download a build from
[GitHub Releases](https://github.com/ryans233/IrisPick/releases/latest).

- **Windows:** download `IrisPick-<version>-windows-x64.zip`, extract it and
  run `irispick.exe`. IrisPick lives in the system tray. Press `F1` to take a
  screenshot of the monitor under the cursor.
- **macOS 26+:** download `IrisPick-<version>-macos-*.dmg`, open it and drag
  `IrisPick.app` into Applications. On first capture macOS asks for Screen
  Recording permission; window detection additionally asks for Accessibility
  permission. The menu bar item shows IrisPick; press `⌥⇧1` to capture the
  monitor under the cursor. Release builds are ad-hoc signed, so macOS may ask
  you to confirm opening the app.

- **Linux (Wayland):** install via the Nix flake (`homeManagerModules.default`),
  Arch Linux `packaging/aur/PKGBUILD`, or `scripts/install-linux.sh` for a
  local user install; see [Linux (Wayland) usage](#linux-wayland-usage) below
  and [docs/linux.md](docs/linux.md).

`Esc` closes the overlay and returns IrisPick to the tray. OCR models ship with
the release packages, so there is no separate download or setup step.

Building from source is documented in [docs/building.md](docs/building.md);
you do not need a Rust toolchain to use the release builds.

## Linux (Wayland) usage

IrisPick automatically detects the running compositor/WM and enables matching
enhancements without requiring manual window rules. Open **Settings → System →
Diagnostics** (or run `irispick --diagnostics-probe`) to see the detected
platform, session, compositor and which enhancements are active or running in
fallback mode.

| WM | Capture | Zero-copy | Monitor / cursor | Element detection | Pin float & placement |
| --- | --- | --- | --- | --- | --- |
| **Niri** | `ext-image-copy-capture-v1` | Vulkan DMA-BUF | `FocusedOutput` (monitor only) | Windows (recent Niri) | Auto-float + move IPC |
| **Hyprland** | `wlr-screencopy` | Vulkan DMA-BUF | `j/cursorpos` | Windows + layers | `windowrulev2` + move |
| **Sway** | `ext` / `wlr-screencopy` | Vulkan DMA-BUF | `GET_OUTPUTS` (monitor only) | Windows + containers | `for_window` + logical move |
| **KWin (KDE)** | `ScreenShot2` → Portal | Portal fallback | KWin Scripting | Current desktop/activity | KWin `keepAbove` / move |
| **Other Wayland** | `xdg-desktop-portal` | CPU fallback | Primary output | Manual selection | Compositor rules |

- **Wayland only:** X11 sessions are not supported. Portal ScreenCast capture
  uses native PipeWire (GStreamer `pipewiresrc` is only a fallback); global
  hotkeys need a `GlobalShortcuts` portal backend (GNOME, KDE Plasma) — otherwise
  bind keys in your compositor config. See [docs/linux.md](docs/linux.md).
- **NixOS (Home Manager):** import `inputs.irispick.homeManagerModules.default`
  and set `services.irispick.enable = true;` to install the self-contained
  package (bundled PP-OCRv6 models + `.desktop` + icons) and run the resident
  user `systemd` daemon under `graphical-session.target`.
- **Arch Linux (AUR / `makepkg`):** build and install with
  `cd packaging/aur && makepkg -si`, then run
  `systemctl --user enable --now irispick.service`.
- **Keybindings:** invoke `irispick` to wake the warm daemon over
  `$XDG_RUNTIME_DIR/irispick.sock`, or send `pin-clipboard` / `restore-pin` /
  `toggle-pins` / `settings` to the socket. See [docs/linux.md](docs/linux.md)
  for ready-to-paste Niri, Hyprland, Sway and KDE snippets.

## Documentation

- [Usage](docs/usage.md): hotkeys, overlay tools, OCR, curve panel, pins and
  element detection
- [Settings](docs/settings.md): all settings, save templates and environment
  variables
- [FAQ](docs/faq.md): permissions, OCR models, HDR, renderer and troubleshooting
- [Building](docs/building.md): source builds, release packaging, macOS signing
  and permissions
- [Architecture](docs/architecture.md): module boundaries, renderers, HDR
  pipeline, warm caching and OCR internals
- [Diagnostics](docs/diagnostics.md): command-line probes, logs and backend
  comparisons
- [Linux & Wayland](docs/linux.md): WM matrix, NixOS/Arch setup, systemd daemon
  and keybinding snippets
- [Credits](CREDIT.md): third-party components

## License

IrisPick is released under the MIT License. See [LICENSE](LICENSE) for the
license text and [CREDIT.md](CREDIT.md) for third-party component notices.
