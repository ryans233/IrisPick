# AGENTS.md

Repository-wide instructions for coding agents working in IrisPick. Keep changes
within the request, follow the existing seams, and verify the changed behavior.
Detailed design is in [`docs/architecture.md`](docs/architecture.md); user
documentation is in [`README.md`](README.md) and [`docs/`](docs/).

## Ground rules

- Read the relevant code, callers and docs before editing; comments can be
  stale. Preserve unrelated user changes.
- Investigation, review and planning tasks are read-only unless the user asks
  for edits.
- Never weaken tests, lint gates or CI checks to get a green result.
- Keep `README.md` short. Put architecture, usage, settings, build and probe
  details under `docs/`; do not commit scratch plans or internal research notes.
- Use neutral wording in public docs and comments: describe behavior, not
  third-party binaries, addresses or reverse-engineering notes.

## Commands

```sh
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo check -p irispick --no-default-features
cargo check --workspace --target aarch64-apple-darwin
```

- The default `wgpu-backend` feature keeps wgpu and its probes; Windows release
  builds use `--no-default-features` for a D3D11-only binary.
- Fetch OCR models before model-backed OCR work:
  `python scripts/fetch-ocr-models.py`, then
  `cargo test -p iris-ocr --lib` and
  `cargo test -p iris-ocr --test service -- --ignored --nocapture`.
- Documentation-only changes: run `git diff --check` and check relative links;
  do not run Cargo suites unless source/build files changed.

## Architecture constraints

- Dependencies are one-way. `iris-core` has no OS/GPU dependencies;
  `iris-platform` has no wgpu dependency; `iris-ui` has no OS or GPU-backend
  dependency. Shared texture import crosses `iris-gpu-api`.
- Backend selection happens once in `apps/irispick` via `RendererKind`
  (CLI `--win-backend` → `RuntimeSettings.win_backend` / env → platform
  default). `iris-render` creates every renderer and secondary window host.
  Do not import `iris-render-wgpu` or `iris-d3d11` from `iris-ui` or the app.
- Platform code lives only in `iris-platform-win` / `iris-platform-mac` and the
  result backend crates. `iris-native` is the only target selection point.
  Do not add `#[cfg(windows)]` window properties or OS imports to `iris-ui`.
- `CompositeOp`, `MaskBlend` and `CanvasInfo` have one definition in
  `iris-core::render`. Both backends consume it; never add a second descriptor.
- `OverlayRenderer` is the canvas contract. Non-canvas windows (About, Settings,
  tool panels, pins) use `SimpleUi` + `SimpleWindowHost` from
  `iris-render::window_host(kind)`. Do not copy a backend window or create a
  second process-wide host.
- Pin windows are borderless tool windows: create hidden, apply native styles
  through `WindowOps`, prime one frame, show, then call
  `WindowOps::floating_window_shown`. Keep native styling out of `iris-ui`.
- Overlay dialogs and panels must use `iris-ui::overlay_window` (foreground
  order), never a bare `egui::Window::new`. `panels::register_preview_layer`
  must run every frame before any foreground `Area` is created so the raw
  preview layer stays beneath dialogs and widgets.

## Feature seams and invariants

- **Settings**: pure config structs (`RuntimeSettings`, `HotkeySettings`,
  `ToolDefaults`, `ToneMapSettings`, `SaveSettings`) live in `iris-config` /
  `iris-core` with serde and `PartialEq`. The settings window binds them
  directly; `SettingsDocument` is versioned JSON. Preserve `PartialEq` and
  range sanitization semantics.
- **Save**: all templates, variables, conflict suffixes, format selection,
  cleanup and image writing live in `iris-config::save` and
  `iris-core::export::encode_image`. Supported formats are PNG/JPEG/WebP/BMP/GIF;
  do not duplicate path/template logic in `iris-ui` or the app.
- **Overlay/OCR**: OCR is `Tool::Ocr`, not a separate bool. `start_ocr` selects
  it; switching tools clears OCR results while keeping the screenshot selection.
  Leaving OCR mode (OCR button toggle, Esc, right-click/click outside the
  selection) must go through `exit_ocr_mode()`, which clears the selection and
  closes the result window. OCR boxes/highlights belong to the preview layer,
  never exports. `OverlaySession.ocr_offset` maps crop pixels to frame pixels.
- **OCR engine**: only `iris-ocr` contains OCR code. `iris-native::ocr_service()`
  owns the single lazy worker (`OcrDocument` → `OcrLine` → `OcrChar`); keep
  `OcrService` single-session, latest-request-wins and idle-drop behavior.
  Weights are fetched, never committed. Current boxes are axis-aligned only.
- **Element detection**: shared traits/host/geometry live in `iris-element`;
  platform crates supply only `DetectorEngine` adapters. Coordinates are
  physical screen pixels with exclusive right/bottom edges.
- **Window element mode**: `Tab` (no selection) toggles detection;
  `Shift+Tab` toggles window-only mode. UIA refinement is Windows-only and
  opt-in (`IRISPICK_WIN_UIA=1`, default off).
- **Fonts/icons**: toolbar icons come from `iris-fonts::icons::Icon` (embedded
  Tabler subset). New or changed glyphs must be added to the subset font and
  `Icon::glyph` together; `cargo test -p iris-fonts` checks coverage.
- **Shaders/tone map**: tone-map math exists in CPU `iris-core::color`, WGSL
  (`tonemap.wgsl`) and HLSL (`tonemap_ps.hlsl`). Modify all affected copies
  together. After editing HLSL, regenerate the committed `.cso` files with
  `crates/iris-d3d11/shaders/README.md`; Windows `shader_freshness` test
  byte-compares them.

## Change recipes

- **New setting**: add the field plus default/env parsing/serde/validation and
  tests in the owning config crate; bind it in `SettingsUi`; pass it through
  `set_runtime_settings` / `PinUi::new`; update `docs/settings.md`.
- **New annotation**: update `iris-core::annotation` and mask rasterization if
  needed; draft/commit/undo/export in `iris-ui`; only extend `CompositeOp` when
  a new GPU effect is genuinely required, then implement both backends.
- **New window**: implement `SimpleUi::show`, create via
  `iris-render::window_host(kind)`, store the handle in the resident app and
  route `WindowEvent` by window id. Use `close_on_escape(false)` when Esc should
  cancel editing rather than close.
- **New platform capability**: add a trait method with a default implementation
  in `iris-platform`, implement it in each platform crate, wire it through
  `iris-native`, and update the docs/verification matrix.
- **New backend**: implement `OverlayRenderer`, `RendererHost` and
  `SimpleWindowHost`, add a `RendererKind` branch and dispatch only in
  `iris-render`, then run the cross-backend probes.

## Verification

Run the narrowest checks that cover the final diff, after the last edit:

- Rust behavior: `cargo fmt --all -- --check`, targeted `cargo test -p <crate>`
  and `cargo clippy -p <crate> --all-targets -- -D warnings`; workspace checks
  for cross-crate changes.
- UI/runtime behavior: exercise the real overlay/settings/pin path; use
  `cargo run -p irispick -- --overlay --synthetic-frame --demo` where a window
  is not feasible, and run both backends when a renderer/window path changes.
- Tone map/rendering: run `--tonemap`, `--capture-probe --repeat 3`, and
  `--renderer-diff` (+ `--annotation-probe` for annotation/effects).
- OCR: `cargo test -p iris-ocr --lib`, the ignored service test above and
  `--ocr-probe`; check selection/exit/copy paths when UI behavior changes.
- Packaging/docs: validate `Info.plist`/bundle scripts when touched; for prose
  changes, `git diff --check` and link checks are sufficient.
