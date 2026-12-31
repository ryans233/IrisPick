# IrisPick

[简体中文](README.zh-CN.md)

IrisPick is a screenshot, annotation and OCR tool for Windows, macOS 26+ and
Linux (Wayland and X11).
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

When the desktop delivers an HDR frame, press `H` or click the sliders button
to adjust the live HDR to SDR preview. Save curves for later shots. For SDR
frames the toolbar hides the curve button, even on an HDR display.

Default settings leave SDR content unchanged — normal white stays white — and
all copied or saved images are standard sRGB files. HDR capture is available on
Windows, Macs whose display reports EDR above 1.0 (verified on Apple Silicon),
and [compatible Wayland desktops](docs/linux.md#capture-and-color).

### Local OCR, directly on the screenshot

OCR runs entirely on your machine using a local PP-OCRv6 model. OCR itself
needs no account or network connection, and the models are included in the
release downloads. IrisPick's only runtime network use is the GitHub release
check for app updates.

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
- **Linux** supports Wayland and X11 on x86_64 and aarch64. Install the `.deb`
  or `.rpm` for your architecture, or extract the `.tar.gz` and run
  `./install-linux.sh`; a Flatpak manifest is also included. Launch `irispick`
  and press `Alt+Shift+1` to capture. See the [Linux guide](docs/linux.md) for
  desktop permissions, manual shortcuts, Flatpak, NixOS and Arch Linux.

`Esc` closes the overlay and returns IrisPick to the tray. OCR models ship with
the release packages, so there is no separate download or setup step.

Building from source is documented in [docs/building.md](docs/building.md);
you do not need a Rust toolchain to use the release builds.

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
- [Changelog](CHANGELOG.md): release history
- [Linux support matrix](docs/linux.md#window-manager-support-matrix) and
  [installation guide](docs/linux.md#installation)
- [Credits](CREDIT.md): third-party components

## License

IrisPick is released under the MIT License. See [LICENSE](LICENSE) for the
license text and [CREDIT.md](CREDIT.md) for third-party component notices.
