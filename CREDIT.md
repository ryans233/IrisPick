# Credits and optimization references

This file records where the performance ideas in IrisPick came from. The
implementation is IrisPick's own Rust code; no source code from the projects
below was copied. References were used to understand Windows/D3D11/WGC
lifetime rules and to compare design choices.

## Primary open-source reference: sniplite

- Repository: <https://github.com/MrTangLuyao/sniplite>
- Revision read: `79cf9dd2a762d82da58a3b8764df9e2b65e64637` (v1.2.1)
- License: MIT, Copyright (c) 2026 sniplite contributors
  (<https://github.com/MrTangLuyao/sniplite/blob/main/LICENSE>)

sniplite is a Windows screenshot/pin tool written in C and x86-64 assembly. It
was used as a **performance design reference**, especially for keeping GPU
objects warm, separating per-shot streams from long-lived devices, and keeping
the idle process quiet.

| IrisPick optimization | sniplite reference | What IrisPick did |
| --- | --- | --- |
| Keep the D3D11 capture device across shots | `src/shot.S`: `gpu_build`, `gpu_state_free`, `shot_take` | Added `Capture::end_capture()`: close the WGC session and FP16 pool after a shot, keep the D3D11 device until the parked overlay expires. `release_idle()` drops devices and calls `IDXGIDevice3::Trim`. |
| Build the capture device off the hotkey path | `src/shot.S`: `gpu_build` runs on a worker thread and posts `WM_APP_GPU_READY` | The WGC worker owns device/session creation; a cold shot also captures on a separate thread while the overlay prepares. |
| Reduce driver worker threads | `src/shot.S`: `K_DEVICE_FLAGS` includes `D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS` | The WGC device uses `D3D11_CREATE_DEVICE_BGRA_SUPPORT` + `D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS`. IrisPick does not use `SINGLETHREADED`, because WGC frame-pool callbacks are not owned by one thread. |
| Return driver allocations at idle | `src/shot.S`: `ClearState` + `Flush` + `IDXGIDevice3::Trim` | On full release, `ClearState()` + `Flush()` + `IDXGIDevice3::Trim()` before dropping the device. |
| No idle CPU while parked | sniplite keeps its capture path idle between shots | The capture worker blocks on `recv()` when no WGC session is live instead of waking every 16 ms. |
| Reuse long-lived GPU resources across overlays | `src/present.S`, `src/ov_paint.S`: persistent visual tree and damage-limited updates; only offsets change while dragging | IrisPick keeps the canvas `base`/`composite` textures while the overlay is parked and overwrites them in place; the scRGB source is still released on park. Adapter retention (60 s TTL) is IrisPick's own wgpu-level addition. |
| Avoid re-enumerating the display tree on every shot | `src/shot.S` builds its output list once and reuses it | `monitor_at_cursor()` now describes only the cursor monitor; the full monitor list is a fallback. |

### Reviewed but not adopted

These sniplite techniques were reviewed and intentionally left out of this
batch; they are not hidden dependencies of the current implementation.

- **DXGI Desktop Duplication + GDI fallback** (`src/shot.S`): not used because
  legacy duplication cannot deliver the FP16 scRGB frames needed for IrisPick's
  HDR-to-SDR pipeline. IrisPick stays on Windows Graphics Capture.
- **DirectComposition visual tree and 1×1 “poke” windows** (`src/present.S`,
  `src/shot.S`): not used because the overlay is hidden and primed before it is
  shown, so self-capture is not a problem.
- **Lazy `shell32` / `ole32` / WIC / `comdlg32` loading** (various `src/*.S`,
  `src/main.c`): a good future size/startup technique, but not part of this
  performance batch.
- **Hand-written x86-64 assembly and no CRT**: not adopted; IrisPick keeps Rust
  for memory safety and HDR correctness across Windows and macOS.

## Microsoft references

- Windows Graphics Capture namespace and frame-pool lifetime:
  <https://learn.microsoft.com/uwp/api/windows.graphics.capture>
- `Direct3D11CaptureFramePool.CreateFreeThreaded` (used by IrisPick's capture
  worker):
  <https://learn.microsoft.com/uwp/api/windows.graphics.capture.direct3d11captureframepool.createfreethreaded>
- `D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS`:
  <https://learn.microsoft.com/windows/win32/api/d3d11/ne-d3d11-d3d11_create_device_flag>
- `IDXGIDevice3::Trim`:
  <https://learn.microsoft.com/windows/win32/api/dxgi1_3/nn-dxgi1_3-idxgidevice3>
- D3D11 fences and GPU/CPU synchronization:
  <https://learn.microsoft.com/windows/win32/api/d3d11_3/nn-d3d11_3-id3d11fence>
- Shared NT-handle textures (`D3D11_RESOURCE_MISC_SHARED_NTHANDLE`,
  `IDXGIResource1::CreateSharedHandle`):
  <https://learn.microsoft.com/windows/win32/api/dxgi1_2/nf-dxgi1_2-idxgiresource1-createsharedhandle>

## wgpu references

- `Adapter::is_surface_supported`, used before reusing a cached adapter:
  <https://docs.rs/wgpu/latest/wgpu/struct.Adapter.html#method.is_surface_supported>
- Surface/adapter/device lifecycle:
  <https://docs.rs/wgpu/latest/wgpu/>

## Measurement references

- GPU memory measurements were sampled with the Windows
  `GPU Process Memory(*)\Local Usage` performance counter.
- Latency numbers came from IrisPick's own `RUST_LOG=info` instrumentation
  (`overlay init`, `attach`, `overlay reused`, `overlay opened`, capture
  `device created` / `shared copy` / `readback`) and from
  `irispick --capture-probe --repeat N`.

## Original IrisPick work

The following are IrisPick-specific and are not claimed as external ideas:

- HDR capture through WGC FP16 scRGB and shared NT-handle texture import into
  the active backend (D3D11 directly by default, wgpu optionally).
- One-shot `tonemap.wgsl` mapping with the live curve panel and CPU reference
  implementation.
- 60 s wgpu adapter cache keyed by monitor handle.
- Parked-overlay frame-texture reuse and the `end_capture` / `release_idle`
  split exposed through `iris-platform::Capture`.
- 4K readback/DIB channel swizzles and direct upload of contiguous aligned SDR
  rows.

## License note

sniplite is MIT-licensed. Its license and copyright notice are retained here
for attribution. IrisPick does not include sniplite source code; the table
above documents design references only.

## OCR components and references

- **PaddleOCR PP-OCRv6 small** detector and recognizer weights, official
  dictionary and inference configuration: Apache-2.0, Copyright PaddlePaddle
  Authors (<https://github.com/PaddlePaddle/PaddleOCR>). The pinned model
  revisions and SHA-256 values are in `crates/iris-ocr/models.lock.json`; the
  license text is shipped in `crates/iris-ocr/assets/PaddleOCR-LICENSE.txt`.
- **ONNX Runtime** (Microsoft, MIT) through the Rust **`ort`** crate
  (MIT OR Apache-2.0). IrisPick uses the prebuilt static runtime selected by
  `ort-sys`; no ONNX Runtime DLL/dylib is shipped separately.
- Design references only: Snow Shot's OCR runtime notes
  (`mg-chao/snow-shot`) and the Rust OCR engine it uses
  (`mg-chao/simd-paddle-ocr-rs`). No third-party application code or model
  files were copied into IrisPick.
