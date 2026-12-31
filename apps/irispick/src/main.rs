//! IrisPick entry point: resident tray app plus development probes.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(feature = "wgpu-backend")]
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use clap::Parser;
use iris_config::{HotkeySettings, RuntimeSettings};
use iris_element::{DetectorConfig, ElementDetection, ElementQuery, PointI, UiElementDetector};
use iris_platform::Platform;
use iris_render::{ABOUT_WINDOW_SIZE, RendererKind, SimpleWindowOptions};
#[cfg(feature = "wgpu-backend")]
use winit::application::ApplicationHandler;
#[cfg(feature = "wgpu-backend")]
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
#[cfg(feature = "wgpu-backend")]
use winit::window::{Window, WindowId};

mod probes;
mod resident;
mod update;

use probes::*;
use resident::{StartupPin, run_resident};

/// True when this binary includes the wgpu renderer. Windows builds compiled
/// with `--no-default-features` (release artifacts) are D3D11-only.
pub(crate) const WGPU_BACKEND_AVAILABLE: bool =
    cfg!(not(windows)) || cfg!(feature = "wgpu-backend");

/// True when this binary includes the D3D11 renderer (Windows only).
pub(crate) const D3D11_BACKEND_AVAILABLE: bool = cfg!(windows);

/// Logical dimensions of the monitor new windows open on. Wayland reports
/// no primary monitor through winit and only an integer output scale, so ask
/// the platform layer for the compositor's fractional logical size first.
fn monitor_logical_size(event_loop: &ActiveEventLoop) -> Option<(f64, f64)> {
    if let Some(size) = iris_native::logical_monitor_size() {
        return Some(size);
    }
    let monitor = event_loop
        .primary_monitor()
        .or_else(|| event_loop.available_monitors().next())?;
    let scale = monitor.scale_factor().max(0.5);
    let size = monitor.size();
    (size.width > 0 && size.height > 0).then(|| {
        (
            f64::from(size.width) / scale,
            f64::from(size.height) / scale,
        )
    })
}

/// Clamp a logical design size to 90% of the monitor so the window stays
/// usable on smaller desktops.
fn clamp_logical_window_size(design: (f64, f64), monitor: Option<(f64, f64)>) -> (u32, u32) {
    let (mut width, mut height) = design;
    if let Some((monitor_width, monitor_height)) = monitor
        && monitor_width > 0.0
        && monitor_height > 0.0
    {
        width = width.min(monitor_width * 0.9);
        height = height.min(monitor_height * 0.9);
    }
    (
        (width.round() as u32).max(1),
        (height.round() as u32).max(1),
    )
}

/// Default settings window geometry in logical points, clamped to the
/// monitor so the window fits smaller desktops. The window system applies the
/// actual scale factor, which keeps the size right on fractional Wayland
/// desktops as well as integer HiDPI displays.
pub(crate) fn settings_window_options(event_loop: &ActiveEventLoop) -> SimpleWindowOptions {
    let size = clamp_logical_window_size((1100.0, 820.0), monitor_logical_size(event_loop));
    SimpleWindowOptions::new(iris_i18n::t("IrisPick Settings"), size)
        .logical_size(true)
        .platform_attributes(Some(iris_native::window_attributes))
        .resizable(true)
        .close_on_escape(false)
}

/// About-window geometry in logical points, scaled by the window system.
pub(crate) fn about_window_options(event_loop: &ActiveEventLoop) -> SimpleWindowOptions {
    let (width, height) = ABOUT_WINDOW_SIZE;
    let size = clamp_logical_window_size(
        (f64::from(width), f64::from(height)),
        monitor_logical_size(event_loop),
    );
    SimpleWindowOptions::new(iris_i18n::t("About IrisPick"), size)
        .logical_size(true)
        .platform_attributes(Some(iris_native::window_attributes))
}

#[derive(Parser, Debug)]
#[command(name = "irispick", version, about = "HDR screenshot / pin tool")]
struct Args {
    /// Run in daemon mode: if another instance is already running, exit 0 quietly
    /// instead of asking it to open a screenshot.
    #[arg(long)]
    daemon: bool,
    /// Report adapters, surface formats and HDR display metadata, then exit.
    #[arg(long)]
    hdr_probe: bool,
    /// Report detected platform, session and active enhancements, then exit.
    #[arg(long)]
    diagnostics_probe: bool,
    /// Print the resident IPC socket path for this Linux display and exit.
    #[arg(long)]
    ipc_path: bool,
    /// Capture the monitor under the cursor and report the frame, then exit.
    #[arg(long)]
    capture_probe: bool,
    /// Print the effective HDR -> SDR curve settings and the config path.
    #[arg(long)]
    tonemap: bool,
    /// Write the effective curve settings to the app curve file and exit.
    #[arg(long)]
    save_tonemap: bool,
    /// Capture via the shared-texture path and import it into wgpu, then exit.
    #[arg(long)]
    zero_copy_probe: bool,
    /// Detect the window/UI element at the cursor (or --at-x/--at-y) and exit.

    #[arg(long)]
    ui_element_probe: bool,
    /// Query kind for --ui-element-probe: hit, parent or child.

    #[arg(long, default_value = "hit", value_parser = ["hit", "parent", "child"])]
    element_query: String,
    /// Number of parent/child steps for --ui-element-probe (default 1).

    #[arg(long, default_value_t = 1)]
    element_steps: u32,
    /// Frame pixel X for capture or signed screen coordinate for UI detection.
    #[arg(long, allow_negative_numbers = true)]
    at_x: Option<i32>,
    /// Frame pixel Y for capture or signed screen coordinate for UI detection.
    #[arg(long, allow_negative_numbers = true)]
    at_y: Option<i32>,
    /// Capture this many times in one process (capture-probe timing).
    #[arg(long, default_value_t = 1)]
    repeat: u32,
    /// Capture once and open the overlay directly (development mode).
    #[arg(long)]
    overlay: bool,
    /// Open the about window directly, using the selected renderer.
    #[arg(long)]
    about: bool,
    /// Open the settings window directly, using the selected renderer.
    #[arg(long)]
    settings: bool,
    /// Create a pin from the clipboard (image, image file or text), then stay resident.
    #[arg(long)]
    pin_clipboard: bool,
    /// Create pins from one or more image files, then stay resident.
    #[arg(long, value_name = "PATH")]
    pin_file: Vec<std::path::PathBuf>,
    /// Create a text pin with the given text, then stay resident.
    #[arg(long, value_name = "TEXT")]
    pin_text: Option<String>,
    /// Exit automatically after N seconds; for unattended pin probes.
    #[arg(long, value_name = "SECS")]
    pin_auto_exit: Option<u64>,
    /// Read back a synthetic selection crop exactly as the 贴图 button does, then exit.
    #[arg(long)]
    pin_crop_probe: bool,
    /// Render the synthetic frame with both backends and compare rgba output.
    #[arg(long)]
    renderer_diff: bool,
    /// Compare both backends with a representative set of every annotation op.
    #[arg(long)]
    annotation_probe: bool,
    /// Run local OCR on --ocr-file with the PP-OCRv6 engine, print the result, then exit.
    #[arg(long)]
    ocr_probe: bool,
    /// Input image for --ocr-probe (PNG/JPEG/WebP).
    #[arg(long, value_name = "PATH")]
    ocr_file: Option<std::path::PathBuf>,
    /// Emit the --ocr-probe result as JSON.
    #[arg(long)]
    ocr_json: bool,
    /// Override the OCR model directory (also IRISPICK_OCR_MODEL_DIR).
    #[arg(long, value_name = "PATH")]
    ocr_model_dir: Option<std::path::PathBuf>,
    /// ONNX Runtime intra-op threads for --ocr-probe (default: half the CPUs, max 4).
    #[arg(long)]
    ocr_threads: Option<usize>,
    /// Repeat OCR in one process to measure warm latency (default 1).
    #[arg(long, default_value_t = 1)]
    ocr_repeat: u32,
    /// Seed a demo annotation (with --overlay) for pipeline verification.
    #[arg(long)]
    demo: bool,
    /// With --overlay or --bench, synthesize a test frame instead of capturing
    /// the screen. Lets the overlay, canvas and fonts be verified without
    /// Screen Recording permission, and makes benchmarks comparable.
    #[arg(long)]
    synthetic_frame: bool,
    /// Print PNG header/chunk facts (bit depth, cICP, sRGB) and exit.
    #[arg(long, value_name = "PATH")]
    inspect: Option<std::path::PathBuf>,
    /// Windows renderer mode; other platforms always use wgpu.
    #[arg(long, value_name = "MODE", value_parser = ["d3d11", "wgpu"])]
    win_backend: Option<String>,
    /// Drive N screenshot cycles automatically, then quit (benchmark mode).
    #[arg(long)]
    bench: bool,
    /// Seconds between benchmark screenshots (default 6).
    #[arg(long, default_value_t = 6)]
    bench_gap: u64,
    /// Number of benchmark screenshots (default 3).
    #[arg(long, default_value_t = 3)]
    bench_cycles: u32,
}

/// One startup line with every effective setting, plus the raw `IRISPICK_*`
/// environment so an env override is never invisible in a log.
fn log_effective_config(
    settings: &RuntimeSettings,
    hotkeys: &HotkeySettings,
    kind: RendererKind,
    bench: Option<(u32, u64)>,
) {
    log::info!(
        "config: renderer={:?} park_secs={} wgpu_keep_gpu={} d3d11_keep_gpu={} zero_copy={} win_uia={} linux_elements={} linux_atspi={} launch_at_login={} check_updates_on_startup={} bench={:?} pin_opacity={} pin_passthrough_opacity={} pin_text_max_width={} pin_long_text_confirm={} hotkeys={}/{}/{}",
        kind,
        settings.park_secs,
        settings.wgpu_keep_gpu,
        settings.d3d11_keep_gpu,
        settings.zero_copy,
        settings.win_uia,
        settings.linux_elements,
        settings.linux_atspi,
        settings.launch_at_login,
        settings.check_updates_on_startup,
        bench,
        settings.pin_opacity,
        settings.pin_passthrough_opacity,
        settings.pin_text_max_width,
        settings.pin_long_text_confirm,
        hotkeys.screenshot.label(),
        hotkeys.pin_clipboard.label(),
        hotkeys.restore_pin.label(),
    );
    log::info!("config backend: preference={}", settings.win_backend);
    log::info!(
        "config save: format={:?} quality={} quick_path={} auto={}",
        settings.save.format,
        settings.save.quality,
        settings.save.quick_path,
        settings.save.auto_save,
    );
    log::info!(
        "config picker: magnifier={}x grid={} smooth={} formats={:?}",
        settings.magnifier_zoom,
        settings.magnifier_grid,
        settings.magnifier_smooth,
        settings
            .color_formats
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
    );
    let mut env: Vec<String> = std::env::vars_os()
        .filter_map(|(key, value)| {
            let key = key.to_str()?;
            key.starts_with("IRISPICK_")
                .then(|| format!("{key}={}", value.to_string_lossy()))
        })
        .collect();
    env.sort();
    log::info!("config env ({}): {}", env.len(), env.join(" "));
}

fn display_event_loop() -> anyhow::Result<EventLoop<()>> {
    let event_loop = EventLoop::new()?;
    iris_native::bind_display(event_loop.owned_display_handle());
    log_display_diagnostics();
    Ok(event_loop)
}

// Probe only after winit has claimed any inherited display connection.
fn log_display_diagnostics() {
    if !log::log_enabled!(log::Level::Debug) {
        return;
    }
    let diag = iris_native::system_diagnostics();
    log::debug!(
        "system: platform={} session={} compositor={} source={}",
        diag.platform,
        diag.session,
        diag.compositor,
        diag.detection_source
    );
}

fn renderer_kind(flag: Option<&str>, configured: &str) -> RendererKind {
    let value = flag
        .map(str::trim)
        .or_else(|| (!configured.eq_ignore_ascii_case("auto")).then(|| configured.trim()));
    let value = value.map(|value| value.to_ascii_lowercase());
    match value.as_deref() {
        #[cfg(feature = "wgpu-backend")]
        Some("wgpu") => RendererKind::Wgpu,
        #[cfg(all(windows, not(feature = "wgpu-backend")))]
        Some("wgpu") => {
            log::warn!("wgpu backend is not built into this binary; using the default backend");
            default_renderer_kind()
        }
        #[cfg(windows)]
        Some("d3d11") => RendererKind::D3d11,
        _ => default_renderer_kind(),
    }
}

fn default_renderer_kind() -> RendererKind {
    #[cfg(windows)]
    {
        RendererKind::D3d11
    }
    #[cfg(not(windows))]
    {
        RendererKind::Wgpu
    }
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    iris_native::run_process_helper().map_err(anyhow::Error::msg)?;
    let args = Args::parse();
    if args.ipc_path {
        use std::io::Write;
        let path = iris_native::ipc_path().map_err(anyhow::Error::msg)?;
        let mut out = std::io::stdout().lock();
        out.write_all(path.as_os_str().as_encoded_bytes())?;
        out.write_all(b"\n")?;
        return Ok(());
    }

    if args.ocr_probe {
        return probes::ocr_probe(
            args.ocr_file.as_deref(),
            args.ocr_json,
            args.ocr_model_dir.as_deref(),
            args.ocr_threads,
            args.ocr_repeat,
        );
    }

    if let Some(path) = args.inspect {
        return inspect_png(&path);
    }

    if args.ui_element_probe {
        return ui_element_probe(
            args.at_x,
            args.at_y,
            &args.element_query,
            args.element_steps,
        );
    }
    if args.diagnostics_probe {
        println!("{}", iris_native::system_diagnostics().format_report());
        return Ok(());
    }
    if args.capture_probe {
        let pixel = |v: Option<i32>| {
            v.map(u32::try_from)
                .transpose()
                .map_err(|_| anyhow!("capture pixel coordinates must be non-negative"))
        };
        return capture_probe(pixel(args.at_x)?, pixel(args.at_y)?, args.repeat);
    }
    if args.tonemap {
        return tonemap_probe();
    }
    if args.save_tonemap {
        return save_tonemap();
    }
    if args.zero_copy_probe {
        return zero_copy_probe();
    }
    let mut startup_pins = Vec::new();
    if args.pin_clipboard {
        startup_pins.push(StartupPin::Clipboard);
    }
    if !args.pin_file.is_empty() {
        startup_pins.push(StartupPin::Files(args.pin_file.clone()));
    }
    if let Some(text) = args.pin_text.clone() {
        startup_pins.push(StartupPin::Text(text));
    }
    let mut settings = RuntimeSettings::default();
    let mut hotkeys = HotkeySettings::default();
    match iris_config::load_settings_file() {
        Ok(Some(doc)) => {
            settings = doc.runtime;
            hotkeys = doc.hotkeys;
        }
        Ok(None) => {}
        Err(err) => log::warn!("settings file ignored: {err}"),
    }
    settings.apply_env();
    hotkeys.apply_env();
    let system_locale = iris_native::system_locale();
    iris_i18n::set_language(settings.resolve_language(system_locale.as_deref()));
    log::info!(
        "config language: preference={:?} system_locale={:?} active={:?}",
        settings.language,
        system_locale,
        iris_i18n::current(),
    );
    let kind = renderer_kind(args.win_backend.as_deref(), &settings.win_backend);
    let bench = args.bench.then_some((args.bench_cycles, args.bench_gap));
    log_effective_config(&settings, &hotkeys, kind, bench);
    if args.overlay {
        if args.synthetic_frame {
            return run_synthetic_overlay(args.demo, settings, kind);
        }
        return run_overlay(args.demo, settings, kind);
    }
    if args.hdr_probe {
        return hdr_probe();
    }
    if args.about {
        if iris_native::forward_to_resident(iris_native::AppEvent::About)
            .map_err(anyhow::Error::msg)?
        {
            return Ok(());
        }
        return run_about(kind);
    }
    if args.settings {
        if iris_native::forward_to_resident(iris_native::AppEvent::Settings)
            .map_err(anyhow::Error::msg)?
        {
            return Ok(());
        }
        return run_settings(kind, settings, hotkeys);
    }
    if args.pin_crop_probe {
        return pin_crop_probe(kind);
    }
    if args.renderer_diff {
        return probes::renderer_diff();
    }
    if args.annotation_probe {
        return probes::annotation_probe();
    }
    run_resident(
        settings,
        hotkeys,
        kind,
        bench,
        args.synthetic_frame,
        startup_pins,
        args.pin_auto_exit,
        args.daemon,
    )
}

/// Cursor position in physical screen pixels for the headless probe.
fn cursor_point() -> Option<PointI> {
    let (x, y) = iris_native::cursor_position()?;
    Some(PointI { x, y })
}
/// Headless check for the window/element detector.
fn ui_element_probe(
    at_x: Option<i32>,
    at_y: Option<i32>,
    query: &str,
    steps: u32,
) -> anyhow::Result<()> {
    iris_native::init_process();
    let detector: std::sync::Arc<dyn UiElementDetector> = iris_native::ui_detector();
    let point = match (at_x, at_y) {
        (Some(x), Some(y)) => PointI { x, y },
        _ => cursor_point().ok_or_else(|| anyhow!("no cursor position"))?,
    };
    let print = |label: &str, result: &ElementDetection| {
        let element = &result.element;
        println!(
            "{label} rect=({},{},{},{}) kind={} process={:?} class={:?} queue={}ms detect={}ms",
            element.rect.x,
            element.rect.y,
            element.rect.w,
            element.rect.h,
            element.kind.label(),
            element.process,
            element.class,
            result.queue_wait_ms,
            result.detection_ms,
        );
    };
    let wait = || -> anyhow::Result<ElementDetection> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = detector.take_results().pop() {
                return Ok(result);
            }
            if Instant::now() >= deadline {
                return Err(anyhow!("ui element probe timed out"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    let probe_settings = RuntimeSettings::from_env();
    let prefs = iris_native::element_preferences(&probe_settings);
    detector.configure(DetectorConfig {
        enabled: prefs.enabled,
        refine: prefs.refine,
        only_window: !prefs.controls,
        ..Default::default()
    });
    detector.request(ElementQuery::Hit(point));
    print("hit     ", &wait()?);
    for step in 0..steps {
        let query = match query {
            "parent" => ElementQuery::Parent(point),
            "child" => ElementQuery::Child(point),
            _ => break,
        };
        detector.request(query);
        print(&format!("step {step} "), &wait()?);
    }
    Ok(())
}

/// Capture through the platform shared-texture path and import into wgpu.
/// This is the headless regression check for the zero-copy pipeline. It works
/// on any display: the shared capture is imported, read back through wgpu,
/// and byte-compared against a CPU capture of the same screen.
#[cfg(feature = "wgpu-backend")]
fn zero_copy_probe() -> anyhow::Result<()> {
    iris_native::init_process();
    let event_loop = display_event_loop()?;
    let mut app = ZeroCopyProbeApp::default();
    event_loop.run_app(&mut app)?;
    for line in &app.report {
        println!("{line}");
    }
    if app.error {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(feature = "wgpu-backend")]
#[derive(Default)]
struct ZeroCopyProbeApp {
    report: Vec<String>,
    done: bool,
    error: bool,
}

#[cfg(feature = "wgpu-backend")]
impl ApplicationHandler for ZeroCopyProbeApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.done {
            return;
        }
        self.done = true;
        match zero_copy_probe_run(event_loop) {
            Ok(lines) => self.report = lines,
            Err(err) => {
                self.report.push(format!("zero-copy probe failed: {err:#}"));
                self.error = true;
            }
        }
        event_loop.exit();
    }

    fn window_event(&mut self, _el: &ActiveEventLoop, _id: WindowId, _event: WindowEvent) {}
}

#[cfg(feature = "wgpu-backend")]
fn zero_copy_probe_run(event_loop: &ActiveEventLoop) -> anyhow::Result<Vec<String>> {
    let platform = make_platform()?;
    let target = platform
        .capture
        .monitor_at_pointer()
        .or_else(|| platform.capture.monitors().into_iter().next())
        .ok_or_else(|| anyhow!("no monitor under cursor"))?;

    // A hidden window only exists to obtain a wgpu device for the same adapter.
    let window =
        Arc::new(event_loop.create_window(Window::default_attributes().with_visible(false))?);
    let instance = iris_render::instance_with_display(Some(event_loop.owned_display_handle()));
    let surface = instance.create_surface(window)?;
    let gpu = iris_render::GpuContext::for_surface(&instance, &surface)
        .map_err(|e| anyhow!("gpu: {e}"))?;

    let mut frame = platform
        .capture
        .capture(&target, true)
        .map_err(|e| anyhow!("capture: {e}"))?;
    platform.capture.end_capture();
    // The ScreenCast picker can select another output. Compare that
    // display even when the CPU capture uses a different backend.
    let target = frame.monitor.clone();
    let format = frame.format;
    let width = frame.width;
    let height = frame.height;
    let shared = frame
        .shared
        .take()
        .ok_or_else(|| anyhow!("capture returned CPU pixels; shared path was not exercised"))?;
    let texture = iris_native::importer()
        .import(&gpu.device, &gpu.queue, shared, width, height)
        .and_then(|result| result.into_texture())
        .map_err(|e| anyhow!("import: {e}"))?;
    let imported_format = texture.format();

    // Read the imported texture back and diff it against a plain CPU capture
    // of the same screen. FP16 rounding can differ by one step even on a
    // static desktop. The clock or cursor may change between captures.
    let shared_bytes = iris_render::read_texture_bytes(
        &gpu,
        &texture,
        width,
        height,
        format.bytes_per_pixel() as u32,
    )
    .map_err(|e| anyhow!("shared readback: {e}"))?;
    let cpu = platform
        .capture
        .capture(&target, false)
        .map_err(|e| anyhow!("cpu capture: {e}"))?;
    platform.capture.end_capture();

    let mut report = vec![
        format!("adapter: {}", gpu.adapter.get_info().name),
        format!(
            "monitor: {} {}x{} hdr={:?}",
            target.device_name, width, height, target.hdr
        ),
        format!(
            "shared import ok: {:?} (frame format {format:?}) {}x{}",
            imported_format, width, height
        ),
    ];
    if cpu.monitor.device_name != target.device_name
        || cpu.width != width
        || cpu.height != height
        || cpu.format != format
    {
        anyhow::bail!(
            "incompatible captures, GPU {} {width}x{height} {format:?}, CPU {} {}x{} {:?}",
            target.device_name,
            cpu.monitor.device_name,
            cpu.width,
            cpu.height,
            cpu.format
        );
    }
    let bpp = format.bytes_per_pixel();
    let row = width as usize * bpp;
    let mut differing_pixels = 0usize;
    let mut max_delta = 0u8;
    let mut beyond_rounding = 0usize;
    // FP16 is sign-magnitude. Map both signed zeros to the same rank.
    let half_rank = |value: [u8; 2]| {
        let bits = u16::from_le_bytes(value);
        let magnitude = (bits & 0x7fff) as i16;
        if bits & 0x8000 == 0 {
            magnitude
        } else {
            -magnitude
        }
    };
    for y in 0..height as usize {
        let shared_row = &shared_bytes[y * row..(y + 1) * row];
        let cpu_row = &cpu.bytes[y * cpu.stride..y * cpu.stride + row];
        for (s, c) in shared_row.chunks_exact(bpp).zip(cpu_row.chunks_exact(bpp)) {
            if s != c {
                differing_pixels += 1;
                if format.is_hdr()
                    && s.as_chunks::<2>()
                        .0
                        .iter()
                        .zip(c.as_chunks::<2>().0)
                        .any(|(&a, &b)| half_rank(a).abs_diff(half_rank(b)) > 1)
                {
                    beyond_rounding += 1;
                }
            }
            for (a, b) in s.iter().zip(c) {
                max_delta = max_delta.max(a.abs_diff(*b));
            }
        }
    }
    let total = width as usize * height as usize;
    report.push(format!(
        "a/b diff vs cpu readback: differing_pixels={}/{} ({:.4}%), max_delta={}",
        differing_pixels,
        total,
        differing_pixels as f64 / total as f64 * 100.0,
        max_delta
    ));
    if format.is_hdr() {
        report.push(format!(
            "pixels differing by more than one FP16 step: {beyond_rounding}/{total} ({:.4}%)",
            beyond_rounding as f64 / total as f64 * 100.0,
        ));
    }
    Ok(report)
}

#[cfg(not(feature = "wgpu-backend"))]
fn zero_copy_probe() -> anyhow::Result<()> {
    anyhow::bail!(
        "--zero-copy-probe requires the wgpu backend; rebuild with the `wgpu-backend` feature"
    )
}

/// Assemble the Windows backend behind the platform traits.
fn make_platform() -> anyhow::Result<Platform> {
    Ok(iris_native::platform()?)
}

fn run_synthetic_overlay(
    demo: bool,
    settings: RuntimeSettings,
    kind: RendererKind,
) -> anyhow::Result<()> {
    iris_native::init_process();
    let event_loop = display_event_loop()?;
    let platform = make_platform()?;
    ensure_app_curve(&platform);
    let monitor = platform
        .capture
        .monitor_at_pointer()
        .or_else(|| platform.capture.monitors().into_iter().next())
        .ok_or_else(|| anyhow!("no monitor under cursor"))?;
    let frame = probes::synthetic_frame(monitor);
    let cache_enabled = settings.park_secs > 0 || settings.wgpu_keep_gpu;
    let mut host = iris_render::host(
        kind,
        cache_enabled,
        settings.wgpu_keep_gpu,
        settings.d3d11_keep_gpu,
        iris_native::importer(),
    );
    let ocr = iris_native::ocr_service();
    let element_prefs = iris_native::element_preferences(&settings);
    iris_ui::overlay::run(
        event_loop,
        frame,
        demo,
        platform,
        ocr,
        host.as_mut(),
        iris_ui::overlay::RunOptions {
            settings,
            element_prefs,
        },
    )
    .map_err(|e| anyhow!("overlay: {e}"))?;
    Ok(())
}

fn run_overlay(demo: bool, settings: RuntimeSettings, kind: RendererKind) -> anyhow::Result<()> {
    iris_native::init_process();
    let event_loop = display_event_loop()?;
    let platform = make_platform()?;
    ensure_app_curve(&platform);
    let target = platform
        .capture
        .monitor_at_pointer()
        .or_else(|| platform.capture.monitors().into_iter().next())
        .ok_or_else(|| anyhow!("no monitor under cursor"))?;
    // Mirror the resident path so live curve edits have an scRGB source.
    let shared =
        (target.hdr.is_some() || platform.capture.interactive_capture()) && settings.zero_copy;
    let frame = match platform.capture.capture(&target, shared) {
        Ok(frame) => frame,
        Err(err) if shared && !platform.capture.interactive_capture() && err.can_retry_cpu() => {
            log::warn!("shared capture failed ({err}); falling back to CPU");
            platform
                .capture
                .capture(&target, false)
                .map_err(|e| anyhow!(e))?
        }
        Err(err) => return Err(anyhow!(err)),
    };
    platform.capture.end_capture();
    let cache_enabled = settings.park_secs > 0 || settings.wgpu_keep_gpu;
    let mut host = iris_render::host(
        kind,
        cache_enabled,
        settings.wgpu_keep_gpu,
        settings.d3d11_keep_gpu,
        iris_native::importer(),
    );
    let ocr = iris_native::ocr_service();
    let element_prefs = iris_native::element_preferences(&settings);
    iris_ui::overlay::run(
        event_loop,
        frame,
        demo,
        platform,
        ocr,
        host.as_mut(),
        iris_ui::overlay::RunOptions {
            settings,
            element_prefs,
        },
    )
    .map_err(|e| anyhow!("overlay: {e}"))?;
    Ok(())
}

/// Current monitor's display colour state (`ColorState::SDR` when no HDR).
/// Tone-map defaults and app-curve saves both key off this.
pub(crate) fn current_color_state(platform: &Platform) -> iris_core::color::ColorState {
    platform
        .capture
        .monitor_at_pointer()
        .or_else(|| platform.capture.monitors().into_iter().next())
        .and_then(|m| m.hdr)
        .map(|h| h.color_state())
        .unwrap_or(iris_core::color::ColorState::SDR)
}

/// Create the app curve on first launch so every screenshot has a stable
/// baseline.
fn ensure_app_curve(platform: &Platform) {
    let color = current_color_state(platform);
    match iris_core::color::ensure_app_tonemap(&color) {
        Ok(path) => log::info!("app curve: {}", path.display()),
        Err(err) => log::warn!("app curve: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_logical_window_size;

    #[test]
    fn clamps_logical_window_size_to_monitor() {
        assert_eq!(
            clamp_logical_window_size((1100.0, 820.0), Some((1920.0, 1080.0))),
            (1100, 820)
        );
        assert_eq!(
            clamp_logical_window_size((1100.0, 820.0), Some((1280.0, 720.0))),
            (1100, 648)
        );
        assert_eq!(
            clamp_logical_window_size((440.0, 400.0), Some((0.0, 0.0))),
            (440, 400)
        );
        assert_eq!(
            clamp_logical_window_size((1100.0, 820.0), None),
            (1100, 820)
        );
    }
}
