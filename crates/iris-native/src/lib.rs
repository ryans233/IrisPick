//! Target-specific composition root for the native backends.
//!
//! Keeps every `cfg(windows)` / `cfg(target_os = "macos")` / `cfg(target_os = "linux")`
//! choice in one crate so the application entry point and the resident
//! lifecycle stay platform-free.

pub use iris_platform::{AppEvent, AppService, ElementSetup, ElementSetupResult};

use iris_config::{RuntimeSettings, SettingsPlatform};
use iris_element::ElementPreferences;

/// Resolve the runtime element-detection settings into platform-neutral
/// capability flags for the overlay session.
#[cfg(target_os = "linux")]
pub fn element_preferences(settings: &RuntimeSettings) -> ElementPreferences {
    ElementPreferences {
        enabled: settings.linux_elements,
        controls: settings.linux_atspi,
        refine: false,
        prefetch_initial_hit: settings.linux_atspi,
    }
}

#[cfg(windows)]
pub fn element_preferences(settings: &RuntimeSettings) -> ElementPreferences {
    ElementPreferences {
        enabled: true,
        controls: true,
        refine: settings.win_uia,
        prefetch_initial_hit: false,
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn element_preferences(_settings: &RuntimeSettings) -> ElementPreferences {
    ElementPreferences {
        enabled: true,
        controls: true,
        refine: false,
        prefetch_initial_hit: false,
    }
}

/// Which platform-specific settings the settings window should expose.
#[cfg(target_os = "linux")]
pub fn settings_platform() -> SettingsPlatform {
    SettingsPlatform {
        linux_elements: true,
        windows_uia: false,
    }
}

#[cfg(windows)]
pub fn settings_platform() -> SettingsPlatform {
    SettingsPlatform {
        linux_elements: false,
        windows_uia: true,
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn settings_platform() -> SettingsPlatform {
    SettingsPlatform::default()
}

/// Apply platform-specific creation attributes to a simple window.
///
/// Keeps OS window properties (for example the Wayland app id) behind the
/// composition root instead of inside the renderer backends.
pub fn window_attributes(
    app_id: &str,
    attrs: winit::window::WindowAttributes,
) -> winit::window::WindowAttributes {
    #[cfg(target_os = "linux")]
    {
        iris_platform_linux::apply_attributes(app_id, attrs)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app_id;
        attrs
    }
}

/// True when element detection needs an explicit helper-extension setup step.
#[cfg(target_os = "linux")]
pub fn element_setup_required() -> bool {
    iris_platform_linux::element_setup_required()
}

#[cfg(not(target_os = "linux"))]
pub fn element_setup_required() -> bool {
    false
}

/// Ensure the platform element-detection helper is ready.
#[cfg(target_os = "linux")]
pub fn ensure_element_setup() -> ElementSetup {
    iris_platform_linux::ensure_element_setup()
}

#[cfg(not(target_os = "linux"))]
pub fn ensure_element_setup() -> ElementSetup {
    ElementSetup::NotApplicable
}

/// Run the platform's interactive element-detection setup flow.
///
/// On GNOME Wayland this asks whether to install/enable the helper extension
/// and persists an explicit refusal. Other platforms do nothing.
#[cfg(target_os = "linux")]
pub fn configure_element_detection(runtime: &mut RuntimeSettings) -> ElementSetupResult {
    iris_platform_linux::configure_element_detection(runtime)
}

#[cfg(not(target_os = "linux"))]
pub fn configure_element_detection(_runtime: &mut RuntimeSettings) -> ElementSetupResult {
    ElementSetupResult::Unchanged
}

use iris_platform::{CaptureError, Platform};

use std::sync::Arc;

use iris_element::UiElementDetector;
use iris_gpu_api::SharedTextureImporter;

#[cfg(all(windows, feature = "wgpu-backend"))]
pub fn importer() -> Arc<dyn SharedTextureImporter> {
    iris_platform_win::importer()
}

/// D3D11-only Windows builds never call `SharedTextureImporter::import`; the
/// host is handed an empty implementation so the composition-root signature
/// stays backend-neutral.
#[cfg(all(windows, not(feature = "wgpu-backend")))]
pub fn importer() -> Arc<dyn SharedTextureImporter> {
    struct NoWgpuImporter;
    impl SharedTextureImporter for NoWgpuImporter {}
    Arc::new(NoWgpuImporter)
}

#[cfg(target_os = "macos")]
pub fn importer() -> Arc<dyn SharedTextureImporter> {
    iris_platform_mac::importer()
}

#[cfg(target_os = "linux")]
pub fn importer() -> Arc<dyn SharedTextureImporter> {
    iris_platform_linux::importer()
}

#[cfg(windows)]
pub fn cursor_position() -> Option<(i32, i32)> {
    iris_platform_win::cursor_position().map(|point| (point.x, point.y))
}

#[cfg(target_os = "macos")]
pub fn cursor_position() -> Option<(i32, i32)> {
    iris_platform_mac::cursor_physical()
}

#[cfg(target_os = "linux")]
pub fn cursor_position() -> Option<(i32, i32)> {
    iris_platform_linux::cursor_position()
}

#[cfg(windows)]
pub fn ui_detector() -> Arc<dyn UiElementDetector> {
    Arc::new(iris_platform_win::ui_detect::WindowsUiDetector::new())
}

#[cfg(target_os = "macos")]
pub fn ui_detector() -> Arc<dyn UiElementDetector> {
    Arc::new(iris_platform_mac::ui_detect::MacUiDetector::new())
}

#[cfg(target_os = "linux")]
pub fn ui_detector() -> Arc<dyn UiElementDetector> {
    iris_platform_linux::ui_detector()
}

/// Construct the one platform-independent OCR service for the process.
///
/// This owns only a worker thread; the model and ONNX Runtime sessions are
/// loaded lazily on the first OCR request, and released after the idle timeout.
pub fn ocr_service() -> Arc<iris_ocr::OcrService> {
    Arc::new(iris_ocr::OcrService::new(
        iris_ocr::OcrServiceConfig::from_env(),
    ))
}

/// Preferred system language as a locale tag. The app resolves a supported
/// UI language from it and falls back to English when none matches.
#[cfg(windows)]
pub fn system_locale() -> Option<String> {
    iris_platform_win::system_locale()
}

/// Preferred system language as a locale tag.
#[cfg(target_os = "macos")]
pub fn system_locale() -> Option<String> {
    iris_platform_mac::system_locale()
}

/// Logical dimensions of the monitor new windows open on, when the platform
/// can report them independently of winit (Wayland fractional scaling).
#[cfg(target_os = "linux")]
pub fn logical_monitor_size() -> Option<(f64, f64)> {
    iris_platform_linux::wayland_logical_size()
}

/// Non-Wayland platforms let winit's monitor scale determine window sizing.
#[cfg(not(target_os = "linux"))]
pub fn logical_monitor_size() -> Option<(f64, f64)> {
    None
}

/// Locale fallback for targets without a native language query.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn system_locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
        .filter(|value| value != "C" && value != "POSIX")
}

#[cfg(windows)]
pub fn platform() -> Result<Platform, CaptureError> {
    iris_platform_win::platform()
}

#[cfg(target_os = "macos")]
pub fn platform() -> Result<Platform, CaptureError> {
    iris_platform_mac::platform()
}

#[cfg(target_os = "linux")]
pub fn platform() -> Result<Platform, CaptureError> {
    iris_platform_linux::platform()
}

#[cfg(windows)]
pub fn start_service(
    on_event: impl Fn(AppEvent) + Send + Sync + 'static,
    hotkeys: iris_config::HotkeySettings,
) -> Result<Box<dyn AppService>, String> {
    Ok(Box::new(iris_platform_win::tray::PlatformService::start(
        on_event, hotkeys,
    )?))
}

#[cfg(target_os = "macos")]
pub fn start_service(
    on_event: impl Fn(AppEvent) + Send + Sync + 'static,
    hotkeys: iris_config::HotkeySettings,
) -> Result<Box<dyn AppService>, String> {
    Ok(Box::new(
        iris_platform_mac::service::PlatformService::start(on_event, hotkeys)?,
    ))
}

#[cfg(target_os = "linux")]
pub fn start_service(
    on_event: impl Fn(AppEvent) + Send + Sync + 'static,
    hotkeys: iris_config::HotkeySettings,
) -> Result<Box<dyn AppService>, String> {
    Ok(Box::new(iris_platform_linux::PlatformService::start(
        on_event, hotkeys,
    )?))
}

/// Run any internal clipboard owner before probing the desktop or opening UI.
pub fn run_process_helper() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    iris_platform_linux::init_process()?;
    Ok(())
}

#[cfg(windows)]
pub fn init_process() {
    iris_platform_win::init_dpi_awareness();
}

#[cfg(target_os = "macos")]
pub fn init_process() {
    iris_platform_mac::init_process();
}

#[cfg(target_os = "linux")]
pub fn init_process() {
    // run_process_helper validated the inherited display before argument parsing.
}

#[cfg(windows)]
pub fn trim_working_set() {
    iris_platform_win::trim_working_set();
}

#[cfg(target_os = "macos")]
pub fn trim_working_set() {
    iris_platform_mac::trim_working_set();
}

#[cfg(target_os = "linux")]
pub fn trim_working_set() {
    iris_platform_linux::trim_working_set();
}

/// Share the event loop's display connection with the platform backend.
pub fn bind_display(display: winit::event_loop::OwnedDisplayHandle) {
    #[cfg(target_os = "linux")]
    iris_platform_linux::bind_display(display);
    #[cfg(not(target_os = "linux"))]
    let _ = display;
}

/// A lock conflict is a normal second launch. Other failures prevent startup.
pub fn acquire_single_instance() -> Result<bool, String> {
    #[cfg(windows)]
    return Ok(iris_platform_win::tray::acquire_single_instance());
    #[cfg(target_os = "macos")]
    return Ok(iris_platform_mac::acquire_single_instance());
    #[cfg(target_os = "linux")]
    iris_platform_linux::acquire_single_instance()
}

/// Unix command socket for the current graphical session.
pub fn ipc_path() -> Result<std::path::PathBuf, String> {
    #[cfg(target_os = "linux")]
    return iris_platform_linux::ipc_path();
    #[cfg(not(target_os = "linux"))]
    Err("resident socket paths are only available on Linux".into())
}

#[cfg(windows)]
pub fn signal_existing_instance() {
    iris_platform_win::tray::signal_existing_instance();
}

#[cfg(target_os = "macos")]
pub fn signal_existing_instance() {
    iris_platform_mac::signal_existing_instance();
}

#[cfg(target_os = "linux")]
pub fn signal_existing_instance() {
    iris_platform_linux::signal_existing_instance();
}

/// Reuse the resident settings or about window when the platform supports it.
pub fn forward_to_resident(event: AppEvent) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    if iris_platform_linux::resident_running()? {
        activate_resident(&[event])?;
        return Ok(true);
    }
    let _ = event;
    Ok(false)
}

/// Forward startup actions to the existing resident. Platforms whose
/// instance protocol supports only activation keep their existing behaviour.
pub fn activate_resident(events: &[AppEvent]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        iris_platform_linux::activate_resident(events)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = events;
        signal_existing_instance();
        Ok(())
    }
}

/// Whether launching the resident app at user login is currently enabled.
#[cfg(windows)]
pub fn launch_at_login_enabled() -> Result<bool, String> {
    iris_platform_win::startup::launch_at_login_enabled()
}

/// Whether launching the resident app at user login is currently enabled.
#[cfg(target_os = "macos")]
pub fn launch_at_login_enabled() -> Result<bool, String> {
    iris_platform_mac::startup::launch_at_login_enabled()
}

/// Whether launching the resident app at user login is currently enabled.
#[cfg(target_os = "linux")]
pub fn launch_at_login_enabled() -> Result<bool, String> {
    iris_platform_linux::launch_at_login_enabled()
}

/// Other targets have no startup integration yet.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn launch_at_login_enabled() -> Result<bool, String> {
    Ok(false)
}

/// Enable or disable launching the resident app at user login.
#[cfg(windows)]
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    iris_platform_win::startup::set_launch_at_login(enabled)
}

/// Enable or disable launching the resident app at user login.
#[cfg(target_os = "macos")]
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    iris_platform_mac::startup::set_launch_at_login(enabled)
}

/// Enable or disable launching the resident app at user login.
#[cfg(target_os = "linux")]
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    iris_platform_linux::set_launch_at_login(enabled)
}

/// Auto-detected platform/session capabilities and active enhancements.
#[cfg(windows)]
pub fn system_diagnostics() -> iris_config::SystemDiagnostics {
    iris_platform_win::system_diagnostics()
}

/// Auto-detected platform/session capabilities and active enhancements.
#[cfg(target_os = "macos")]
pub fn system_diagnostics() -> iris_config::SystemDiagnostics {
    iris_platform_mac::system_diagnostics()
}

/// Auto-detected platform/session capabilities and active enhancements.
#[cfg(target_os = "linux")]
pub fn system_diagnostics() -> iris_config::SystemDiagnostics {
    let mut report = iris_platform_linux::system_diagnostics();
    let (state, detail) = match iris_ocr::discover_model_dir(None) {
        Ok(path) => (
            iris_config::CapabilityState::Active,
            path.display().to_string(),
        ),
        Err(err) => (iris_config::CapabilityState::Unavailable, err.to_string()),
    };
    report.capabilities.push(iris_config::CapabilityItem {
        name: iris_i18n::t("OCR model files").into(),
        state,
        detail,
    });
    report
}

/// Execute an OS remediation action offered by the Diagnostics page.
#[cfg(target_os = "macos")]
pub fn handle_system_action(action: iris_config::SystemAction) {
    match action {
        iris_config::SystemAction::RequestAccessibility
        | iris_config::SystemAction::GrantSystemAppProtectionOverride => {
            iris_platform_mac::request_accessibility_permission();
            iris_platform_mac::open_accessibility_settings_pane();
        }
    }
}

/// Execute an OS remediation action offered by the Diagnostics page.
#[cfg(not(target_os = "macos"))]
pub fn handle_system_action(_action: iris_config::SystemAction) {}

/// Minimal report for targets without a native platform backend.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn system_diagnostics() -> iris_config::SystemDiagnostics {
    iris_config::SystemDiagnostics {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
        session: "Unknown".into(),
        compositor: "Unknown".into(),
        detection_source: "std::env::consts".into(),
        capabilities: Vec::new(),
        system_action: None,
    }
}

/// Other targets have no startup integration yet.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn set_launch_at_login(_enabled: bool) -> Result<(), String> {
    Err(iris_i18n::t("Launch at login is not supported on this platform.").to_string())
}
