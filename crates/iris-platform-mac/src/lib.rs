//! macOS platform layer: ScreenCaptureKit capture, IOSurface/Metal import,
//! NSPasteboard clipboard, AppKit window hooks and the status-bar service.

#![cfg(target_os = "macos")]

pub mod capture;
pub mod clipboard;
pub mod diagnostics;
pub mod display;
pub mod gpu;
pub mod pin_menu;
pub mod service;
pub mod startup;
pub mod ui_detect;
pub mod window;

use std::sync::Arc;

/// Assemble the macOS backends behind the shared traits.
pub fn platform() -> Result<iris_platform::Platform, iris_platform::CaptureError> {
    let capture = Arc::new(capture::CaptureHandle::start()?);
    Ok(iris_platform::Platform::new(
        capture,
        Arc::new(clipboard::MacClipboard),
        Arc::new(window::MacWindowOps),
    )
    .with_element_detector(Arc::new(ui_detect::MacUiDetector::new())))
}

/// Shared-texture importer, kept separate from `Platform` so the UI-side
/// platform seam stays free of wgpu types.
pub fn importer() -> std::sync::Arc<dyn iris_gpu_api::SharedTextureImporter> {
    std::sync::Arc::new(gpu::MetalImporter)
}

/// Process setup that winit does not cover. AppKit activation policy is set
/// by the event-loop builder; keep this idempotent for probes.
pub fn init_process() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Accessory);
    }
}

/// Preferred system language as a BCP-47 tag (the UI picks a supported UI
/// language and falls back to English when none matches).
pub fn system_locale() -> Option<String> {
    use objc2_foundation::NSLocale;

    if let Some(tag) = NSLocale::preferredLanguages().firstObject() {
        let tag = tag.to_string();
        if !tag.is_empty() {
            return Some(tag);
        }
    }
    let tag = NSLocale::currentLocale().localeIdentifier().to_string();
    (!tag.is_empty()).then_some(tag)
}

/// Return unused pages to the OS after a transient spike.
pub fn trim_working_set() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut core::ffi::c_void, goal: usize) -> usize;
    }
    unsafe {
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}

pub use service::{acquire_single_instance, signal_existing_instance};

pub use display::cursor_physical;

/// Auto-detected platform/session capabilities and active enhancements.
pub fn system_diagnostics() -> iris_config::SystemDiagnostics {
    diagnostics::collect()
}

/// Ask macOS to prompt for and register Accessibility access.
pub fn request_accessibility_permission() -> bool {
    diagnostics::request_accessibility_permission()
}

/// Open the macOS Privacy & Security pane for AX control permission.
pub fn open_accessibility_settings_pane() -> bool {
    diagnostics::open_accessibility_settings_pane()
}
