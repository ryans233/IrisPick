//! Headless diagnostics and the about-window probe.

use std::sync::Arc;
use std::time::Instant;

use anyhow::anyhow;
use iris_config::HotkeySettings;
use iris_config::RuntimeSettings;
use iris_config::update::UpdateStore;
use iris_core::frame::{CapturedFrame, MonitorInfo};
use iris_core::geometry::RectI;
use iris_render::{AboutUi, AboutUpdate, RendererKind, SimpleWindow, SimpleWindowHost};
use iris_ui::overlay::OverlaySession;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::window::WindowId;

use super::{about_window_options, make_platform};

pub(super) fn run_about(kind: RendererKind) -> anyhow::Result<()> {
    iris_native::init_process();
    let event_loop = super::display_event_loop()?;
    let mut app = AboutProbe {
        host: iris_render::window_host(kind),
        about: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(err) => Err(anyhow!(err)),
        None => Ok(()),
    }
}

/// Headless OCR probe: run PP-OCRv6 on a decoded image without creating any
/// window, GPU device or platform service. Useful both as a smoke test and as
/// the reproducible M0 latency probe.
pub(super) fn ocr_probe(
    file: Option<&std::path::Path>,
    json: bool,
    model_dir: Option<&std::path::Path>,
    threads: Option<usize>,
    repeat: u32,
) -> anyhow::Result<()> {
    let file = file.ok_or_else(|| anyhow!("--ocr-probe requires --ocr-file PATH"))?;
    let bytes = std::fs::read(file).map_err(|err| anyhow!("read {}: {err}", file.display()))?;
    let image = iris_core::pin::decode_image_bytes(&bytes)
        .map_err(|err| anyhow!("decode {}: {err}", file.display()))?;
    let dir = iris_ocr::discover_model_dir(model_dir)?;
    let config = iris_ocr::OcrEngineConfig {
        threads: threads.unwrap_or_else(iris_ocr::default_threads).max(1),
    };

    let load_started = Instant::now();
    let mut engine = iris_ocr::OcrEngine::load(&dir, &config)?;
    let load_ms = load_started.elapsed().as_secs_f64() * 1000.0;

    let mut run_ms = Vec::new();
    let mut document = None;
    for _ in 0..repeat.max(1) {
        let started = Instant::now();
        let result = engine.recognize(&image.rgba, image.width, image.height)?;
        run_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        document = Some(result);
    }
    let document = document.expect("at least one OCR run");

    if json {
        let output = serde_json::json!({
            "model_dir": dir,
            "image": file,
            "width": image.width,
            "height": image.height,
            "threads": config.threads,
            "model_load_ms": load_ms,
            "recognize_ms": run_ms,
            "document": document,
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("model_dir: {}", dir.display());
        println!("model_load_ms: {load_ms:.1}");
        println!("threads: {}", config.threads);
        println!(
            "image: {} ({}x{})",
            file.display(),
            image.width,
            image.height
        );
        println!(
            "recognize_ms: {}",
            run_ms
                .iter()
                .map(|ms| format!("{ms:.1}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        println!("lines: {}", document.lines.len());
        for line in &document.lines {
            println!(
                "  {:.3}  chars={:<4}  [{:.0},{:.0} {:.0}x{:.0}]  {}",
                line.confidence,
                line.chars.len(),
                line.quad[0].x,
                line.quad[0].y,
                line.quad[2].x - line.quad[0].x,
                line.quad[2].y - line.quad[0].y,
                line.text
            );
        }
    }
    Ok(())
}

struct AboutProbe {
    host: Box<dyn SimpleWindowHost>,
    about: Option<Box<dyn SimpleWindow>>,
    error: Option<String>,
}

impl ApplicationHandler for AboutProbe {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.about.is_some() {
            return;
        }
        let store = UpdateStore::new();
        let check_store = store.clone();
        let update = AboutUpdate {
            state: store,
            check: Box::new(move || {
                let store = check_store.clone();
                crate::update::spawn_check(store, |_| {});
            }),
        };
        match self.host.create(
            event_loop,
            about_window_options(event_loop),
            Box::new(AboutUi::new().with_update(update)),
        ) {
            Ok(about) => {
                about.window().request_redraw();
                self.about = Some(about);
            }
            Err(err) => {
                self.error = Some(err);
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let close = self.about.as_mut().is_some_and(|about| {
            about.window_id() == window_id && about.handle_event(event_loop, &event)
        });
        if close {
            self.about = None;
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        match self.about.as_ref().and_then(|about| about.deadline()) {
            Some(deadline) if Instant::now() >= deadline => {
                if let Some(about) = &self.about {
                    about.window().request_redraw();
                }
            }
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

/// Open the settings window directly for UI diagnosis.
pub(super) fn run_settings(
    kind: RendererKind,
    settings: RuntimeSettings,
    hotkeys: HotkeySettings,
) -> anyhow::Result<()> {
    iris_native::init_process();
    let event_loop = super::display_event_loop()?;
    let platform = make_platform()?;
    let color = super::current_color_state(&platform);
    let mut app = SettingsProbe {
        host: iris_render::window_host(kind),
        settings: None,
        values: (settings, hotkeys),
        color,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(err) => Err(anyhow!(err)),
        None => Ok(()),
    }
}

struct SettingsProbe {
    host: Box<dyn SimpleWindowHost>,
    settings: Option<Box<dyn SimpleWindow>>,
    values: (RuntimeSettings, HotkeySettings),
    color: iris_core::color::ColorState,
    error: Option<String>,
}

impl ApplicationHandler for SettingsProbe {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.settings.is_some() {
            return;
        }
        let (runtime, hotkeys) = self.values.clone();
        match self.host.create(
            event_loop,
            super::settings_window_options(event_loop),
            Box::new(super::resident::settings_content(
                runtime,
                hotkeys,
                self.color,
                |_, _| Ok(()),
            )),
        ) {
            Ok(window) => {
                window.window().request_redraw();
                self.settings = Some(window);
            }
            Err(err) => {
                self.error = Some(err);
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let close = self.settings.as_mut().is_some_and(|window| {
            window.window_id() == window_id && window.handle_event(event_loop, &event)
        });
        if close {
            self.settings = None;
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        match self.settings.as_ref().and_then(|window| window.deadline()) {
            Some(deadline) if Instant::now() >= deadline => {
                if let Some(window) = &self.settings {
                    window.window().request_redraw();
                }
            }
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

/// Exercise the exact selection → Crop path used by the overlay's 贴图 button
/// without any GUI interaction. The synthetic frame makes it reproducible.
pub(super) fn pin_crop_probe(kind: RendererKind) -> anyhow::Result<()> {
    iris_native::init_process();
    let event_loop = super::display_event_loop()?;
    let mut app = PinCropProbe {
        kind,
        host: None,
        session: None,
        line: None,
        error: None,
        done: false,
    };
    event_loop.run_app(&mut app)?;
    if let Some(line) = app.line {
        println!("{line}");
    }
    match app.error {
        Some(err) => Err(anyhow!(err)),
        None => Ok(()),
    }
}

struct PinCropProbe {
    kind: RendererKind,
    host: Option<Box<dyn iris_render::RendererHost>>,
    session: Option<OverlaySession>,
    line: Option<String>,
    error: Option<String>,
    done: bool,
}

impl ApplicationHandler for PinCropProbe {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.done || self.session.is_some() {
            return;
        }
        let result = (|| -> anyhow::Result<()> {
            let platform = make_platform()?;
            let monitor = platform
                .capture
                .monitor_at_pointer()
                .or_else(|| platform.capture.monitors().into_iter().next())
                .ok_or_else(|| anyhow!("no monitor under cursor"))?;
            let can_present = platform.window.can_present_before_show();
            let mut host =
                iris_render::host(self.kind, false, false, false, iris_native::importer());
            let frame = synthetic_frame(monitor);
            let ocr = iris_native::ocr_service();
            let session =
                OverlaySession::new(event_loop, frame, true, None, platform, ocr, host.as_mut())
                    .map_err(|e| anyhow!("overlay: {e}"))?;
            if can_present {
                session.window().set_visible(false);
            }
            session.window().request_redraw();
            self.host = Some(host);
            self.session = Some(session);
            Ok(())
        })();
        if let Err(err) = result {
            self.error = Some(format!("{err:#}"));
            self.done = true;
            event_loop.exit();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.done || !matches!(event, WindowEvent::RedrawRequested) {
            return;
        }
        let Some(mut session) = self.session.take() else {
            return;
        };
        if session.window().id() != window_id {
            self.session = Some(session);
            return;
        }
        self.done = true;
        let result = (|| -> anyhow::Result<String> {
            let _ = session.handle_event(event_loop, &WindowEvent::RedrawRequested);
            let (crop, screen) = session.take_pin_crop().map_err(|e| anyhow!("crop: {e}"))?;
            let expected = crop.width as usize * crop.height as usize * 4;
            if crop.rgba.len() != expected {
                anyhow::bail!("crop has {} bytes, expected {expected}", crop.rgba.len());
            }
            Ok(format!(
                "pin crop probe ({:?}): {}x{} rgba={} screen=({},{} {}x{})",
                self.kind,
                crop.width,
                crop.height,
                crop.rgba.len(),
                screen.x,
                screen.y,
                screen.w,
                screen.h
            ))
        })();
        drop(session);
        self.host = None;
        match result {
            Ok(line) => self.line = Some(line),
            Err(err) => self.error = Some(format!("{err:#}")),
        }
        event_loop.exit();
    }
}

pub(super) fn synthetic_frame(monitor: MonitorInfo) -> CapturedFrame {
    let width = monitor.bounds_phys.width_u32().max(1);
    let height = monitor.bounds_phys.height_u32().max(1);
    let mut bytes = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height {
        for x in 0..width {
            let o = (y as usize * width as usize + x as usize) * 4;
            let r = (x * 255 / width.max(1)) as u8;
            let g = (y * 255 / height.max(1)) as u8;
            let b = if (x / 64 + y / 64) % 2 == 0 {
                0x30
            } else {
                0xD0
            };
            bytes[o] = b;
            bytes[o + 1] = g;
            bytes[o + 2] = r;
            bytes[o + 3] = 0xFF;
        }
    }
    CapturedFrame {
        width,
        height,
        stride: width as usize * 4,
        format: iris_core::frame::FrameFormat::Bgra8Srgb,
        bytes: Arc::from(bytes.into_boxed_slice()),
        shared: None,
        monitor,
        color_state: iris_core::color::ColorState::SDR,
    }
}

pub(super) fn renderer_diff() -> anyhow::Result<()> {
    run_renderer_compare(false)
}

/// Compare both backends with one representative of every annotation op.
pub(super) fn annotation_probe() -> anyhow::Result<()> {
    run_renderer_compare(true)
}

fn run_renderer_compare(annotations: bool) -> anyhow::Result<()> {
    iris_native::init_process();
    let event_loop = super::display_event_loop()?;
    let mut app = RendererDiffProbe {
        report: Vec::new(),
        done: false,
        error: false,
        annotations,
        pending_kinds: Vec::new(),
        active: None,
        first: None,
        monitor: None,
        platform: None,
        ocr: None,
    };
    event_loop.run_app(&mut app)?;
    for line in &app.report {
        println!("{line}");
    }
    if app.error {
        std::process::exit(1);
    }
    Ok(())
}

struct ActiveDiffSession {
    kind: RendererKind,
    _host: Box<dyn iris_render::RendererHost>,
    session: OverlaySession,
}

struct RendererDiffProbe {
    report: Vec<String>,
    done: bool,
    error: bool,
    annotations: bool,
    pending_kinds: Vec<RendererKind>,
    active: Option<ActiveDiffSession>,
    first: Option<Vec<u8>>,
    monitor: Option<MonitorInfo>,
    platform: Option<iris_platform::Platform>,
    ocr: Option<Arc<iris_ocr::OcrService>>,
}

impl RendererDiffProbe {
    fn start_next(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<bool> {
        let Some(kind) = self.pending_kinds.pop() else {
            return Ok(false);
        };
        let platform = self
            .platform
            .clone()
            .ok_or_else(|| anyhow!("platform missing"))?;
        let monitor = self
            .monitor
            .clone()
            .ok_or_else(|| anyhow!("monitor missing"))?;
        let ocr = self.ocr.clone().ok_or_else(|| anyhow!("ocr missing"))?;
        let can_present = platform.window.can_present_before_show();
        let mut host = iris_render::host(kind, false, false, false, iris_native::importer());
        let mut session = OverlaySession::prepare(
            event_loop,
            monitor.clone(),
            None,
            platform,
            ocr,
            host.as_mut(),
        )
        .map_err(|e| anyhow!("{kind:?} prepare: {e}"))?;
        let mut frame = synthetic_frame(monitor);
        session
            .attach(&mut frame)
            .map_err(|e| anyhow!("{kind:?} attach: {e}"))?;
        if can_present {
            session.window().set_visible(false);
        }
        session.window().request_redraw();
        self.active = Some(ActiveDiffSession {
            kind,
            _host: host,
            session,
        });
        Ok(true)
    }

    fn finish_active(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
        let Some(mut active) = self.active.take() else {
            return Ok(());
        };
        let kind = active.kind;
        let session = &mut active.session;
        let _ = session.handle_event(event_loop, &WindowEvent::RedrawRequested);
        let (width, height) = session.renderer().frame_size();
        if width == 0 || height == 0 {
            anyhow::bail!("{kind:?}: empty frame");
        }
        if self.annotations {
            use iris_core::geometry::RectI as ProbeRect;
            use iris_core::mask::Mask as ProbeMask;
            use iris_core::render::CompositeOp;
            let effects = [
                CompositeOp::Mosaic {
                    rect: ProbeRect::new(
                        (width / 4) as i32,
                        (height / 4) as i32,
                        (width / 5) as i32,
                        (height / 5) as i32,
                    ),
                    block: 12,
                },
                CompositeOp::Blur {
                    rect: ProbeRect::new(
                        (width / 2) as i32,
                        (height / 4) as i32,
                        (width / 5) as i32,
                        (height / 5) as i32,
                    ),
                    radius: 6.0,
                },
                CompositeOp::MaskedMosaic {
                    mask: ProbeMask {
                        rect: ProbeRect::new(
                            (width / 4) as i32,
                            (height / 2) as i32,
                            (width / 5) as i32,
                            (height / 5) as i32,
                        ),
                        data: vec![255u8; ((width / 5) * (height / 5)) as usize].into(),
                    },
                    block: 8,
                },
            ];
            let renderer = session.renderer_mut();
            let full = ProbeRect::new(0, 0, width as i32, height as i32);
            for (index, op) in effects.iter().enumerate() {
                renderer.rebuild(&[]).map_err(anyhow::Error::msg)?;
                renderer.preview_effect(Some(op));
                let _ = renderer.render(None).map_err(anyhow::Error::msg)?;
                let preview = renderer.read_crop(full).map_err(anyhow::Error::msg)?;
                renderer.preview_effect(None);
                renderer
                    .rebuild(std::slice::from_ref(op))
                    .map_err(anyhow::Error::msg)?;
                let _ = renderer.render(None).map_err(anyhow::Error::msg)?;
                let commit = renderer.read_crop(full).map_err(anyhow::Error::msg)?;
                let (diff, max_delta, _) = compare_rgba(&preview, &commit);
                self.report.push(format!(
                    "{kind:?} preview-vs-commit effect#{index}: differing_pixels={diff} max_delta={max_delta}"
                ));
                if diff != 0 {
                    anyhow::bail!(
                        "{kind:?} preview-vs-commit mismatch on effect#{index}: {diff} pixels, max {max_delta}"
                    );
                }
            }
            renderer.rebuild(&[]).map_err(anyhow::Error::msg)?;
        }
        let rgba = if self.annotations {
            session.set_test_annotations(probe_annotations(width, height));
            let _ = session.handle_event(event_loop, &WindowEvent::RedrawRequested);
            session
                .renderer()
                .read_crop(RectI::new(0, 0, width as i32, height as i32))
                .map_err(|e| anyhow!("{kind:?} readback: {e}"))?
        } else {
            let (_, rgba) = session
                .renderer()
                .read_base_crop(RectI::new(0, 0, width as i32, height as i32))
                .map_err(|e| anyhow!("{kind:?} readback: {e}"))?;
            rgba
        };
        self.report.push(format!(
            "{kind:?}: {}x{} bytes={}{}",
            width,
            height,
            rgba.len(),
            if self.annotations { " (annotated)" } else { "" }
        ));
        if std::env::var_os("IRISPICK_DIFF_DUMP").is_some() {
            let png =
                iris_core::export::encode_sdr_png(width, height, &rgba).map_err(|e| anyhow!(e))?;
            let path = format!("target/annotation-diff-{kind:?}.png");
            std::fs::write(&path, png)?;
            self.report.push(format!("{kind:?}: dumped {path}"));
        }
        if let Some(first) = &self.first {
            let (diff_pixels, max_delta, mean_delta) = compare_rgba(first, &rgba);
            self.report.push(format!(
                "{kind:?} vs first: differing_pixels={diff_pixels} max_delta={max_delta} mean_delta={mean_delta:.4}"
            ));
        } else {
            self.first = Some(rgba);
        }
        Ok(())
    }
}

impl ApplicationHandler for RendererDiffProbe {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.done || self.active.is_some() {
            return;
        }
        let init = (|| -> anyhow::Result<()> {
            let platform = make_platform()?;
            let monitor = platform
                .capture
                .monitor_at_pointer()
                .or_else(|| platform.capture.monitors().into_iter().next())
                .ok_or_else(|| anyhow!("no monitor under cursor"))?;
            #[cfg(all(windows, feature = "wgpu-backend"))]
            let mut kinds = vec![RendererKind::Wgpu, RendererKind::D3d11];
            #[cfg(all(windows, not(feature = "wgpu-backend")))]
            let mut kinds = vec![RendererKind::D3d11];
            #[cfg(not(windows))]
            let mut kinds = vec![RendererKind::Wgpu];
            kinds.reverse();
            self.pending_kinds = kinds;
            self.monitor = Some(monitor);
            self.platform = Some(platform);
            self.ocr = Some(iris_native::ocr_service());
            if !self.start_next(event_loop)? {
                self.done = true;
                event_loop.exit();
            }
            Ok(())
        })();
        if let Err(err) = init {
            self.report.push(format!("renderer diff failed: {err:#}"));
            self.error = true;
            self.done = true;
            event_loop.exit();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.done || !matches!(event, WindowEvent::RedrawRequested) {
            return;
        }
        let matches = self
            .active
            .as_ref()
            .is_some_and(|active| active.session.window().id() == window_id);
        if !matches {
            return;
        }
        let step = self
            .finish_active(event_loop)
            .and_then(|()| self.start_next(event_loop));
        match step {
            Ok(true) => {}
            Ok(false) => {
                self.done = true;
                event_loop.exit();
            }
            Err(err) => {
                self.report.push(format!("renderer diff failed: {err:#}"));
                self.error = true;
                self.done = true;
                event_loop.exit();
            }
        }
    }
}

/// One representative of every annotation family and GPU op.
fn probe_annotations(width: u32, height: u32) -> Vec<iris_core::annotation::Annotation> {
    use iris_core::annotation::{
        Annotation, ArrowKind, ArrowText, EffectArea, EndMarker, GeometryShape, HighlighterBlend,
        HighlighterMode, LineStyle, MosaicMode, NumberForm, NumberStyle, Stroke, TextBackground,
        TextStroke, TextStyle, TextWrap,
    };
    use iris_core::color::LinearRgba;
    use iris_core::geometry::{PointF, RectF};

    let red = LinearRgba::opaque(1.0, 0.0382, 0.0265);
    let green = LinearRgba::opaque(0.0331, 0.5209, 0.0831);
    let blue = LinearRgba::opaque(0.0044, 0.2061, 1.0);
    let w = width as f32;
    let h = height as f32;
    let anns = vec![
        Annotation::Geometry {
            rect: RectF::new(w * 0.04, h * 0.08, w * 0.18, h * 0.14),
            shape: GeometryShape::Rect,
            corner: 24.0,
            start_deg: 0.0,
            sweep_deg: 360.0,
            inner: 0.0,
            stroke: Stroke {
                color: red,
                width: 6.0,
                style: LineStyle::Dashed,
                opacity: 0.9,
            },
            fill: Some(LinearRgba { a: 0.35, ..green }),
            rotation: 0.0,
        },
        Annotation::Geometry {
            rect: RectF::new(w * 0.26, h * 0.08, w * 0.16, h * 0.16),
            shape: GeometryShape::Ellipse,
            corner: 0.0,
            start_deg: 30.0,
            sweep_deg: 280.0,
            inner: 0.45,
            stroke: Stroke {
                color: blue,
                width: 5.0,
                style: LineStyle::DashDot,
                opacity: 1.0,
            },
            fill: Some(LinearRgba { a: 0.5, ..blue }),
            rotation: 0.3,
        },
        Annotation::Arrow {
            from: PointF {
                x: w * 0.45,
                y: h * 0.12,
            },
            to: PointF {
                x: w * 0.62,
                y: h * 0.24,
            },
            curve: 80.0,
            kind: ArrowKind::Solid,
            double: false,
            stroke: Stroke {
                color: red,
                width: 5.0,
                style: LineStyle::Solid,
                opacity: 1.0,
            },
            text: Some(ArrowText {
                text: "箭头说明".into(),
                follow: false,
                font_px: 28.0,
                bold: true,
                italic: false,
                color: None,
                background: Some(LinearRgba { a: 0.8, ..green }),
            }),
        },
        Annotation::Polyline {
            points: vec![
                PointF {
                    x: w * 0.05,
                    y: h * 0.32,
                },
                PointF {
                    x: w * 0.15,
                    y: h * 0.26,
                },
                PointF {
                    x: w * 0.20,
                    y: h * 0.40,
                },
                PointF {
                    x: w * 0.32,
                    y: h * 0.34,
                },
            ],
            curve: true,
            fill: None,
            start: EndMarker::Dot,
            end: EndMarker::Arrow,
            stroke: Stroke {
                color: blue,
                width: 4.0,
                style: LineStyle::Wave,
                opacity: 1.0,
            },
        },
        Annotation::Pen {
            points: (0..24)
                .map(|i| PointF {
                    x: w * 0.36 + i as f32 * 8.0,
                    y: h * 0.32 + (i as f32 * 0.5).sin() * 18.0,
                })
                .collect(),
            stroke: Stroke {
                color: red,
                width: 5.0,
                style: LineStyle::Solid,
                opacity: 1.0,
            },
            smooth: true,
        },
        Annotation::Highlighter {
            mode: HighlighterMode::Rect,
            points: vec![
                PointF {
                    x: w * 0.05,
                    y: h * 0.44,
                },
                PointF {
                    x: w * 0.30,
                    y: h * 0.50,
                },
            ],
            color: LinearRgba::opaque(1.0, 0.7, 0.0),
            width: 18.0,
            blend: HighlighterBlend::Multiply,
            opacity: 0.7,
        },
        Annotation::Text {
            origin: PointF {
                x: w * 0.36,
                y: h * 0.44,
            },
            text: "文本描边与背景".into(),
            style: TextStyle {
                color: LinearRgba::opaque(1.0, 1.0, 1.0),
                font_px: 42.0,
                family: None,
                bold: true,
                italic: false,
                stroke: Some(TextStroke {
                    color: LinearRgba::opaque(0.0, 0.0, 0.0),
                    width: 3.0,
                }),
                background: Some(TextBackground {
                    color: blue,
                    opacity: 0.8,
                    corner: 8.0,
                    padding: 8.0,
                }),
            },
            rotation: 0.2,
            pointer: Some(PointF {
                x: w * 0.36,
                y: h * 0.62,
            }),
            wrap: TextWrap::Word,
        },
        Annotation::Number {
            center: PointF {
                x: w * 0.62,
                y: h * 0.44,
            },
            n: 7,
            color: red,
            form: NumberForm::Roman,
            style: NumberStyle::StrokedCircle,
            size: 52.0,
            arrow: Some(PointF {
                x: w * 0.68,
                y: h * 0.55,
            }),
            arrow_width: 3.0,
            label: Some(iris_core::annotation::NumberLabel {
                text: "步骤说明".into(),
            }),
        },
        Annotation::Spotlight {
            rect: RectF::new(w * 0.60, h * 0.08, w * 0.16, h * 0.14),
            ellipse: true,
            corner: 0.0,
            opacity: 0.7,
            stroke: Some(Stroke {
                color: green,
                width: 5.0,
                style: LineStyle::Solid,
                opacity: 1.0,
            }),
        },
        Annotation::Effect {
            area: EffectArea::Rect(RectF::new(w * 0.74, h * 0.08, w * 0.10, h * 0.12)),
            mode: MosaicMode::Mosaic,
            strength: 16.0,
            color: LinearRgba::opaque(0.0, 0.0, 0.0),
            corner: 12.0,
            rotation: 0.15,
        },
        Annotation::Effect {
            area: EffectArea::Rect(RectF::new(w * 0.86, h * 0.08, w * 0.10, h * 0.12)),
            mode: MosaicMode::Blur,
            strength: 12.0,
            color: LinearRgba::opaque(0.0, 0.0, 0.0),
            corner: 18.0,
            rotation: -0.12,
        },
        Annotation::Effect {
            area: EffectArea::Rect(RectF::new(w * 0.74, h * 0.24, w * 0.10, h * 0.08)),
            mode: MosaicMode::Solid,
            strength: 12.0,
            color: LinearRgba::opaque(0.0, 0.0, 0.0),
            corner: 0.0,
            rotation: 0.0,
        },
        Annotation::Effect {
            area: EffectArea::Brush {
                points: vec![
                    PointF {
                        x: w * 0.55,
                        y: h * 0.72,
                    },
                    PointF {
                        x: w * 0.62,
                        y: h * 0.76,
                    },
                    PointF {
                        x: w * 0.70,
                        y: h * 0.72,
                    },
                ],
                width: 42.0,
            },
            mode: MosaicMode::Mosaic,
            strength: 14.0,
            color: LinearRgba::opaque(0.0, 0.0, 0.0),
            corner: 0.0,
            rotation: 0.0,
        },
        Annotation::Effect {
            area: EffectArea::Brush {
                points: vec![
                    PointF {
                        x: w * 0.55,
                        y: h * 0.82,
                    },
                    PointF {
                        x: w * 0.70,
                        y: h * 0.84,
                    },
                ],
                width: 36.0,
            },
            mode: MosaicMode::Blur,
            strength: 10.0,
            color: LinearRgba::opaque(0.0, 0.0, 0.0),
            corner: 0.0,
            rotation: 0.0,
        },
        Annotation::Eraser {
            area: EffectArea::Brush {
                points: vec![
                    PointF {
                        x: w * 0.08,
                        y: h * 0.10,
                    },
                    PointF {
                        x: w * 0.20,
                        y: h * 0.18,
                    },
                ],
                width: 40.0,
            },
        },
        Annotation::Eraser {
            area: EffectArea::Rect(RectF::new(w * 0.37, h * 0.45, w * 0.04, h * 0.05)),
        },
    ];
    anns
}

fn compare_rgba(a: &[u8], b: &[u8]) -> (usize, u8, f64) {
    let len = a.len().min(b.len());
    let mut differing = 0usize;
    let mut max_delta = 0u8;
    let mut sum_delta = 0u64;
    for index in 0..len {
        let delta = a[index].abs_diff(b[index]);
        if delta != 0 {
            differing += 1;
        }
        max_delta = max_delta.max(delta);
        sum_delta += delta as u64;
    }
    let mean = if len == 0 {
        0.0
    } else {
        sum_delta as f64 / len as f64
    };
    (differing, max_delta, mean)
}

#[cfg(feature = "wgpu-backend")]
pub(super) fn hdr_probe() -> anyhow::Result<()> {
    let event_loop = super::display_event_loop()?;
    let mut app = ProbeApp::default();
    event_loop.run_app(&mut app)?;
    for line in &app.report {
        println!("{line}");
    }
    if app.error {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(not(feature = "wgpu-backend"))]
pub(super) fn hdr_probe() -> anyhow::Result<()> {
    anyhow::bail!("--hdr-probe requires the wgpu backend; rebuild with the `wgpu-backend` feature")
}

pub(super) fn capture_probe(
    at_x: Option<u32>,
    at_y: Option<u32>,
    repeat: u32,
) -> anyhow::Result<()> {
    iris_native::init_process();

    let platform = make_platform()?;
    let monitors = platform.capture.monitors();
    if monitors.is_empty() {
        anyhow::bail!("no monitors");
    }
    for m in &monitors {
        println!(
            "monitor[{}] {} bounds={:?} scale={:.2} luid=0x{:x} hdr={:?}",
            m.id,
            m.device_name,
            m.bounds_phys,
            m.scale,
            m.adapter_luid,
            m.hdr
                .map(|h| (h.sdr_white_nits, h.max_full_frame_nits, h.min_nits))
        );
    }

    let target = platform
        .capture
        .monitor_at_pointer()
        .or_else(|| monitors.into_iter().next())
        .ok_or_else(|| anyhow!("no monitor under cursor"))?;
    println!(
        "capturing {} bounds={:?} hdr_metadata={}",
        target.device_name,
        target.bounds_phys,
        target.hdr.is_some()
    );

    let repeat = repeat.max(1);
    let mut last = None;
    for n in 0..repeat {
        let started = Instant::now();
        let frame = platform.capture.capture(&target, false)?;
        println!(
            "capture {}/{}: {} ms",
            n + 1,
            repeat,
            started.elapsed().as_millis()
        );
        // Cold-session measurement: closing the stream between repeats makes
        // every capture pay the session rebuild like a first shot. The resident
        // keeps the session alive through its park window.
        platform.capture.end_capture();
        last = Some(frame);
        if n + 1 < repeat {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    let frame = last.expect("at least one capture");

    println!(
        "capture ok: {}x{} format={:?} stride={} bytes={} mode={}",
        frame.width,
        frame.height,
        frame.format,
        frame.stride,
        frame.bytes.len(),
        if frame.format.is_hdr() { "HDR" } else { "SDR" }
    );
    println!(
        "color_state: sdr_white={:.1} max={:.1} s={:.3}",
        frame.color_state.sdr_white_nits,
        frame.color_state.max_nits,
        frame.color_state.sdr_scale()
    );

    let cx = at_x.unwrap_or(frame.width / 2).min(frame.width - 1);
    let cy = at_y.unwrap_or(frame.height / 2).min(frame.height - 1);
    let tone = frame
        .format
        .is_hdr()
        .then(|| iris_core::color::load_app_tonemap(&frame.color_state));
    if let Some(tone) = tone {
        println!(
            "tonemap: paper={:.0} peak={:.0} exposure={:.2} knee={:.2} shoulder={:.2} toe={:+.2} contrast={:+.2}",
            tone.paper_white_nits,
            tone.peak_nits,
            tone.exposure,
            tone.knee,
            tone.shoulder,
            tone.toe,
            tone.contrast
        );
    } else {
        println!("tonemap: inactive (SDR)");
    }
    if let Some(px) = frame.linear_pixel(cx, cy) {
        let [r, g, b] = if let Some(tone) = tone {
            let sdr = tone.to_srgb8(px);
            [sdr.r, sdr.g, sdr.b]
        } else {
            // The SDR renderer copies BGRA8 directly, even with a custom HDR preset.
            let i = cy as usize * frame.stride + cx as usize * frame.bytes_per_pixel();
            [frame.bytes[i + 2], frame.bytes[i + 1], frame.bytes[i]]
        };
        println!(
            "center ({cx},{cy}) linear=({:.4},{:.4},{:.4}) sdr=#{r:02X}{g:02X}{b:02X}",
            px.r, px.g, px.b
        );
    }

    Ok(())
}

pub(super) fn tonemap_probe() -> anyhow::Result<()> {
    use iris_core::color::{ColorState, ToneMapSettings};

    iris_native::init_process();
    let platform = make_platform()?;
    let target = platform
        .capture
        .monitor_at_pointer()
        .or_else(|| platform.capture.monitors().into_iter().next());
    let color = match &target {
        Some(m) => m.hdr.map(|h| h.color_state()).unwrap_or(ColorState::SDR),
        None => ColorState::SDR,
    };
    if let Some(m) = &target {
        println!(
            "monitor: {} bounds={:?} hdr={:?}",
            m.device_name, m.bounds_phys, m.hdr
        );
    }
    let show = |label: &str, s: &ToneMapSettings| {
        println!(
            "{label}: paper={:.0} peak={:.0} exposure={:.2} knee={:.2} shoulder={:.2} toe={:+.2} contrast={:+.2}",
            s.paper_white_nits, s.peak_nits, s.exposure, s.knee, s.shoulder, s.toe, s.contrast
        );
    };
    show("defaults", &ToneMapSettings::for_frame(&color));
    show("effective", &iris_core::color::load_app_tonemap(&color));
    match iris_core::color::app_tonemap_path() {
        Some(path) => println!(
            "app curve: {} ({})",
            path.display(),
            if path.exists() { "present" } else { "absent" }
        ),
        None => println!("app curve: none (no APPDATA/IRISPICK_CONFIG_DIR)"),
    }
    Ok(())
}

pub(super) fn save_tonemap() -> anyhow::Result<()> {
    use iris_core::color::{ColorState, ToneMapSettings};

    iris_native::init_process();
    let platform = make_platform()?;
    let target = platform
        .capture
        .monitor_at_pointer()
        .or_else(|| platform.capture.monitors().into_iter().next());
    let color = target
        .as_ref()
        .and_then(|m| m.hdr)
        .map(|h| h.color_state())
        .unwrap_or(ColorState::SDR);
    let settings = iris_core::color::load_app_tonemap(&color);
    let path = iris_core::color::save_app_tonemap(&settings, &color).map_err(|e| anyhow!(e))?;
    println!(
        "wrote {} (paper={:.0} peak={:.0} exposure={:.2} knee={:.2} shoulder={:.2} toe={:+.2} contrast={:+.2})",
        path.display(),
        settings.paper_white_nits,
        settings.peak_nits,
        settings.exposure,
        settings.knee,
        settings.shoulder,
        settings.toe,
        settings.contrast
    );
    let _ = ToneMapSettings::for_frame(&color);
    Ok(())
}

#[cfg(feature = "wgpu-backend")]
#[derive(Default)]
struct ProbeApp {
    report: Vec<String>,
    done: bool,
    error: bool,
}

#[cfg(feature = "wgpu-backend")]
impl ApplicationHandler for ProbeApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.done {
            return;
        }
        self.done = true;
        match iris_render::hdr_report(event_loop) {
            Ok(lines) => self.report = lines,
            Err(err) => {
                self.report.push(format!("probe failed: {err}"));
                self.error = true;
            }
        }
        event_loop.exit();
    }

    fn window_event(&mut self, _el: &ActiveEventLoop, _id: WindowId, _event: WindowEvent) {}
}

pub(super) fn inspect_png(path: &std::path::Path) -> anyhow::Result<()> {
    let data = std::fs::read(path).map_err(|e| anyhow!("read {}: {e}", path.display()))?;
    if data.len() < 8 || &data[..8] != b"\x89PNG\r\n\x1a\n" {
        anyhow::bail!("not a PNG file");
    }
    let mut offset = 8;
    let mut width = 0;
    let mut height = 0;
    let mut bit_depth = 0;
    let mut color_type = 0;
    let mut cicp: Option<[u8; 4]> = None;
    let mut srgb = false;
    let mut phys: Option<(u32, u8)> = None;
    while offset + 12 <= data.len() {
        let len = u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
        let kind = &data[offset + 4..offset + 8];
        if offset + 12 + len > data.len() {
            break;
        }
        let body = &data[offset + 8..offset + 8 + len];
        match kind {
            b"IHDR" if body.len() >= 10 => {
                width = u32::from_be_bytes(body[0..4].try_into().unwrap());
                height = u32::from_be_bytes(body[4..8].try_into().unwrap());
                bit_depth = body[8];
                color_type = body[9];
            }
            b"cICP" if body.len() >= 4 => {
                cicp = Some([body[0], body[1], body[2], body[3]]);
            }
            b"sRGB" => srgb = true,
            b"pHYs" if body.len() >= 9 => {
                phys = Some((u32::from_be_bytes(body[0..4].try_into().unwrap()), body[8]));
            }
            b"IDAT" => break,
            _ => {}
        }
        offset += 12 + len;
    }
    println!("width={width} height={height} bit_depth={bit_depth} color_type={color_type}");
    match cicp {
        Some(c) => println!("cicp={}/{}/{}/{}", c[0], c[1], c[2], c[3]),
        None => println!("cicp=none"),
    }
    println!("srgb={srgb}");
    if let Some((x, unit)) = phys {
        println!("phys={x} unit={unit}");
    }
    Ok(())
}
