# Architecture

IrisPick is a Rust workspace with shared canvas/UI/state code and per-platform
capture, clipboard, window and service adapters. Windows uses D3D11 by default
with an optional wgpu/DX12 backend. macOS uses wgpu/Metal and Linux uses wgpu/Vulkan.

## Crates

| Crate | Responsibility | Platform code |
| --- | --- | --- |
| `iris-core` | colour and tone map, geometry, frame contracts, annotation model, mask rasterization, `CompositeOp`/`MaskBlend`, image export | none |
| `iris-config` | runtime settings, hotkeys, save policy and path helpers | none |
| `iris-update` | update-check contracts: semantic version comparison, GitHub release parsing and shared update state | none |
| `iris-element` | element-detection traits, async host, compatibility lists, rectangle geometry | none |
| `iris-ocr` | platform-independent PP-OCRv6 small detector/recognizer, worker service and result contracts | none (CPU only) |
| `iris-i18n` | interface language resolution, English source catalog and per-language translation tables | none |
| `iris-platform` | `Capture`, `Clipboard`, `WindowOps`, `AppService`, `Platform` and element-setup result seams | none |
| `iris-platform-win` | WGC/DXGI capture, shared-texture import, clipboard, DWM/DPI/taskbar, tray and element detection | Windows only |
| `iris-platform-mac` | ScreenCaptureKit capture, IOSurface/Metal import, NSPasteboard, AppKit window hooks, status item/hotkey and element detection | macOS only |
| `iris-platform-linux` | Wayland and X11 capture, DMA-BUF import, window/AT-SPI detection, GNOME helper extension and setup flow, clipboard ownership, tray, global shortcuts, pin rules/menus, resident IPC and startup integration | Linux only |
| `iris-gpu-api` | `SharedTextureImporter` seam between platform importers and the wgpu renderer | none |
| `iris-fonts` | CJK system-font discovery and embedded toolbar icon-font subset | `cfg` only |
| `iris-render-api` | `OverlayRenderer`, `RendererHost`, `RendererInit`, `SimpleUi`/`SimpleWindowHost`, shared About/settings UI | none |
| `iris-render-wgpu` | wgpu canvas, WGSL shaders, egui HUD, simple-window host, warm adapter/device host | none (wgpu) |
| `iris-d3d11` | D3D11 device and DXGI swapchain, HLSL shaders, overlay and simple-window renderers | Windows only |
| `iris-render` | backend selection facade: `RendererKind`, `host()`, `window_host()`, diagnostic re-exports | Windows dependency only |
| `iris-native` | target-specific composition root: `Platform`, importer, `ocr_service()`, tray, cursor and detector, resolved element preferences, settings platform cards, element-setup selection and simple-window attributes | `cfg` only |
| `iris-ui` | screenshot overlay state machine, annotations, OCR result UI and selectable text layer, pins | none |
| `apps/irispick` | CLI, entry point, resident lifecycle, tray events, probes and pin windows | uses `iris-native` / `iris-render` |

`none` means no OS or GPU backend dependency. A few legacy `cfg` branches
remain for user-facing conventions: app-data path resolution and macOS key
labels in `iris-core` and `iris-config`, macOS chord/Option labels in `iris-ui`
and `iris-render-api`, and macOS activation/backend branches in the app. New
platform behavior belongs in the platform crates or capability seams rather
than adding more target checks to shared crates.

## Dependency rules

- `iris-core` must not depend on OS or GPU crates.
- `iris-platform` must not depend on wgpu; shared-texture import crosses through
  `iris-gpu-api`.
- `iris-ui` must not depend on OS crates or GPU backend crates. It receives a
  `Platform` and a `Box<dyn OverlayRenderer>`.
- Backend selection happens once. `apps/irispick` resolves `RendererKind` from
  CLI `--win-backend`, `RuntimeSettings.win_backend` / `IRISPICK_WIN_BACKEND`,
  or the platform default; `iris-render` creates every renderer and secondary
  window host. Do not import `iris-render-wgpu` or `iris-d3d11` directly from
  `iris-ui` or the app.
- `CompositeOp`, `MaskBlend` and `CanvasInfo` have one definition in
  `iris-core::render`; both backends consume them.
- Platform-specific code belongs in `iris-platform-win`, `iris-platform-mac` or `iris-platform-linux`
  (or backend crates for GPU work). `iris-native` is the only target selection
  point; do not add OS branches inside `iris-ui`.
- Shared UI consumes platform-resolved capabilities rather than target checks:
  `iris-native::element_preferences` maps settings to
  `iris_element::ElementPreferences`, `iris_config::SettingsPlatform` (from
  `iris-native::settings_platform()`) gates platform-specific settings cards,
  and `SimpleWindowOptions::platform_attributes` applies platform window
  attributes.
- OCR lives only in `iris-ocr`; platform crates do not contain OCR engines.
- Probe and diagnostic entry points must be self-contained and exit on their
  own. Probes that need desktop content are the documented exception.

## Linux adapter layout

- `capture/`: `mod.rs` owns the capture worker, backend routing and
  `finish_capture`; `buffers.rs` holds shared-memory/DMA-BUF helpers and pixel
  conversion; `wayland_direct.rs` implements ext-image-copy-capture and
  wlr-screencopy; `kwin.rs` implements KWin ScreenShot2 and QImage conversion;
  `portal.rs` handles ScreenCast/PipeWire negotiation and portal screenshots.
- `wm/`: `mod.rs` detects the compositor and reads the global cursor; `pins.rs`
  applies compositor pin rules and placement; `kwin.rs` owns the KWin D-Bus
  scripting bridge; `diagnostics.rs` assembles session capabilities.
- `service/`: `mod.rs` owns `PlatformService` and runtime status; `ipc.rs` owns
  the per-display lock, Unix socket and command framing; `shortcuts.rs` owns
  XDG GlobalShortcuts, GNOME stored bindings and portal retry logic.
- `element_setup.rs` owns the GNOME consent prompt, preference persistence and
  helper-extension setup outcome used by element detection.
- `compositor_ipc.rs` is the single client for Niri, Hyprland and Sway socket
  discovery and request framing, shared by `wm`, `display` and `ui_detect`.
- `lib.rs` re-exports the small cross-crate surface (`platform`, `importer`,
  `init_process`, diagnostics, element setup, resident service, window
  attributes and startup); adapter modules stay private to the crate.

## Rendering and window seams

`OverlayRenderer` is the canvas contract (`upload_frame`, `rebuild`,
`render_ui`, `render`, `read_crop`, `preview_effect`, and related helpers).
`RendererHost` owns backend selection and warm caches:

- **D3D11 (Windows default)**: a compact resident device and DXGI swapchain.
  The host has a single cached render-device slot tagged with the capture
  monitor and adapter LUID. `d3d11_keep_gpu` (default on) retains it for 5
  minutes after park expiry; a shot on another monitor/adapter drops the old
  cached device and creates one lazily, and expired devices are recreated
  lazily. The device is kept because it avoids repeated device creation on
  repeat screenshots.
- **wgpu** uses Vulkan on Linux, Metal on macOS and DX12 on Windows. The host
  has one cached adapter/device slot; switching monitors discards the old
  cached slot. `wgpu_keep_gpu` (default on) retains the device/queue for 5
  minutes after park expiry, otherwise only the adapter is cached for 60
  seconds. Device loss recreates the overlay.
- Overlay windows report the capture monitor, window handle and adapter LUID
  in `RendererInit` so shared capture textures bind the correct adapter.

Non-canvas windows (About, Settings, tool panels and pins) use `SimpleWindow`
through `SimpleWindowHost`:

- Implement `iris_render_api::SimpleUi::show`; it receives egui input and
  returns `(FullOutput, close)`. It must not know about surfaces or devices.
- Create the window with `iris_render::window_host(kind).create(...)` and
  `SimpleWindowOptions` for title, size, resizability and Esc behavior.
- One `SimpleWindowHost` is retained per process, but its device is separate
  from the overlay renderer's device.
- Pins use hidden borderless windows. Apply native styles, prime a frame
  when supported, show the window and call `WindowOps::pin_window_shown`.
  Its default implementation forwards to `floating_window_shown`. Each map
  supplies the pin's physical rectangle. Wayland uses the center to choose
  the output and projects the origin through that output, including when the
  border crosses a display boundary. KWin applies a complete frame rectangle
  and reports the result through the scripting bridge. Before hiding pins,
  `WindowOps::pin_window_positions` snapshots their current positions on KWin.
  Wayland hides a pin by dropping the native window and retaining its UI.
  Restoring it recreates the window through the same host and invalidates
  textures tied to the old egui context. Image pins disable dithering and
  absorb small size differences in the border to preserve 1:1 sampling.
- A new window must not directly import a GPU backend.

`SimpleWindowOptions::platform_attributes` carries the platform creation hook
(`iris_render_api::PlatformWindowAttributes`). The app supplies
`iris_native::window_attributes`, which applies Wayland's `app_id` through
`iris-platform-linux::apply_attributes`; every window host invokes the hook
without target-specific branches.

Overlay dialogs and panels must use `iris-ui::overlay_window` (foreground
order). The preview layer is a raw foreground layer; every frame must call
`panels::register_preview_layer` before any foreground `Area` is created so
selection outlines, handles and annotations cannot paint over dialogs. Never
use a bare `egui::Window::new` inside the overlay.

## HDR capture and tone mapping

HDR is used only while capturing. Everything after the tone map — canvas,
annotations, swapchain, egui, clipboard and exported images — is 8-bit sRGB.

- **Windows**: Windows Graphics Capture (WGC) captures FP16 scRGB
  (`R16G16B16A16_FLOAT`). The capture worker publishes a shared NT-handle
  texture. D3D11 opens it directly; wgpu imports it through `iris-gpu-api`.
  SDR capture is BGRA8 and can use the same shared-texture path. When zero-copy
  is unavailable or disabled, the CPU readback path is used.
- **macOS**: ScreenCaptureKit produces a one-shot `RGhA` sample buffer in
  extended linear sRGB (`HDRLocalDisplay`). When the capture requests a shared
  texture and the frame is HDR (`Rgba16FloatScRgb`), its IOSurface is imported
  into Metal without a CPU readback; otherwise the pixel buffer is copied to
  CPU memory. HDR is selected when the display reports EDR above 1.0; Apple
  Silicon Macs were used for verification, and Intel Macs with EDR-capable
  displays also report and use HDR. On an HDR display, one-shot
  `SCScreenshotManager` is used; the SDR fast path uses `CGDisplayCreateImage`.
- **Linux**: X11 delivers physical SDR pixels. Direct Wayland capture can
  deliver SDR or FP16 scRGB (`ABGR16161616F`) linear HDR frames, and ScreenCast
  can negotiate PQ/BT.2020 HDR.
  Vulkan import requires a compatible explicit single-plane DMA-BUF modifier.
  Direct XR24 imports use an UNORM view to preserve RGB bytes and replace the
  padding channel with opaque alpha on the GPU.
  Direct capture and output discovery bound their Wayland sync waits. A
  windowed process borrows winit's connection for an inherited Wayland
  descriptor. Headless probes consume the descriptor once and reuse it.
  The resident runs interactive capture off the event thread, with one
  request in flight. It prepares the overlay on the monitor identified by
  the frame. Each ScreenCast request closes its session after capture.
  On Plasma, automatic capture prefers ScreenCast for GPU import and on
  HDR displays, including forced SDR, to keep the compositor's color
  conversion consistent. CPU capture on SDR displays tries KWin ScreenShot2
  first. Cancelled or denied requests end without another prompt.
- On named Wayland connections, KWin output devices are matched to
  `wl_output` by connector name. The HDR switch and the color description
  determine display metadata. A display with HDR enabled can have an
  unspecified capture encoding. In that case the PipeWire consumer offers
  PQ and SDR together. Both PQ transfer and BT.2020 primaries are mandatory
  properties on the 10-bit offer so an untagged stream cannot inherit them
  from the filter. The negotiated mode determines tone mapping and remains
  fixed during a retry after a failed import.
- With zero-copy enabled, PipeWire offers explicit single-plane DRM modifiers
  by pixel format, including linear. The capture worker queries Vulkan physical
  devices before the overlay starts and verifies the chosen non-linear layout
  on the renderer device. A pending SPA choice must be fixed before import.
  Unsupported offers can retry with linear buffers before falling back to SDR.
  The GPU converts PQ/BT.2020 `xBGR_210LE` to linear FP16 scRGB for the
  existing tone-map pass, or `RGBx`, `RGBA`, `BGRx` and `BGRA` to opaque BGRA8.
  The renderer owns the resulting texture. IrisPick holds the PipeWire buffer
  until the GPU finishes reading it. On import failure the CPU can convert
  the same linear frame. For non-linear data the worker opens a fresh remote
  on the same authorized node and requests a CPU-readable frame in the same
  color mode and dimensions. Every PipeWire shared-texture handle is marked
  as disallowing recapture (`without_recapture`), so fallback captures open a
  fresh remote rather than reusing the shared handle.
- `IRISPICK_FORCE_SDR=1` forces the SDR path. Capture falls back from FP16 to
  BGRA8 when the FP16 path is unavailable and logs the fallback explicitly.
- A single tone-map pass (`tonemap.wgsl` on wgpu, `tonemap_ps.hlsl` followed by
  canvas composition on D3D11) converts scRGB to `Bgra8UnormSrgb`. The scRGB
  source is retained only while the overlay is open so the curve panel can
  re-map live. The overlay uses the uploaded frame's `CanvasInfo.hdr` to gate
  the curve button, panel, shortcuts and hints on each capture. The first
  overlay paint may read back the tone-mapped frame to
  cover the window until the surface presents; capture/import otherwise stay
  zero-copy.

The tone-map formula is shared by the GPU shaders and
`iris-core::color::ToneMapSettings::encode`:

1. `n = scRGB * (80 / paper_white_nits) * exposure` — paper white becomes 1.0.
2. Linear-light highlight shoulder above `knee`, preserving hue.
3. sRGB encode.
4. Encoded-domain shadow toe below 0.25.
5. Contrast blended toward `smoothstep` around mid-grey.

Defaults (`knee = 1.0`, `toe = 0`, `contrast = 0`, `exposure = 1`) are the
identity for SDR content: desktop white remains `#FFFFFF`. The curve panel and
persisted files are documented in [usage](usage.md) and
[settings](settings.md).

## Capture lifecycle and warm caching

The resident process creates no overlay window, swapchain or overlay renderer
before the first screenshot, but capture backends may already have a capture
worker running: Windows and macOS start `CaptureHandle` when the platform is
constructed, and Linux `warm_up()` starts the portal/auto capture worker.
On close the overlay parks and stays reusable:

- `RuntimeSettings.park_secs` (default 30 s) controls how long the hidden
  overlay, capture session and capture device stay warm. After 3 s the
  swapchain, egui target and 4K textures are trimmed to 1×1 while the rest of
  the warm state is retained. `IRISPICK_PARK_SECS=0` releases the overlay,
  parked window and capture session immediately; renderer device retention is
  still governed by `wgpu_keep_gpu` / `d3d11_keep_gpu` (see below).
- The capture worker keeps the WGC session and frame pool alive during the
  park window; after expiry `release_idle()` releases the capture resources.
  On macOS `SCScreenshotManager` is one-shot and `SCShareableContent` stays
  resident; `end_capture` / `release_idle` discard jobs are no-ops. On Linux
  X11 the driver can reuse the GPU device, while Wayland drops overlay
  windows immediately and retains the GPU cache in the host.
- Renderer device caches are controlled separately by `d3d11_keep_gpu`,
  `wgpu_keep_gpu` and `IRISPICK_PARK_SECS` as described in
  [settings](settings.md).
- On event-loop resume, every platform whose
  `WindowOps::supports_hidden_windows()` is true (Windows, macOS and Linux
  X11) creates a hidden anchor window and builds and drops one throwaway
  renderer so the first screenshot hits the host's cached adapter/device.
  macOS also prefetches `SCShareableContent` on the capture worker and
  describes only the monitor under the cursor on the hotkey path. Wayland
  skips the anchor because hidden windows would still appear as a
  taskbar/dock entry; Linux `warm_up()` starts its capture worker. Bench/probe
  modes skip these warm-up paths.

The D3D11 overlay swapchain uses the BitBlt model
(`DXGI_SWAP_EFFECT_DISCARD`), not flip. A fullscreen flip-model window can be
promoted by DWM to independent flip, making variable-refresh displays enter and
leave FreeSync/G-Sync when the overlay opens and closes. BitBlt keeps the
overlay on DWM's composition path at the cost of one extra copy per present.
Pins, About and Settings keep the flip model. wgpu on Windows only exposes
flip-model surfaces, so it still changes the panel refresh mode; D3D11 remains
the Windows default.

## Localization

`iris-i18n` owns every user-facing string. English source strings are the
lookup keys; a language catalog maps them to translated text and missing
entries fall back to English automatically. Formatting uses named `{name}`
placeholders through `t`/`tf` so translations can reorder words safely.

- `Language::from_locale` maps OS locale tags (`zh-Hans-CN`, `en_US`, ...) to a
  supported language; unsupported or traditional-Chinese-only tags return
  `None`. `RuntimeSettings.language` (`system` / `en` / `zh-CN`, env
  `IRISPICK_LANGUAGE`) overrides the system choice; `system` resolves the OS
  locale through `iris-native::system_locale` and falls back to English.
- The app sets the process language once at startup and again when settings are
  applied. Overlay, settings, about, pins, native pin menus and tray
  menus/tooltips read the current language; `AppService::refresh_language`
  rebuilds platform chrome after a runtime change.
- To add a language: add a `Language` variant and metadata, create a module
  with a `CATALOG: &[(&str, &str)]` table keyed by the English source strings,
  and register it in `iris-i18n::lookup`. Entries can be added incrementally;
  the catalog test checks unique keys and matching placeholders.

## Element detection

Element detection is shared through `iris-element`. `DetectorHost` owns the
worker thread, request coalescing, sequencing, timing and result queue; a
backend implements `DetectorEngine`. `DetectionPolicy` holds the default tuning
(300 ms time limit, 1 s retry cooldown, 30 levels, 512 nodes, browser second
hit), and `CompatLists` holds compatibility names. `ui_element_geometry`
contains the menu rectangle table and top-level window filter pipeline.

- **Windows**: session snapshot via `EnumWindows` with DWM visual bounds;
  MSAA/`IAccessible` hit-test descent for ordinary apps; browser windows retry
  and keep the smaller rectangle; compatibility processes fall back to child
  windows; menus and borderless popups use a captured rectangle table. UIA
  refinement is optional (`IRISPICK_WIN_UIA=1`) and off by default.
- **macOS**: `CGWindowListCopyWindowInfo` snapshot, then `AXUIElement` tree
  descent for hit tests and wheel parent/child navigation. Requires
  Accessibility permission.
- **Linux** uses EWMH or QueryTree on X11. On Wayland, window snapshots come
  from Niri, Hyprland, Sway, KWin or the GNOME Shell extension. The platform
  maps output-local logical coordinates into a shared physical pixel layout.
  A spanning window has a hit rectangle on each visible output. Each copy
  keeps the full projected client origin for window-relative AT-SPI extents.
  KWin snapshots traverse `stackingOrder` from top to bottom and filter by
  desktop, activity and visibility. When a toolkit reports a local frame,
  AT-SPI queries use window coordinates. The closest match to the accessible
  frame size selects the client or buffer origin for client-drawn shadows.
  The Linux element preference gates detection. The first control query
  opens a dedicated AT-SPI connection. If accessibility is inactive, the
  worker registers for additions to the application tree and briefly waits
  for the target process to join. Leaving control mode, making a selection or
  parking the overlay releases the connection through
  `UiElementDetector::release_controls()`; queued hits cannot reopen it before
  the next configure, even when the resident backend or pins keep the detector
  alive. GNOME Wayland extension setup requires consent and leaves the shell's
  global extension switch unchanged.
- Coordinates are physical screen pixels with exclusive right/bottom edges.
Detection only previews an element until the user clicks to confirm it.

`DetectorConfig` is platform-neutral (`only_window`, `enabled`, `refine`,
`excluded`). The composition root resolves `RuntimeSettings` into
`iris_element::ElementPreferences` through `iris-native::element_preferences`;
`iris-ui` applies only those flags and never checks the target OS.
`UiElementDetector::release_controls()` makes queued requests window-only and
lets the backend drop accessibility refinement resources; the next `configure`
restores control mode. GNOME extension confirmation, preference persistence and
helper installation live in `iris-platform-linux::element_setup` (reached
through the thin `iris-native::configure_element_detection` /
`ensure_element_setup` selectors); the app only reacts to
`iris_platform::ElementSetupResult` and never owns platform prompt strings.
Platform-specific settings cards are gated by `iris_config::SettingsPlatform`
from `iris-native::settings_platform()`, so the platform-specific element cards
in shared settings UI have no OS branches.

## OCR

All platforms use the same local `iris-ocr` engine: PP-OCRv6 small detector
and recognizer with ONNX Runtime (`ort`, CPU, statically linked). Weights are
fetched by `scripts/fetch-ocr-models.py` and verified against
`crates/iris-ocr/models.lock.json`; they are not committed to Git. Packaged
builds ship them under `ocr/ppocrv6-small/` next to `irispick.exe`, in
`IrisPick.app/Contents/Resources/ocr/ppocrv6-small` or in
`<prefix>/share/irispick/ocr/ppocrv6-small` on Linux.

Result contracts are `OcrDocument { width, height, lines }` →
`OcrLine { text, quad, confidence, chars }` →
`OcrChar { ch, quad, confidence }` in crop-image pixels, top-left origin,
clockwise quadrilateral points. `chars` are aligned from CTC time steps;
lines without character boxes fall back to one selectable unit.

`iris_native::ocr_service()` creates one shared `Arc<OcrService>` passed to
each overlay session. `OcrService` is a single lazy-loaded worker thread with
one active session; newer requests replace pending ones, cancellation is
checked at tile/line boundaries, and sessions are dropped after 60 s idle.
`iris-ui` exposes OCR as `Tool::Ocr` and renders line boxes and the selected
text span on the preview layer only; selection text never enters exports.
Switching tools clears OCR results while keeping the screenshot selection;
leaving OCR mode via `exit_ocr_mode()` also drops the selection and closes the
result window.

The detector normalizes ImageNet BGR, builds DB probability maps, extracts
axis-aligned boxes and unclips them; long images are tiled at 960×960 with
96 px overlap and seam fragments are merged. The recognizer resizes line crops
to height 48, normalizes BGR to `[-1, 1]`, runs greedy CTC over the 18,708
character dictionary plus blank and space (18,710 classes), and drops lines
whose mean confidence is below 0.5. Boxes are currently axis-aligned only.

## Shaders

D3D11 shaders live in `crates/iris-d3d11/shaders/`. The runtime loads the
committed `.cso` bytecode, so editing a `.hlsl` requires regenerating its
`.cso` with the commands in that directory's `README.md`. The
`shader_freshness` test recompiles with `fxc` and byte-compares the result.

wgpu shaders are WGSL files under `crates/iris-render-wgpu/` and are embedded
by the renderer. The Linux DMA-BUF normalizer also embeds
`crates/iris-platform-linux/src/gpu/normalize.wgsl`. Its PQ LUT is shared with
the CPU conversion (`pipewire_capture::PQ_LUT`), and its BT.2020 to BT.709
matrix and FP16 rounding must stay in sync with `convert_hdr_chunk`. The
ignored GPU parity tests in `crates/iris-platform-linux/src/gpu/tests.rs`
compare both outputs; run
`cargo test -p iris-platform-linux --lib -- --ignored` on a Vulkan system with
DMA-BUF import support.
