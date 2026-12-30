# Diagnostics and probes

All probes are self-contained CLI entry points and exit without opening the
resident app unless noted. Exceptions: on Linux, `--about` and `--settings`
forward to a running resident instance when one exists, and
`--diagnostics-probe` queries the live resident over IPC when a daemon is
running; otherwise they run standalone and still exit on their own.

```sh
# Adapters, surface formats, colour spaces, HDR display metadata
cargo run -p irispick -- --hdr-probe

# Detected platform, session, compositor and active runtime capabilities
cargo run -p irispick -- --diagnostics-probe

# Capture the cursor monitor and print format/stride/centre pixel + curve
cargo run -p irispick -- --capture-probe
cargo run -p irispick -- --capture-probe --at-x 600 --at-y 401
cargo run -p irispick -- --capture-probe --repeat 5

# Capture via the shared-texture path and import into wgpu (requires the
# default wgpu-backend feature; on macOS, Screen Recording permission)
cargo run -p irispick -- --zero-copy-probe

# Detect the window/UI element under the cursor or an explicit physical pixel
cargo run -p irispick -- --ui-element-probe
cargo run -p irispick -- --ui-element-probe --at-x 600 --at-y 401
cargo run -p irispick -- --ui-element-probe --element-query parent --element-steps 8

# Linux control refinement (the probe uses environment variables for preferences)
IRISPICK_LINUX_ATSPI=1 cargo run -p irispick -- --ui-element-probe

# Effective tone-map settings, app curve path, and existence of app.json
cargo run -p irispick -- --tonemap
cargo run -p irispick -- --save-tonemap

# Seed a demo annotation on a synthetic overlay for pipeline verification
cargo run -p irispick -- --overlay --synthetic-frame --demo

# About/settings windows and backend selection
cargo run -p irispick -- --about --win-backend d3d11
cargo run -p irispick -- --settings --win-backend wgpu

# Compare both backends with the same synthetic frame or annotation set
cargo run -p irispick -- --renderer-diff
cargo run -p irispick -- --annotation-probe

# Comparable benchmark using a synthetic frame
cargo run -p irispick -- --bench --synthetic-frame --bench-cycles 2
cargo run -p irispick -- --bench --synthetic-frame --bench-cycles 2 --win-backend wgpu

# Inspect PNG header/chunk facts (bit depth, cICP, sRGB, pHYs)
cargo run -p irispick -- --inspect PATH

# Force the 8-bit SDR capture path on an HDR display
IRISPICK_FORCE_SDR=1 cargo run -p irispick -- --capture-probe --repeat 3

# Deterministic manual save target (skips the file dialog)
IRISPICK_SAVE_PATH="$TEMP/iris-e2e/shot.png" cargo run -p irispick

# Quick save without a dialog; variables and conflicts resolve from env
IRISPICK_SAVE_QUICK_PATH="$TEMP/iris-e2e/quick_$yyyy-MM-dd_HH-mm-ss$.png" \
  IRISPICK_SAVE_ON_CONFLICT=suffix cargo run -p irispick

# OCR probe (requires fetched models)
cargo run -p irispick -- --ocr-probe --ocr-file PATH --ocr-json

# Pin crop regression path (synthetic readback, no need to keep the app open)
cargo run -p irispick -- --pin-crop-probe --win-backend d3d11
cargo run -p irispick -- --pin-crop-probe --win-backend wgpu

# Unattended pin probes
cargo run -p irispick -- --pin-text "probe" --pin-auto-exit 2 --win-backend d3d11
cargo run -p irispick -- --pin-file PATH --pin-auto-exit 2 --win-backend wgpu

# macOS synthetic overlay without Screen Recording permission
cargo run -p irispick -- --overlay --synthetic-frame --demo
```

`--pin-crop-probe` reads back a synthetic selection crop exactly as the **Pin**
button does. `--pin-auto-exit SECS` closes pin probes automatically.

`--diagnostics-probe` prints the same report as **Settings → System →
Diagnostics**: IrisPick version, platform and session summary plus each
detected capability (screen capture, HDR, zero-copy, element detection,
hotkeys, tray, launch at login, IPC, permissions). The CLI prints the machine
code `[active]` / `[fallback]` / `[unavailable]` badges; the Settings page
shows the corresponding `Enabled` / `Fallback` / `Unavailable` labels.
The Settings page can refresh the report and copy it to the clipboard for bug
reports on Windows, macOS and Linux. On macOS, when AX control access is
missing, the Diagnostics page shows a numbered permission guide and an
**Open Permission Settings** button that opens the right Privacy & Security
pane (`System & App Protection Override` on macOS 27.3+, `Accessibility` before
that). On macOS 27.3+, add `/Applications/IrisPick.app` with `+` and choose
**Override System Protections**; the per-app **Choose Apps** option only
grants access to the selected apps. Entering element-detection mode with Tab
also triggers the legacy system prompt once on systems where that prompt is
still honored.

On Linux, the [resident report](linux.md#diagnostics) supplements the session
probe with actual shortcut registrations and recent capture results for this
display. On Wayland, compare **Display mode** for the current connector
with **Last capture** for the most recent frame. The live curve requires
an HDR frame. Run `irispick --ipc-path` in the desktop session to locate its
resident socket. If a shared texture import fails, the standalone `--overlay`
probe retries once with CPU pixels. It exits with an error if initialization
or rendering fails.

For an output to the left of the primary display, use signed screen
coordinates such as `--ui-element-probe --at-x -100 --at-y 120`. Capture
probes take non-negative pixel coordinates within the selected frame.

## Logs and measurements

`RUST_LOG=info` enables lifecycle logs. The resident logs
`screenshot end-to-end: X ms` when the first overlay frame is presented; the
interval starts when the request reaches the app and includes dispatch,
capture, GPU initialization and upload. Older phase logs remain for diagnosis
but overlap on the cold path, so do not sum them.

`--capture-probe` reports the CPU capture mode and a sample pixel. For HDR
it prints the scRGB value and the `#RRGGBB` computed on the CPU by applying
the effective `ToneMapSettings::to_srgb8` curve settings to that sample (not a
GPU pass output). For SDR it prints the original sRGB bytes and marks tone
mapping inactive. `--zero-copy-probe` exercises shared-texture import. On
macOS both require Screen Recording permission; without it they print
`screen capture permission denied`.

`--renderer-diff` and `--annotation-probe` compare both backends only on
Windows builds with the default `wgpu-backend` feature; otherwise they
exercise the single available backend. `--annotation-probe` also compares the
live preview of mosaic, blur and masked-mosaic against the committed effect
and fails if any pixel differs (`diff == 0` required). `--renderer-diff`
reports differing pixel counts and deltas without a fixed tolerance.

The measurement references and provenance for optimization work are in
[`CREDIT.md`](../CREDIT.md).
