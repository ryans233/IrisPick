# FAQ

## Is IrisPick free and open source?

Yes. IrisPick is released under the MIT License (see [LICENSE](../LICENSE)).
Third-party components and design references are listed in
[CREDIT.md](../CREDIT.md), with the PaddleOCR model license shipped alongside
the OCR models.

## Does IrisPick upload my screenshots or text?

No. Capture, OCR, QR decoding and annotation all run locally on your machine.
IrisPick has no account or telemetry, and never uploads screenshots, recognized
text or clipboard content. The only runtime network request is the GitHub
release check: clicking **Check for updates** in **About** fetches the latest
release metadata from `api.github.com` to show a newer-version link, and the
startup check does the same once by default when
**Check for updates on startup** is enabled. Set
`IRISPICK_CHECK_UPDATES_ON_STARTUP=0` (or disable the setting) to skip the
startup check; clicking **Check for updates** in About still performs one
check. The request uses the standard `IrisPick/<version>` User-Agent and sends
no local data. The OCR models are local ONNX files. Build-time steps may
download files: `scripts/fetch-ocr-models.py`, the `ort` crate's
`download-binaries` feature in
default builds, and the Nix/AUR package recipes fetching models or ONNX
Runtime.

## Where are OCR models stored, and why does OCR fail?

Release packages include the pinned PP-OCRv6 small models under
`ocr/ppocrv6-small/`, in the macOS bundle at
`IrisPick.app/Contents/Resources/ocr/ppocrv6-small/`, and on Linux under
`<prefix>/share/irispick/ocr/ppocrv6-small/` or
`$XDG_DATA_HOME/irispick/ocr/ppocrv6-small/`. For a source build, run

```sh
python scripts/fetch-ocr-models.py
```

If OCR reports that the model directory is missing, run that script or set
`IRISPICK_OCR_MODEL_DIR` to a directory containing `det.onnx`, `rec.onnx` and
`dict.txt`. The model weights (`det.onnx`, `rec.onnx`) are not committed to
Git; the character dictionary `dict.txt` is bundled in the repository. See
[Building](building.md#fetch-ocr-models).

## Where are screenshots saved?

Quick save and auto save default to the Pictures folder under `IrisPick/`.
Windows uses the `FOLDERID_Pictures` Known Folder (which OneDrive or another
redirection can move away from `%USERPROFILE%\Pictures`); macOS uses
`~/Pictures/IrisPick`. Linux uses `$XDG_PICTURES_DIR/IrisPick`, checking the
environment and then `user-dirs.dirs` before falling back to
`~/Pictures/IrisPick`. Manual save opens a dialog there. Configure paths,
formats and templates in **Settings → Save**. See
[Settings](settings.md#save-policy).

## Why is the first screenshot slower than the next one?

The first capture pays for GPU device creation, render pipeline setup and
capture-session startup. After closing the overlay, IrisPick keeps resources
warm for `park_secs` (30 s by default) and can keep the render device for up to
five minutes. Linux closes the overlay window and can reuse the GPU device.
Portal captures open a new session and may reuse an existing grant.

To trade speed for lower memory use, set `park_secs` to `0` and disable
`d3d11_keep_gpu` / `wgpu_keep_gpu` in **Settings → Advanced → Keep Warm &
Cache**; `park_secs = 0` releases the overlay and capture session, while the
device caches still follow the keep-GPU toggles. The next screenshot recreates
what was released. See [Settings](settings.md#capture-and-performance).

## Which renderer does IrisPick use?

Linux uses wgpu/Vulkan and macOS uses wgpu/Metal. Windows release builds use
D3D11. In Windows builds with wgpu support, `--win-backend wgpu` selects
wgpu/DX12. IrisPick checks `--win-backend`, **Settings → Advanced → Backend**
(`RuntimeSettings.win_backend`) or `IRISPICK_WIN_BACKEND` at startup.
Changing the backend requires restarting the app.

## Why are HDR screenshots saved as sRGB images?

HDR is used while capturing and compositing; the overlay, annotations,
clipboard and exported files are 8-bit sRGB so they display consistently in
other apps. The default tone curve leaves SDR content unchanged (`#FFFFFF`
stays white). Use `H` on an HDR screenshot or **Settings → HDR** to adjust
the [tone curve](usage.md#hdr-and-the-tone-curve).

HDR capture is available on Windows, on Macs whose display reports EDR above
1.0 (verified on Apple Silicon; Intel Macs with HDR displays also qualify), and
on [compatible Wayland desktops](linux.md#capture-and-color). X11 uses SDR.
`IRISPICK_FORCE_SDR=1` forces the SDR path anywhere.

## Why is the HDR curve missing on an HDR display?

The desktop can send HDR video to the monitor while sharing an SDR image
with screenshot apps. On Wayland, compare **Display mode** and **Last capture**
in [Diagnostics](linux.md#diagnostics). If the frame is `Bgra8Srgb (SDR)`,
the toolbar hides the curve and exposure shortcuts. GPU zero-copy works
with SDR too.

## Why does macOS ask for permissions, or say IrisPick cannot capture?

macOS requires **Screen Recording** permission for capture and **Accessibility**
permission for window/UI element detection. Both are tied to the app's code
signature.

Release builds are ad-hoc signed, so macOS may ask you to confirm opening the
app the first time, and an update can require re-granting permissions. If a
permission toggle looks enabled but capture still fails, reset the stale grant:

```sh
tccutil reset ScreenCapture com.ryans233.irispick
```

Then relaunch IrisPick and allow access again. See
[Building](building.md#macos-bundle-and-permissions).

## Why did the window/UI element preview not appear?

On macOS, grant **Accessibility** permission to IrisPick. On Windows, element
detection uses `EnumWindows`, DWM bounds and MSAA accessibility by default;
optional UIA refinement may be enabled with `IRISPICK_WIN_UIA=1` or in
**Settings → Advanced**. Some apps expose only coarse accessibility trees;
`Tab` toggles detection and `Shift+Tab` enables window-only mode. See
[Usage](usage.md#element-detection).

On Linux, check **Settings → Advanced → Element Detection**. GNOME Wayland
needs the [IrisPick Shell extension](linux.md#window-and-control-detection)
for window geometry. On X11, IrisPick reads windows from the X server.
Press `Shift+Tab` to switch between whole windows and AT-SPI controls. If
only the window is detected, check whether the target application
[exposes its controls](linux.md#window-and-control-detection).

## A global hotkey does nothing

Another application may already own the same key combination. Change it in
**Settings → Hotkeys**, click **Apply** and restart IrisPick. Invalid or
conflicting combinations are rejected in the settings page; check the startup
log with `RUST_LOG=info` if needed.

On Linux, check that the resident app is running. X11 registers shortcuts
with the X server. Wayland requires portal approval or
[compositor keybindings](linux.md#compositor-keybinding-examples).

## How do I reset my settings?

Open **Settings → Manage** and use **Load from file** after saving a backup, or
restore individual pages with **Restore Defaults**. To reset everything, close
IrisPick and remove `settings.json` (and optionally `tonemap/app.json`) from the
app-data directory:

- Windows: `%APPDATA%\IrisPick`
- macOS: `~/Library/Application Support/IrisPick`
- Linux uses `$XDG_CONFIG_HOME/irispick` (default `~/.config/irispick`)

The directory can be relocated with `IRISPICK_CONFIG_DIR`. See
[Settings](settings.md#where-settings-live).

## Does Restore Last Pin survive restarting IrisPick?

No. **Restore Last Pin** reopens the last pin closed during the current app
run, at the cursor (global hotkey) or monitor centre (tray/menu). Pins are
in-memory; source screenshots or text should be saved if you need them later.

## How do I exit mouse-passthrough on a pin?

Press `P` again, or click the small control bar that remains visible while
passthrough is active. Passthrough opacity is configured separately under
**Settings → Pin**. See [Usage](usage.md#pins).

## Why are OCR boxes missing from my saved image?

OCR line boxes and text selection highlights are preview-only by design; they
are never drawn into copied or saved images. To capture recognized text, use
the copy controls in the OCR result window or the right-click menu. See
[Usage](usage.md#ocr-and-qr).

## Can I use IrisPick on Linux?

Yes. Both Wayland and X11 support screenshots, annotation, OCR and pins.
Start `irispick --daemon` and press `Alt+Shift+1` to take a screenshot.
Press `T` to pin the selection. On Wayland you may need to
approve screen access or configure shortcuts in your compositor.
See the [Linux support matrix](linux.md#window-manager-support-matrix) and
[installation guide](linux.md#installation).

## Where can I find diagnostics and benchmarks?

Command-line probes are documented in [Diagnostics](diagnostics.md). Setting
`RUST_LOG=info` prints lifecycle timing and configuration logs, including the
effective settings and `IRISPICK_*` overrides.
