//! Resident tray application lifecycle: park/warm policy, capture orchestration
//! and the winit event handler.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iris_config::RuntimeSettings;
use iris_core::color::ColorState;
use iris_core::frame::{CapturedFrame, MonitorInfo};
use iris_core::pin::{PinImage, decode_image_bytes, pin_image_padding_px};
use iris_platform::{AppEvent, AppService, CaptureError, Platform};
use iris_render::{
    AboutUi, AboutUpdate, RendererHost, RendererInit, RendererKind, SettingsUi, SimpleUi,
    SimpleWindow, SimpleWindowHost, SimpleWindowOptions,
};
use iris_ui::overlay::{OverlayAction, OverlaySession};
use iris_ui::pin::{PinSource, PinUi};
use iris_update::{UpdateStatus, UpdateStore};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

use super::{about_window_options, ensure_app_curve, make_platform};

/// Park stage boundary: after this the hidden overlay drops swapchain/egui
/// allocations but keeps its base/composite textures for a fast restart.
const PARK_TRIM_AFTER: Duration = Duration::from_secs(3);

/// Pin creation requested before the event loop starts (CLI probes).
#[derive(Debug, Clone)]
pub enum StartupPin {
    Clipboard,
    Files(Vec<PathBuf>),
    Text(String),
}

fn startup_actions(pins: Vec<StartupPin>) -> Vec<AppEvent> {
    if pins.is_empty() {
        return vec![AppEvent::Screenshot];
    }
    pins.into_iter()
        .map(|pin| match pin {
            StartupPin::Clipboard => AppEvent::TrayPinClipboard,
            StartupPin::Files(paths) => AppEvent::PinFiles(paths),
            StartupPin::Text(text) => AppEvent::PinText(text),
        })
        .collect()
}

/// Where a newly created pin window lands, mirroring its trigger: the
/// overlay pins the crop back at its original screen position, the tray
/// menu centres the pin on screen, and global hotkeys centre it on the
/// cursor.
#[derive(Clone, Copy, Debug)]
enum PinAnchor {
    /// Pin centre at the current cursor position.
    Cursor,
    /// Pin centre at the centre of the monitor under the cursor.
    Monitor,
    /// Image top-left at global physical screen coordinates.
    Image(f64, f64),
}

enum UserEvent {
    SetupElements,
    CaptureReady {
        requested_at: Instant,
        result: Box<Result<CapturedFrame, CaptureError>>,
    },
    Screenshot {
        requested_at: Instant,
    },
    About,
    Settings,
    /// Edited values sent by the settings window's apply callback. Routed
    /// through the event loop so the callback never borrows `Resident`.
    ApplySettings {
        runtime: Box<RuntimeSettings>,
        hotkeys: iris_config::HotkeySettings,
    },
    /// The background GitHub release check finished. `notify` is true for the
    /// startup check, which reports a newer version through the platform.
    UpdateChecked {
        status: UpdateStatus,
        notify: bool,
    },
    Quit,
    /// Benchmark-only: park the current overlay so the next cycle is measured.
    BenchClose,
    PinClipboard(PinAnchor),
    PinFiles(Vec<PathBuf>, PinAnchor),
    PinText(String, PinAnchor),
    RestorePin(PinAnchor),
    TogglePins,
}

/// Capture one monitor, falling back to CPU pixels when the shared path fails.
/// The WGC session stays live for the park window so a repeat shot skips the
/// session rebuild and first-frame wait; park expiry closes it via
/// `release_idle`.
fn capture_frame(
    backend: &Platform,
    target: &MonitorInfo,
    shared: bool,
) -> Result<CapturedFrame, String> {
    match backend.capture.capture(target, shared) {
        Ok(frame) => Ok(frame),
        Err(err) if shared && err.can_retry_cpu() => {
            log::warn!("shared capture failed ({err}); falling back to CPU readback");
            backend
                .capture
                .capture(target, false)
                .map_err(|e| e.to_string())
        }
        Err(err) => Err(err.to_string()),
    }
}

/// Resolve the pointer once so the border width and placement use the same
/// display even when the pointer crosses outputs during window creation.
fn pin_anchor(backend: &Platform, anchor: PinAnchor) -> (Option<(f64, f64)>, f64) {
    let point = match anchor {
        PinAnchor::Image(x, y) => Some((x, y)),
        PinAnchor::Cursor => backend
            .window
            .cursor_position()
            .map(|p| (f64::from(p.x), f64::from(p.y))),
        PinAnchor::Monitor => None,
    };
    if let Some((x, y)) = point {
        let scale = backend
            .capture
            .monitors()
            .into_iter()
            .find(|m| m.bounds_phys.contains(x.floor() as i32, y.floor() as i32))
            .map(|m| f64::from(m.scale))
            .unwrap_or_else(|| backend.window.pin_window_scale());
        return (point, scale);
    }
    // Compositors without global cursor queries use the active monitor.
    if let Some(monitor) = backend
        .capture
        .monitor_at_pointer()
        .or_else(|| backend.capture.monitors().into_iter().next())
    {
        let b = monitor.bounds_phys;
        let center = (
            f64::from(b.x) + f64::from(b.w) / 2.0,
            f64::from(b.y) + f64::from(b.h) / 2.0,
        );
        return (Some(center), f64::from(monitor.scale));
    }
    (None, backend.window.pin_window_scale())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_resident(
    settings: RuntimeSettings,
    hotkeys: iris_config::HotkeySettings,
    kind: RendererKind,
    bench: Option<(u32, u64)>,
    synthetic_frame: bool,
    startup_pins: Vec<StartupPin>,
    pin_auto_exit: Option<u64>,
    daemon: bool,
) -> anyhow::Result<()> {
    iris_native::init_process();

    let standalone_probe = bench.is_some() || pin_auto_exit.is_some();
    if !standalone_probe && !iris_native::acquire_single_instance().map_err(anyhow::Error::msg)? {
        if daemon {
            log::info!("IrisPick daemon is already running; exiting");
        } else {
            let actions = startup_actions(startup_pins);
            iris_native::activate_resident(&actions).map_err(anyhow::Error::msg)?;
        }
        return Ok(());
    }
    // Font enumeration is ~400 ms on macOS; do it once here instead of on the
    // first overlay show.
    iris_core::mask::prewarm_fonts();
    let mut event_loop_builder = EventLoop::<UserEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        event_loop_builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(true)
            .with_default_menu(false);
    }
    let event_loop = event_loop_builder.build()?;
    iris_native::bind_display(event_loop.owned_display_handle());
    crate::log_display_diagnostics();
    let backend = make_platform()?;
    ensure_app_curve(&backend);
    // ScreenCaptureKit enumeration can take hundreds of milliseconds.
    // Benchmarks keep the cold path measurable.
    if bench.is_none() {
        backend.capture.warm_up();
    }
    let proxy = event_loop.create_proxy();
    let cache_enabled = settings.park_secs > 0 || settings.wgpu_keep_gpu;
    let ocr = iris_native::ocr_service();
    let mut app = Resident {
        capture_in_flight: false,
        proxy,
        hotkeys,
        platform: None,
        startup_error: None,
        overlay: None,
        about: None,
        settings_window: None,
        park_deadline: None,
        pins: Vec::new(),
        last_pin: None,
        pins_hidden: false,
        pin_seq: 0,
        render_host: iris_render::host(
            kind,
            cache_enabled,
            settings.wgpu_keep_gpu,
            settings.d3d11_keep_gpu,
            iris_native::importer(),
        ),
        render_cache: cache_enabled,
        window_host: iris_render::window_host(kind),
        synthetic_frame,
        settings,
        startup_update_checked: false,
        warm_deadline: None,
        fx_prewarm_deadline: None,
        anchor: None,
        bench,
        backend: Some(backend),
        ocr,
        bench_started: false,
        startup_pins,
        pin_auto_exit,
    };
    event_loop.run_app(&mut app)?;
    if let Some(err) = app.startup_error {
        anyhow::bail!("platform service: {err}");
    }
    log::info!("event loop exited");
    Ok(())
}

pub(super) fn settings_content(
    mut settings: RuntimeSettings,
    hotkeys: iris_config::HotkeySettings,
    color_state: ColorState,
    on_saved: impl Fn(&RuntimeSettings, &iris_config::HotkeySettings) -> Result<(), String> + 'static,
) -> SettingsUi {
    let tone = iris_core::color::load_app_tonemap(&color_state);
    let tone_defaults = iris_core::color::ToneMapSettings::for_frame(&color_state);
    // Show the actual OS startup state: development and release builds
    // share the same login item / Run entry.
    match iris_native::launch_at_login_enabled() {
        Ok(enabled) => settings.launch_at_login = enabled,
        Err(err) => log::warn!("launch at login status: {err}"),
    }
    let mut login_enabled = settings.launch_at_login;
    SettingsUi::new(settings, hotkeys, tone)
        .with_tone_defaults(tone_defaults)
        .with_wgpu_available(super::WGPU_BACKEND_AVAILABLE)
        .with_d3d11_available(super::D3D11_BACKEND_AVAILABLE)
        .with_platform_settings(iris_native::settings_platform())
        .with_diagnostics_provider(iris_native::system_diagnostics)
        .with_system_action(iris_native::handle_system_action)
        .with_apply(move |runtime, hotkeys, tone| {
            if login_enabled != runtime.launch_at_login {
                iris_native::set_launch_at_login(runtime.launch_at_login).map_err(|err| {
                    iris_i18n::tf("Launch at login failed: {err}", &[("err", &err)])
                })?;
                login_enabled = runtime.launch_at_login;
            }
            iris_core::color::save_app_tonemap(tone, &color_state).map_err(|err| {
                iris_i18n::tf("Failed to save HDR curve: {err}", &[("err", &err)])
            })?;
            iris_config::save_settings_file(runtime, hotkeys, tone).map_err(|err| {
                iris_i18n::tf("Failed to save settings file: {err}", &[("err", &err)])
            })?;
            on_saved(runtime, hotkeys)
        })
}

/// A failed or dismissed dialog conveys no preference.
fn confirmation_choice(answer: rfd::MessageDialogResult, subject: &str) -> Option<bool> {
    match answer {
        rfd::MessageDialogResult::Yes => Some(true),
        rfd::MessageDialogResult::No => Some(false),
        _ => {
            log::warn!("{subject} confirmation dismissed or unavailable");
            None
        }
    }
}

fn text_pin_approved(
    text: &str,
    confirm: bool,
    prompt: impl FnOnce(usize) -> rfd::MessageDialogResult,
) -> bool {
    if !confirm {
        return true;
    }
    let count = text.chars().count();
    count <= 2048 || confirmation_choice(prompt(count), "Long text pin") == Some(true)
}

/// One floating pin window plus the content needed to restore it with Ctrl+3.
struct PinWindow {
    id: u64,
    window: Option<Box<dyn SimpleWindow>>,
    ui: Rc<RefCell<PinUi>>,
    options: SimpleWindowOptions,
    position: Option<(f64, f64)>,
}

impl PinWindow {
    fn map(
        &mut self,
        event_loop: &ActiveEventLoop,
        host: &mut dyn SimpleWindowHost,
        platform: &Platform,
    ) -> Result<(), String> {
        let topmost = self.ui.pin_topmost();
        let options = self.options.clone().always_on_top(topmost);
        let mut window = host.create(event_loop, options, Box::new(self.ui.clone()))?;
        if let Some((x, y)) = self.position
            && let Some(position) = platform.window.pin_position_from_physical(x, y)
        {
            window.window().set_outer_position(position);
        }
        platform.window.prepare_floating_window(window.window());
        if platform.window.can_present_before_show() {
            window.paint_once();
        }
        window.window().set_visible(true);
        let (width, height) = self.options.size;
        let bounds = self.position.map(|(x, y)| {
            iris_core::geometry::RectF::new(x as f32, y as f32, width as f32, height as f32)
        });
        platform
            .window
            .pin_window_shown(window.window(), topmost, bounds);
        window.window().request_redraw();
        self.window = Some(window);
        Ok(())
    }
}

struct Resident {
    capture_in_flight: bool,
    proxy: EventLoopProxy<UserEvent>,
    platform: Option<Box<dyn AppService>>,
    startup_error: Option<String>,
    overlay: Option<OverlaySession>,
    about: Option<Box<dyn SimpleWindow>>,
    /// Settings window; kept open until the user closes it.
    settings_window: Option<Box<dyn SimpleWindow>>,
    /// Hidden 1x1 window for platforms where `visible(false)` really unmaps
    /// it; doubles as the surface for the first-shot renderer prewarm. Not
    /// created on Wayland, where it would leave a taskbar/dock entry.
    anchor: Option<Arc<Window>>,
    backend: Option<Platform>,
    /// Process-wide lazy OCR worker (model loaded on first request, dropped
    /// after the idle timeout). Shared with overlay/pin UIs via Arc.
    ocr: Arc<iris_ocr::OcrService>,
    /// Backend selection plus warm adapter/device cache.
    render_host: Box<dyn RendererHost>,
    /// Mirrors the `cache_enabled` flag handed to the host; gates the
    /// first-shot renderer prewarm.
    render_cache: bool,
    /// Factory for about/settings/tool windows on the same backend family.
    window_host: Box<dyn SimpleWindowHost>,
    /// Benchmark/dev mode: render the colorful test frame instead of capturing.
    synthetic_frame: bool,
    settings: RuntimeSettings,
    hotkeys: iris_config::HotkeySettings,
    /// The startup release check runs once even if `resumed` fires again.
    startup_update_checked: bool,
    /// Parked overlay is kept for fast follow-up screenshots, then released.
    park_deadline: Option<Instant>,
    /// After this deadline the parked overlay drops swapchain/egui allocations
    /// but keeps its base/composite textures for a fast restart.
    warm_deadline: Option<Instant>,
    /// One-shot hidden warm-up (wgpu lazy effect pipelines) after close.
    fx_prewarm_deadline: Option<Instant>,
    /// Benchmark driver: (cycles, gap seconds), started once on resume.
    bench: Option<(u32, u64)>,
    bench_started: bool,
    pins: Vec<PinWindow>,
    /// Most recently closed pin, restored by Ctrl+3.
    last_pin: Option<PinSource>,
    pins_hidden: bool,
    pin_seq: u64,
    /// CLI-driven pin creation, dispatched once the event loop is running.
    startup_pins: Vec<StartupPin>,
    /// Unattended probe: quit after this many seconds.
    pin_auto_exit: Option<u64>,
}

impl ApplicationHandler<UserEvent> for Resident {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.ensure_platform(event_loop);
        if self.startup_error.is_some() {
            return;
        }
        if self.settings.check_updates_on_startup
            && !self.startup_update_checked
            && self.bench.is_none()
            && self.pin_auto_exit.is_none()
        {
            self.startup_update_checked = true;
            self.start_update_check(true);
        }
        let can_hide_windows = self
            .backend
            .as_ref()
            .is_some_and(|backend| backend.window.supports_hidden_windows());
        if can_hide_windows && self.anchor.is_none() {
            let attrs = Window::default_attributes()
                .with_title("IrisPick Anchor")
                .with_decorations(false)
                .with_visible(false)
                .with_inner_size(PhysicalSize::new(1, 1));
            match event_loop.create_window(attrs) {
                Ok(window) => self.anchor = Some(Arc::new(window)),
                Err(err) => log::warn!("anchor window: {err}"),
            }
        }
        self.prewarm_renderer(event_loop);
        event_loop.set_control_flow(ControlFlow::Wait);

        if let Some((cycles, gap)) = self.bench.filter(|_| !self.bench_started) {
            self.bench_started = true;
            let proxy = self.proxy.clone();
            std::thread::Builder::new()
                .name("bench".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_secs(2));
                    for i in 0..cycles {
                        log::info!("bench: cycle {}/{}", i + 1, cycles);
                        let _ = proxy.send_event(UserEvent::Screenshot {
                            requested_at: Instant::now(),
                        });
                        std::thread::sleep(Duration::from_secs(1));
                        let _ = proxy.send_event(UserEvent::BenchClose);
                        if i + 1 < cycles {
                            std::thread::sleep(Duration::from_secs(gap));
                        }
                    }
                    // Leave a long idle tail so GPU-memory counters can be
                    // sampled after the park window has fully released.
                    std::thread::sleep(Duration::from_secs(12));
                    let _ = proxy.send_event(UserEvent::Quit);
                })
                .ok();
        }

        if !self.startup_pins.is_empty() {
            let actions = std::mem::take(&mut self.startup_pins);
            let proxy = self.proxy.clone();
            std::thread::Builder::new()
                .name("pin-startup".into())
                .spawn(move || {
                    for action in actions {
                        let event = match action {
                            StartupPin::Clipboard => UserEvent::PinClipboard(PinAnchor::Monitor),
                            StartupPin::Files(paths) => {
                                UserEvent::PinFiles(paths, PinAnchor::Monitor)
                            }
                            StartupPin::Text(text) => UserEvent::PinText(text, PinAnchor::Monitor),
                        };
                        let _ = proxy.send_event(event);
                        std::thread::sleep(Duration::from_millis(120));
                    }
                })
                .ok();
        }
        if let Some(seconds) = self.pin_auto_exit {
            let proxy = self.proxy.clone();
            std::thread::Builder::new()
                .name("pin-auto-exit".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_secs(seconds.max(1)));
                    let _ = proxy.send_event(UserEvent::Quit);
                })
                .ok();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::SetupElements => {
                let _ = iris_native::configure_element_detection(&mut self.settings);
            }
            UserEvent::CaptureReady {
                requested_at,
                result,
            } => {
                self.capture_in_flight = false;
                match *result {
                    Ok(frame) => {
                        let Some(backend) = self.backend_or_make() else {
                            return;
                        };
                        let target = frame.monitor.clone();
                        let mut session = match OverlaySession::prepare(
                            event_loop,
                            target.clone(),
                            None,
                            backend.clone(),
                            self.ocr.clone(),
                            self.render_host.as_mut(),
                        ) {
                            Ok(session) => session,
                            Err(err) => {
                                log::error!("overlay: {err}");
                                self.park_deadline = Some(Instant::now());
                                return;
                            }
                        };
                        session.set_runtime_settings(
                            self.settings.clone(),
                            iris_native::element_preferences(&self.settings),
                        );
                        if self.open_overlay(
                            event_loop,
                            Some(session),
                            frame,
                            &backend,
                            &target,
                            None,
                        ) && let Some(session) = self.overlay.as_mut()
                        {
                            session.set_shot_requested_at(requested_at);
                        }
                    }
                    Err(CaptureError::Cancelled) => log::debug!("capture cancelled"),
                    Err(err) => {
                        log::error!("capture: {err}");
                        if let Some(backend) = &self.backend {
                            backend
                                .window
                                .show_error(iris_i18n::t("Screenshot"), &err.to_string());
                        }
                    }
                }
                if !self.capture_in_flight && self.overlay.is_none() {
                    self.park_deadline = Some(Instant::now());
                }
            }
            UserEvent::Screenshot { requested_at } => self.screenshot(event_loop, requested_at),
            UserEvent::BenchClose => {
                if self.overlay.is_some() {
                    self.close_overlay();
                }
            }
            UserEvent::About => self.open_about(event_loop),
            UserEvent::Settings => self.open_settings(event_loop),
            UserEvent::ApplySettings { runtime, hotkeys } => {
                // The settings window persists the document synchronously
                // before emitting this event so save errors reach its footer.
                let was_elements_enabled = iris_native::element_preferences(&self.settings).enabled;
                self.settings = *runtime;
                self.hotkeys = hotkeys;
                if !was_elements_enabled
                    && iris_native::configure_element_detection(&mut self.settings)
                        == iris_native::ElementSetupResult::DisabledPreference
                {
                    self.settings_window = None;
                }
                let system_locale = iris_native::system_locale();
                iris_i18n::set_language(self.settings.resolve_language(system_locale.as_deref()));
                if let Some(service) = self.platform.as_ref() {
                    service.refresh_language();
                }
                if let Some(session) = self.overlay.as_mut() {
                    session.set_runtime_settings(
                        self.settings.clone(),
                        iris_native::element_preferences(&self.settings),
                    );
                    session.window().request_redraw();
                }
                for pin in &mut self.pins {
                    pin.ui
                        .borrow_mut()
                        .set_save_settings(self.settings.save.clone());
                    if let Some(window) = pin.window.as_ref() {
                        window.window().request_redraw();
                    }
                }
            }
            UserEvent::UpdateChecked { status, notify } => {
                if notify
                    && let UpdateStatus::Available {
                        current, version, ..
                    } = &status
                    && let Some(service) = self.platform.as_ref()
                {
                    service.notify(
                        iris_i18n::t("IrisPick update available"),
                        &                        iris_i18n::tf(
                            "Version {version} is available (you have {current}). Open About and check for updates to view the release.",
                            &[("version", version), ("current", current)],
                        ),
                    );
                }
                if let Some(about) = &self.about {
                    about.window().request_redraw();
                }
            }
            UserEvent::Quit => event_loop.exit(),
            UserEvent::PinClipboard(anchor) => self.pin_from_clipboard(event_loop, anchor),
            UserEvent::PinFiles(paths, anchor) => self.pin_files(event_loop, paths, anchor),
            UserEvent::PinText(text, anchor) => {
                if !text_pin_approved(&text, self.settings.pin_long_text_confirm, |count| {
                    rfd::MessageDialog::new()
                        .set_title("IrisPick")
                        .set_description(iris_i18n::tf(
                            "This text has {count} characters; pinning it may affect responsiveness. Continue?",
                            &[("count", &count.to_string())],
                        ))
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show()
                }) {
                    return;
                }
                self.create_pin(event_loop, PinSource::Text(text), anchor);
            }
            UserEvent::RestorePin(anchor) => self.restore_pin(event_loop, anchor),
            UserEvent::TogglePins => self.toggle_pins(event_loop),
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.overlay.as_ref().map(|overlay| overlay.window().id()) == Some(window_id) {
            let action = {
                let overlay = self.overlay.as_mut().expect("overlay");
                overlay.handle_event(event_loop, &event)
            };
            if let OverlayAction::ShortcutHintsClosed { hide_forever } = action {
                let edit = |runtime: &mut RuntimeSettings| {
                    runtime.shortcut_hints_close_asked = true;
                    if hide_forever {
                        runtime.show_shortcut_hints = false;
                    }
                };
                edit(&mut self.settings);
                if let Err(err) = iris_config::settings_file::update_runtime_preference(edit) {
                    log::warn!("save shortcut hint preference: {err}");
                }
            }
            if matches!(action, OverlayAction::Pin) {
                let crop = self.overlay.as_mut().expect("overlay").take_pin_crop();
                match crop {
                    Ok((crop, screen)) => {
                        let source = PinSource::Image(PinImage {
                            width: crop.width,
                            height: crop.height,
                            rgba: crop.rgba,
                        });
                        // Pin the image back exactly where it was captured.
                        let anchor = PinAnchor::Image(f64::from(screen.x), f64::from(screen.y));
                        self.create_pin(event_loop, source, anchor);
                        log::info!("pinned screenshot selection");
                    }
                    Err(err) => log::error!("pin crop: {err}"),
                }
            }
            let close = matches!(action, OverlayAction::Close | OverlayAction::Pin);
            if close {
                self.close_overlay();
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            return;
        }
        if let Some(index) = self.pins.iter().position(|pin| {
            pin.window
                .as_ref()
                .is_some_and(|win| win.window_id() == window_id)
        }) {
            let close = self.pins[index]
                .window
                .as_mut()
                .is_some_and(|win| win.handle_event(event_loop, &event));
            if close {
                let pin = self.pins.remove(index);
                self.last_pin = Some(pin.ui.borrow().source().clone());
                log::debug!("pin {} closed", pin.id);
            }
            return;
        }
        if let Some(about) = self.about.as_mut()
            && about.window_id() == window_id
            && about.handle_event(event_loop, &event)
        {
            self.about = None;
            if let Some(backend) = self.backend.as_ref() {
                backend.window.trim_memory();
            }
            event_loop.set_control_flow(ControlFlow::Wait);
        }
        if let Some(settings) = self.settings_window.as_mut()
            && settings.window_id() == window_id
            && settings.handle_event(event_loop, &event)
        {
            self.settings_window = None;
            if let Some(backend) = self.backend.as_ref() {
                backend.window.trim_memory();
            }
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.ensure_platform(event_loop);
        let now = Instant::now();
        let mut next: Option<Instant> = None;

        if let Some(deadline) = self.overlay.as_ref().and_then(|overlay| overlay.deadline()) {
            if now >= deadline {
                if let Some(overlay) = &self.overlay {
                    overlay.window().request_redraw();
                }
            } else {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if let Some(deadline) = self.about.as_ref().and_then(|about| about.deadline()) {
            if now >= deadline {
                if let Some(about) = &self.about {
                    about.window().request_redraw();
                }
            } else {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if let Some(deadline) = self
            .settings_window
            .as_ref()
            .and_then(|settings| settings.deadline())
        {
            if now >= deadline {
                if let Some(settings) = &self.settings_window {
                    settings.window().request_redraw();
                }
            } else {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if let Some(deadline) = self.warm_deadline {
            if now >= deadline {
                self.warm_deadline = None;
                if let Some(overlay) = self.overlay.as_mut()
                    && !overlay.is_active()
                {
                    overlay.trim_parked();
                }
            } else {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if self
            .overlay
            .as_ref()
            .is_none_or(|overlay| !overlay.is_active())
            && let Some(deadline) = self.park_deadline
        {
            if now >= deadline {
                if let Some(overlay) = self.overlay.as_ref() {
                    if overlay.render_failed() {
                        self.render_host.expire();
                        self.warm_deadline = None;
                    } else if self.settings.park_secs > 0
                        || self.settings.wgpu_keep_gpu
                        || self.settings.d3d11_keep_gpu
                    {
                        self.render_host.adopt(overlay.monitor_handle());
                    } else {
                        // park_secs = 0: the user opted out of the warm
                        // path, so release the adapter with everything else.
                        self.render_host.expire();
                    }
                } else if !self.render_host.retains_device() {
                    self.render_host.expire();
                }
                self.overlay = None;
                if let Some(backend) = self.backend.as_ref() {
                    backend.capture.release_idle();
                }
                self.backend = None;
                self.park_deadline = None;
                self.warm_deadline = None;
                self.fx_prewarm_deadline = None;
                // Do not trim while a GPU device is retained: driver pages
                // can be locked, blocking K32EmptyWorkingSet.
                if !self.render_host.retains_device() {
                    iris_native::trim_working_set();
                }
            } else {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if let Some(deadline) = self.render_host.cache_deadline() {
            if now >= deadline {
                self.render_host.expire();
                log::info!("GPU cache TTL expired: device + adapter released");
                if self.overlay.is_none() {
                    iris_native::trim_working_set();
                }
            } else {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if let Some(deadline) = self.fx_prewarm_deadline {
            if now >= deadline {
                self.fx_prewarm_deadline = None;
                if let Some(session) = self.overlay.as_mut().filter(|session| !session.is_active())
                {
                    log::debug!("prewarming effect pipelines while parked");
                    session.prewarm_effects();
                }
            } else {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        for window in self.pins.iter().filter_map(|pin| pin.window.as_ref()) {
            if let Some(deadline) = window.deadline() {
                if now >= deadline {
                    window.window().request_redraw();
                } else {
                    next = Some(next.map_or(deadline, |current| current.min(deadline)));
                }
            }
        }
        // With no winit window left, a long WaitUntil can swallow queued
        // proxy events (e.g. the next F1). Wake periodically instead.
        if self.overlay.is_none()
            && self.about.is_none()
            && self.settings_window.is_none()
            && self.pins.iter().all(|pin| pin.window.is_none())
        {
            let wake = now + std::time::Duration::from_millis(100);
            next = Some(next.map_or(wake, |deadline| deadline.min(wake)));
        }
        match next {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

impl Resident {
    fn ensure_platform(&mut self, event_loop: &ActiveEventLoop) {
        if self.platform.is_some()
            || self.startup_error.is_some()
            || self.bench.is_some()
            || self.pin_auto_exit.is_some()
        {
            return;
        }
        let hotkeys = self.hotkeys.clone();
        let proxy = self.proxy.clone();
        match iris_native::start_service(
            move |event| {
                let requested_at = Instant::now();
                let mapped = match event {
                    iris_native::AppEvent::Screenshot => UserEvent::Screenshot { requested_at },
                    iris_native::AppEvent::About => UserEvent::About,
                    iris_native::AppEvent::Settings => UserEvent::Settings,
                    iris_native::AppEvent::PinClipboard => {
                        UserEvent::PinClipboard(PinAnchor::Cursor)
                    }
                    iris_native::AppEvent::TrayPinClipboard => {
                        UserEvent::PinClipboard(PinAnchor::Monitor)
                    }
                    iris_native::AppEvent::RestorePin => UserEvent::RestorePin(PinAnchor::Cursor),
                    iris_native::AppEvent::TrayRestorePin => {
                        UserEvent::RestorePin(PinAnchor::Monitor)
                    }
                    AppEvent::TogglePins => UserEvent::TogglePins,
                    AppEvent::PinFiles(files) => UserEvent::PinFiles(files, PinAnchor::Monitor),
                    AppEvent::PinText(text) => UserEvent::PinText(text, PinAnchor::Monitor),
                    iris_native::AppEvent::Quit => UserEvent::Quit,
                };
                if proxy.send_event(mapped).is_err() {
                    log::error!("tray event delivery failed: event loop closed");
                }
            },
            hotkeys,
        ) {
            Ok(service) => {
                self.platform = Some(service);
                // The resident socket must be listening before setup can show a dialog.
                if iris_native::element_preferences(&self.settings).enabled {
                    let _ = self.proxy.send_event(UserEvent::SetupElements);
                }
            }
            Err(err) => {
                self.startup_error = Some(err);
                event_loop.exit();
            }
        }
    }

    /// Build one renderer against the hidden anchor window and drop it, so
    /// the first real shot skips adapter enumeration and device creation:
    /// `keep_gpu` only warms shots after the first, leaving the process's
    /// first shot at full cost. The renderer's own pipelines/textures are
    /// discarded; the host cache keeps the adapter/device for the next
    /// `create` on the same monitor.
    /// Park or drop the overlay depending on platform window visibility
    /// semantics. On Wayland `set_visible(false)` is a no-op, so we drop the
    /// window/surface immediately while keeping the warm GPU state in the host.
    fn close_overlay(&mut self) {
        let can_park = self
            .backend
            .as_ref()
            .is_none_or(|backend| backend.window.supports_window_parking());
        if let Some(backend) = self.backend.as_ref() {
            backend.capture.discard();
        }
        if !can_park {
            if let Some(overlay) = self.overlay.take() {
                if overlay.render_failed() {
                    self.render_host.expire();
                } else if self.settings.park_secs > 0
                    || self.settings.wgpu_keep_gpu
                    || self.settings.d3d11_keep_gpu
                {
                    self.render_host.adopt(overlay.monitor_handle());
                } else {
                    self.render_host.expire();
                }
            }
            self.warm_deadline = None;
            self.fx_prewarm_deadline = None;
            if self.settings.park_secs == 0 {
                if let Some(backend) = self.backend.take() {
                    backend.capture.release_idle();
                }
                self.park_deadline = None;
                if !self.render_host.retains_device() {
                    iris_native::trim_working_set();
                }
            } else {
                self.park_deadline =
                    Some(Instant::now() + std::time::Duration::from_secs(self.settings.park_secs));
            }
            return;
        }
        log::debug!(
            "overlay close requested; parking for {}s",
            self.settings.park_secs
        );
        if let Some(session) = self.overlay.as_mut() {
            session.park();
        }
        self.park_deadline =
            Some(Instant::now() + std::time::Duration::from_secs(self.settings.park_secs));
        self.warm_deadline = (self.settings.park_secs > PARK_TRIM_AFTER.as_secs())
            .then(|| Instant::now() + PARK_TRIM_AFTER);
        self.fx_prewarm_deadline =
            (self.bench.is_none() && !self.synthetic_frame && self.settings.park_secs > 0)
                .then(|| Instant::now() + Duration::from_millis(200));
    }

    fn prewarm_renderer(&mut self, event_loop: &ActiveEventLoop) {
        if self.bench.is_some() || self.synthetic_frame || !self.render_cache {
            // Benchmarks measure the cold path; there is no cache to warm
            // when the user opted out of the warm path.
            return;
        }
        let Some(anchor) = self.anchor.clone() else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(monitor) = backend
            .capture
            .monitor_at_pointer()
            .or_else(|| backend.capture.monitors().into_iter().next())
        else {
            return;
        };
        let started = Instant::now();
        let init = RendererInit {
            window: anchor.clone(),
            size: (1, 1),
            scale: anchor.scale_factor() as f32,
            color_state: ColorState::SDR,
            monitor_handle: monitor.native_handle,
            adapter_luid: monitor.adapter_luid,
            window_handle: backend.window.native_handle(&anchor),
            display_handle: Some(event_loop.owned_display_handle()),
        };
        match self.render_host.create(init) {
            Ok(renderer) => {
                drop(renderer);
                log::info!(
                    "renderer prewarm: {} ms (monitor 0x{:x})",
                    started.elapsed().as_millis(),
                    monitor.native_handle
                );
            }
            Err(err) => log::debug!("renderer prewarm skipped: {err}"),
        }
    }

    // A portal may wait for consent. Keep the event loop available and build
    // the overlay only after the compositor identifies the selected monitor.
    fn start_interactive_capture(
        &mut self,
        backend: Platform,
        target: Option<MonitorInfo>,
        shared: bool,
        requested_at: Instant,
    ) {
        let proxy = self.proxy.clone();
        let launch = std::thread::Builder::new()
            .name("iris-interactive-capture".into())
            .spawn(move || {
                let result = target
                    .or_else(|| backend.capture.monitor_at_pointer())
                    .or_else(|| backend.capture.monitors().into_iter().next())
                    .ok_or(CaptureError::NoMonitor)
                    .and_then(|monitor| backend.capture.capture(&monitor, shared));
                let _ = proxy.send_event(UserEvent::CaptureReady {
                    requested_at,
                    result: Box::new(result),
                });
            });
        match launch {
            Ok(_) => {
                self.capture_in_flight = true;
                self.park_deadline = None;
            }
            Err(err) => log::error!("capture thread: {err}"),
        }
    }

    fn screenshot(&mut self, event_loop: &ActiveEventLoop, requested_at: Instant) {
        if self.capture_in_flight
            || self
                .overlay
                .as_ref()
                .is_some_and(|overlay| overlay.is_active())
        {
            log::debug!("screenshot ignored: overlay already active");
            return;
        }
        let started = Instant::now();
        log::info!("screenshot requested");
        self.warm_deadline = None;
        let backend = match self.backend.clone() {
            Some(backend) => backend,
            None => match make_platform() {
                Ok(backend) => {
                    self.backend = Some(backend.clone());
                    backend
                }
                Err(err) => {
                    log::error!("capture backend: {err}");
                    return;
                }
            },
        };
        if !self.synthetic_frame && backend.capture.interactive_capture() {
            self.start_interactive_capture(backend, None, self.settings.zero_copy, requested_at);
            return;
        }
        // Ask for the cursor monitor directly; enumerate all monitors only when
        // there is no cursor (e.g. a headless probe). The old path enumerated
        // the whole display tree twice on every hotkey.
        let target = backend
            .capture
            .monitor_at_pointer()
            .or_else(|| backend.capture.monitors().into_iter().next());
        let d_enum = started.elapsed();
        let Some(target) = target else {
            log::warn!("no monitor under the cursor");
            return;
        };
        let zero_copy = self.settings.zero_copy;
        let overlay_owner = self
            .platform
            .as_ref()
            .map(|platform| platform.native_handle())
            .filter(|hwnd| *hwnd != 0);

        // Warm path: a parked overlay only needs a frame.
        if self.overlay.is_some() {
            let session = self.overlay.as_mut().expect("overlay");
            session.set_runtime_settings(
                self.settings.clone(),
                iris_native::element_preferences(&self.settings),
            );
            let capture_started = Instant::now();
            let mut frame = if self.synthetic_frame {
                crate::probes::synthetic_frame(target.clone())
            } else {
                match capture_frame(&backend, &target, zero_copy) {
                    Ok(frame) => frame,
                    Err(err) => {
                        log::error!("capture: {err}");
                        return;
                    }
                }
            };
            let d_capture = capture_started.elapsed();
            let t_reuse = Instant::now();
            log::debug!("trying warm restart of parked overlay");
            session.set_shot_requested_at(requested_at);
            if session.restart(&mut frame).is_ok() {
                self.park_deadline = None;
                self.fx_prewarm_deadline = None;
                log::info!(
                    "overlay reused in {} ms (capture {} ms)",
                    t_reuse.elapsed().as_millis(),
                    d_capture.as_millis()
                );
                return;
            }
            log::warn!("reuse failed; rebuilding overlay");
            self.overlay = None;
            self.render_host.expire();
            if self.open_overlay(event_loop, None, frame, &backend, &target, overlay_owner) {
                self.overlay
                    .as_mut()
                    .expect("overlay")
                    .set_shot_requested_at(requested_at);
                log::info!(
                    "overlay opened in {} ms (enum {} ms, capture {} ms)",
                    started.elapsed().as_millis(),
                    d_enum.as_millis(),
                    d_capture.as_millis()
                );
            }
            return;
        }

        // Cold path: capture on a worker while the window/device/pipelines init.
        let (tx, rx) = std::sync::mpsc::channel();
        if self.synthetic_frame {
            let _ = tx.send((
                Ok(crate::probes::synthetic_frame(target.clone())),
                std::time::Duration::ZERO,
            ));
        } else {
            let backend = backend.clone();
            let target = target.clone();
            std::thread::spawn(move || {
                let t = Instant::now();
                let result = backend.capture.capture(&target, zero_copy);
                let _ = tx.send((result, t.elapsed()));
            });
        }
        let t_prepare = Instant::now();
        let session = match OverlaySession::prepare(
            event_loop,
            target.clone(),
            overlay_owner,
            backend.clone(),
            self.ocr.clone(),
            self.render_host.as_mut(),
        ) {
            Ok(mut session) => {
                session.set_runtime_settings(
                    self.settings.clone(),
                    iris_native::element_preferences(&self.settings),
                );
                session
            }
            Err(err) => {
                log::error!("overlay: {err}");
                return;
            }
        };
        let d_prepare = t_prepare.elapsed();
        let (frame, d_capture) = match rx.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok((Ok(frame), elapsed)) => (frame, elapsed),
            Ok((Err(err), _)) => {
                log::error!("capture: {err}");
                return;
            }
            Err(err) => {
                log::error!("capture wait: {err}");
                return;
            }
        };
        if self.open_overlay(
            event_loop,
            Some(session),
            frame,
            &backend,
            &target,
            overlay_owner,
        ) {
            self.overlay
                .as_mut()
                .expect("overlay")
                .set_shot_requested_at(requested_at);
            log::info!(
                "overlay opened in {} ms (enum {} ms, prepare {} ms, capture {} ms)",
                started.elapsed().as_millis(),
                d_enum.as_millis(),
                d_prepare.as_millis(),
                d_capture.as_millis()
            );
        }
    }

    /// Attach `frame` to a prepared overlay, or rebuild one with the frame.
    fn open_overlay(
        &mut self,
        event_loop: &ActiveEventLoop,
        mut prepared: Option<OverlaySession>,
        mut frame: CapturedFrame,
        backend: &Platform,
        target: &MonitorInfo,
        owner: Option<isize>,
    ) -> bool {
        let can_recapture = frame.shared.as_ref().is_none_or(|s| s.allows_recapture());
        if let Some(session) = prepared.as_mut() {
            match session.attach(&mut frame) {
                Ok(()) => {
                    self.overlay = prepared;
                    self.park_deadline = None;
                    return true;
                }
                Err(err) => {
                    log::warn!("attach failed: {err}; rebuilding overlay");
                    self.render_host.expire();
                }
            }
        }
        drop(prepared);
        // A failed shared import consumes the handle and leaves no CPU pixels.
        if frame.shared.is_none() && frame.bytes.is_empty() {
            if !can_recapture {
                log::error!("capture session ended without a usable frame");
                return false;
            }
            if backend.capture.interactive_capture() {
                self.start_interactive_capture(
                    backend.clone(),
                    Some(target.clone()),
                    false,
                    Instant::now(),
                );
                return false;
            }
            let result = backend.capture.capture(target, false);
            match result {
                Ok(cpu) => frame = cpu,
                Err(err) => {
                    log::error!("recapture: {err}");
                    return false;
                }
            }
        }
        match OverlaySession::new(
            event_loop,
            frame,
            false,
            owner,
            backend.clone(),
            self.ocr.clone(),
            self.render_host.as_mut(),
        ) {
            Ok(mut session) => {
                session.set_runtime_settings(
                    self.settings.clone(),
                    iris_native::element_preferences(&self.settings),
                );
                session.window().request_redraw();

                self.overlay = Some(session);
                self.park_deadline = None;
                self.fx_prewarm_deadline = None;
                true
            }
            Err(err) => {
                log::error!("overlay: {err}");
                false
            }
        }
    }

    fn start_update_check(&self, notify: bool) {
        let store = UpdateStore::new();
        let proxy = self.proxy.clone();
        crate::update::spawn_check(store, move |status| {
            let _ = proxy.send_event(UserEvent::UpdateChecked { status, notify });
        });
    }

    fn open_about(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(about) = &self.about {
            about.window().focus_window();
            return;
        }
        // Each About window starts idle: the startup check result stays out of
        // the window until the user explicitly clicks Check for updates.
        let store = UpdateStore::new();
        let check_store = store.clone();
        let proxy = self.proxy.clone();
        let update = AboutUpdate {
            state: store,
            check: Box::new(move || {
                let store = check_store.clone();
                let proxy = proxy.clone();
                crate::update::spawn_check(store, move |status| {
                    let _ = proxy.send_event(UserEvent::UpdateChecked {
                        status,
                        notify: false,
                    });
                });
            }),
        };
        match self.window_host.create(
            event_loop,
            about_window_options(event_loop),
            Box::new(AboutUi::new().with_update(update)),
        ) {
            Ok(about) => {
                // On macOS the status-item click does not activate the
                // accessory app; without an explicit focus the first click
                // creates an inactive window behind the front app.
                about.window().focus_window();
                about.window().request_redraw();
                self.about = Some(about);
            }
            Err(err) => log::error!("about: {err}"),
        }
    }

    fn open_settings(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.settings_window {
            window.window().focus_window();
            return;
        }
        let Some(backend) = self.backend_or_make() else {
            return;
        };
        let color_state = super::current_color_state(&backend);
        let proxy = self.proxy.clone();
        let content = settings_content(
            self.settings.clone(),
            self.hotkeys.clone(),
            color_state,
            move |runtime, hotkeys| {
                proxy
                    .send_event(UserEvent::ApplySettings {
                        runtime: Box::new(runtime.clone()),
                        hotkeys: hotkeys.clone(),
                    })
                    .map_err(|_| {
                        iris_i18n::t("Settings window closed; cannot apply settings.").to_string()
                    })
            },
        );
        match self.window_host.create(
            event_loop,
            super::settings_window_options(event_loop),
            Box::new(content),
        ) {
            Ok(window) => {
                // The status-item menu does not activate the app; focus the
                // fresh window so it appears on the first menu click.
                window.window().focus_window();
                window.window().request_redraw();
                self.settings_window = Some(window);
            }
            Err(err) => log::error!("settings window: {err}"),
        }
    }

    fn backend_or_make(&mut self) -> Option<Platform> {
        if let Some(backend) = self.backend.clone() {
            return Some(backend);
        }
        match make_platform() {
            Ok(backend) => {
                self.backend = Some(backend.clone());
                Some(backend)
            }
            Err(err) => {
                log::error!("pin platform: {err}");
                None
            }
        }
    }

    /// Create one borderless, always-on-top pin window for `source`.
    fn create_pin(&mut self, event_loop: &ActiveEventLoop, source: PinSource, anchor: PinAnchor) {
        let Some(backend) = self.backend_or_make() else {
            return;
        };
        let (point, pin_scale) = pin_anchor(&backend, anchor);
        let pad = pin_image_padding_px(pin_scale as f32);
        let (title, size) = match &source {
            PinSource::Image(image) => {
                // Initial pin is 100%: one image pixel per physical screen
                // pixel. Zoom and manual window resize are explicit actions.
                let width = (image.width.max(1) as f32 + pad).clamp(1.0, 8192.0) as u32;
                let height = (image.height.max(1) as f32 + pad).clamp(1.0, 8192.0) as u32;
                (iris_i18n::t("Pin"), (width, height))
            }
            PinSource::Text(text) => {
                let width = if self.settings.pin_text_max_width == 0 {
                    640
                } else {
                    self.settings.pin_text_max_width + 32
                };
                let lines = text.lines().count().clamp(1, 20);
                (
                    iris_i18n::t("Text pin"),
                    (width, ((lines * 22 + 32).clamp(96, 640)) as u32),
                )
            }
        };
        let options = SimpleWindowOptions::new(title, size)
            // Image pins already contain quantized sRGB pixels.
            .dithering(!matches!(source, PinSource::Image(_)))
            .always_on_top(true)
            .decorations(false)
            .resizable(true)
            .close_on_escape(false)
            .visible(false)
            .transparent(!backend.window.supports_window_opacity())
            .app_id("io.github.irispick.IrisPick.pin")
            .platform_attributes(Some(iris_native::window_attributes));
        // Pin placement follows the trigger (see `PinAnchor`); the resolved
        // position is applied after creation, since winit's creation path
        // converts positions with the main display's scale on macOS and
        // misplaces pins on other monitors.
        let position = point.map(|(x, y)| match anchor {
            PinAnchor::Image(..) => (x - f64::from(pad) / 2.0, y - f64::from(pad) / 2.0),
            _ => (x - f64::from(size.0) / 2.0, y - f64::from(size.1) / 2.0),
        });
        if let Some(position) = &position {
            log::debug!("pin {anchor:?} placed at {position:?}");
        }
        let local_offset_secs = backend.window.local_utc_offset_secs();
        let content = PinUi::new(
            source,
            backend.clone(),
            self.settings.save.clone(),
            local_offset_secs,
            self.settings.pin_opacity,
            self.settings.pin_text_max_width as f32,
            self.settings.pin_passthrough_opacity,
        );
        self.pin_seq += 1;
        let mut pin = PinWindow {
            id: self.pin_seq,
            window: None,
            ui: Rc::new(RefCell::new(content)),
            options,
            position,
        };
        if !self.pins_hidden
            && let Err(err) = pin.map(event_loop, self.window_host.as_mut(), &backend)
        {
            log::error!("pin window: {err}");
            return;
        }
        self.pins.push(pin);
    }

    /// Clipboard pin: image → image file → text, in that order.
    fn pin_from_clipboard(&mut self, event_loop: &ActiveEventLoop, anchor: PinAnchor) {
        let Some(backend) = self.backend_or_make() else {
            return;
        };
        match backend.clipboard.read_image() {
            Ok(image) => {
                self.create_pin(event_loop, PinSource::Image(image), anchor);
                return;
            }
            Err(err) => log::debug!("clipboard has no image: {err}"),
        }
        let files = backend.clipboard.read_files();
        if !files.is_empty() {
            self.pin_files(event_loop, files, anchor);
            return;
        }
        match backend.clipboard.read_text() {
            Ok(text) if !text.trim().is_empty() => {
                self.user_event(event_loop, UserEvent::PinText(text, anchor));
            }
            Ok(_) => log::info!("clipboard is empty; nothing to pin"),
            Err(err) => log::info!("clipboard has no supported pin content: {err}"),
        }
    }

    fn pin_files(&mut self, event_loop: &ActiveEventLoop, paths: Vec<PathBuf>, anchor: PinAnchor) {
        for path in paths {
            match std::fs::read(&path) {
                Ok(bytes) => match decode_image_bytes(&bytes) {
                    Ok(image) => self.create_pin(event_loop, PinSource::Image(image), anchor),
                    Err(err) => log::warn!("not an image file {}: {err}", path.display()),
                },
                Err(err) => log::warn!("read {}: {err}", path.display()),
            }
        }
    }

    fn restore_pin(&mut self, event_loop: &ActiveEventLoop, anchor: PinAnchor) {
        match self.last_pin.clone() {
            Some(source) => self.create_pin(event_loop, source, anchor),
            None => log::info!("no pin to restore"),
        }
    }

    fn toggle_pins(&mut self, event_loop: &ActiveEventLoop) {
        if self.pins.is_empty() {
            return;
        }
        let Some(backend) = self.backend_or_make() else {
            return;
        };
        self.pins_hidden = !self.pins_hidden;
        let unmap = self.pins_hidden && !backend.window.supports_hidden_windows();
        let positions = unmap.then(|| backend.window.pin_window_positions());
        for pin in &mut self.pins {
            if let Some(window) = &pin.window {
                if let Some(positions) = &positions {
                    if let Some(&origin) = positions.get(&window.window().title()) {
                        pin.position = Some(origin);
                    }
                    let size = window.window().inner_size();
                    pin.options.size = (size.width.max(1), size.height.max(1));
                    pin.window = None;
                    pin.ui.on_window_recreated();
                } else {
                    window.window().set_visible(!self.pins_hidden);
                }
            } else if !self.pins_hidden
                && let Err(err) = pin.map(event_loop, self.window_host.as_mut(), &backend)
            {
                log::error!("restore pin {}: {err}", pin.id);
            }
        }
        log::info!("pins {}", if self.pins_hidden { "hidden" } else { "shown" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_requires_an_explicit_choice() {
        use rfd::MessageDialogResult::{Cancel, No, Ok, Yes};
        assert_eq!(confirmation_choice(Yes, "Confirmation"), Some(true));
        assert_eq!(confirmation_choice(No, "Confirmation"), Some(false));
        assert_eq!(confirmation_choice(Cancel, "Confirmation"), None);
        assert_eq!(confirmation_choice(Ok, "Confirmation"), None);
    }

    #[test]
    fn only_long_text_needs_positive_confirmation() {
        use rfd::MessageDialogResult::{Cancel, No, Yes};
        let mut text = "图".repeat(2048);
        assert!(text_pin_approved(&text, true, |_| panic!(
            "unexpected prompt"
        )));
        text.push('文');
        assert!(text_pin_approved(&text, false, |_| panic!(
            "unexpected prompt"
        )));
        for answer in [Yes, No, Cancel] {
            let expected = answer == Yes;
            assert_eq!(
                text_pin_approved(&text, true, |count| {
                    assert_eq!(count, 2049);
                    answer
                }),
                expected
            );
        }
    }

    #[test]
    fn second_launch_preserves_pin_actions_and_order() {
        assert_eq!(startup_actions(vec![]), [AppEvent::Screenshot]);
        let paths = vec![PathBuf::from("a b.png"), PathBuf::from("截图.png")];
        assert_eq!(
            startup_actions(vec![
                StartupPin::Clipboard,
                StartupPin::Files(paths.clone()),
                StartupPin::Text("hello\nworld".into())
            ]),
            [
                AppEvent::TrayPinClipboard,
                AppEvent::PinFiles(paths),
                AppEvent::PinText("hello\nworld".into())
            ]
        );
    }
}
