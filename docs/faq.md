# FAQ

## Is IrisPick free and open source?

Yes. IrisPick is released under the MIT License (see [LICENSE](../LICENSE)).
Third-party components and design references are listed in
[CREDIT.md](../CREDIT.md), with the PaddleOCR model license shipped alongside
the OCR models.

## Does IrisPick upload my screenshots or text?

No. Capture, OCR, QR decoding and annotation all run locally on your machine.
IrisPick has no account, telemetry or network upload. The OCR models are local
ONNX files; the only network access in the repository is the build-time
`scripts/fetch-ocr-models.py` downloader.

## Where are OCR models stored, and why does OCR fail?

Release packages include the pinned PP-OCRv6 small models under
`ocr/ppocrv6-small/`. Source builds fetch them with:

```sh
python scripts/fetch-ocr-models.py
```

If OCR reports that the model directory is missing, run that script or set
`IRISPICK_OCR_MODEL_DIR` to a directory containing `det.onnx`, `rec.onnx` and
`dict.txt`. Model files are not committed to Git. See
[Building](building.md#fetch-ocr-models).

## Where are screenshots saved?

Quick save and auto save default to the Pictures folder under
`IrisPick/` (`%USERPROFILE%\Pictures\IrisPick` on Windows,
`~/Pictures/IrisPick` on macOS). Manual save opens a dialog there. Paths,
formats and templates are configurable in **Settings → Save**; see
[Settings](settings.md#save-policy).

## Why is the first screenshot slower than the next one?

The first capture pays for GPU device creation, render pipeline setup and
capture-session startup. After closing the overlay, IrisPick keeps the window
and rendering resources warm for `park_secs` (30 s by default) and can keep the
render device for up to five minutes, so a repeat screenshot skips most of that
work.

To trade speed for lower memory use, set `park_secs` to `0`, or disable
`d3d11_keep_gpu` / `wgpu_keep_gpu` in **Settings → Advanced → Keep Warm &
Cache**. The next screenshot recreates what was released. See
[Settings](settings.md#capture-and-performance).

## Which renderer does IrisPick use?

On Windows the default release build uses D3D11. The optional `wgpu` build and
`--win-backend wgpu` use wgpu/DX12; macOS always uses wgpu/Metal. The choice is
made once at startup from `--win-backend`, **Settings → Advanced → Backend**
(`RuntimeSettings.win_backend`) or `IRISPICK_WIN_BACKEND`, in that order.
Changing it requires restarting the app. The published Windows release build is
D3D11-only.

## Why are HDR screenshots saved as sRGB images?

HDR is used while capturing and compositing; the overlay, annotations,
clipboard and exported files are 8-bit sRGB so they display consistently in
other apps. The default tone curve leaves SDR content unchanged (`#FFFFFF`
stays white). Use `H` in the overlay, or **Settings → HDR**, to adjust the
curve; see [Usage](usage.md#hdr-and-the-tone-curve).

HDR capture is available on Windows and Apple Silicon Macs. Intel Macs use SDR;
`IRISPICK_FORCE_SDR=1` forces the SDR path anywhere.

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

## A global hotkey does nothing

Another application may already own the same key combination. Change it in
**Settings → Hotkeys**, click **Apply** and restart IrisPick. Invalid or
conflicting combinations are rejected in the settings page; check the startup
log with `RUST_LOG=info` if needed.

## How do I reset my settings?

Open **Settings → Manage** and use **Load from file** after saving a backup, or
restore individual pages with **Restore Defaults**. To reset everything, close
IrisPick and remove `settings.json` (and optionally `tonemap/app.json`) from the
app-data directory:

- Windows: `%APPDATA%\IrisPick`
- macOS: `~/Library/Application Support/IrisPick`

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

Yes, on Linux Wayland sessions; see [Linux & Wayland](linux.md) for the
compositor support matrix, dependencies and setup. X11-only sessions are not
supported. Windows 10/11 and macOS 26+ use their native backends.

## Where can I find diagnostics and benchmarks?

Command-line probes are documented in [Diagnostics](diagnostics.md). Setting
`RUST_LOG=info` prints lifecycle timing and configuration logs, including the
effective settings and `IRISPICK_*` overrides.
