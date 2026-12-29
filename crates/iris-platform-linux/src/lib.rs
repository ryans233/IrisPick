//! Linux platform adapters for Wayland and X11. Wayland uses direct capture
//! protocols or an interactive desktop portal. X11 uses RandR, GetImage,
//! EWMH and passive key grabs. Both share the clipboard, tray and resident IPC.

#![cfg(target_os = "linux")]

mod atspi_tree;
pub mod capture;
pub mod clipboard;
pub mod display;
pub mod gnome_extension;
#[cfg(feature = "wgpu-backend")]
pub mod gpu;
mod pin_menu;
mod pipewire_capture;
pub mod service;
pub mod startup;
pub mod tray;
pub mod ui_detect;
pub mod window;
pub mod wm;
mod x11;
mod x11_hotkeys;

pub(crate) fn is_x11() -> bool {
    let present = |key: &str| std::env::var_os(key).is_some_and(|v| !v.is_empty());
    !present("WAYLAND_DISPLAY") && !present("WAYLAND_SOCKET") && present("DISPLAY")
}

use std::sync::Arc;

use iris_element::{DetectorHost, UiElementDetector};
use iris_gpu_api::SharedTextureImporter;
use iris_platform::{CaptureError, Platform};

/// Assemble the Linux backends behind the shared platform traits.
pub fn platform() -> Result<Platform, CaptureError> {
    let capture: Arc<dyn iris_platform::Capture> = if is_x11() {
        Arc::new(x11::X11Capture)
    } else {
        Arc::new(capture::LinuxCapture::new())
    };
    Ok(Platform::new(
        capture,
        Arc::new(clipboard::LinuxClipboard::new()),
        Arc::new(window::LinuxWindowOps),
    )
    .with_element_detector(ui_detector()))
}

/// Shared-texture importer using Vulkan DMA-BUF import via `wgpu-hal`.
#[cfg(feature = "wgpu-backend")]
pub fn importer() -> Arc<dyn SharedTextureImporter> {
    Arc::new(gpu::LinuxImporter)
}

#[cfg(not(feature = "wgpu-backend"))]
pub fn importer() -> Arc<dyn SharedTextureImporter> {
    struct NoWgpuImporter;
    impl SharedTextureImporter for NoWgpuImporter {}
    Arc::new(NoWgpuImporter)
}

/// Process-wide setup. Also intercepts the internal one-shot Wayland clipboard
/// owner subprocess (`IRISPICK_INTERNAL_CLIPBOARD_SERVE=1`) before acquiring
/// the single-instance lock.
pub fn init_process() {
    if std::env::var_os(clipboard::HELPER_ENV).is_some() {
        clipboard::run_clipboard_helper_and_exit();
    }
}

/// Return unused heap pages to the OS when running under glibc.
pub fn trim_working_set() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Global physical cursor position when exposed by the desktop.
pub fn cursor_position() -> Option<(i32, i32)> {
    if is_x11() {
        x11::cursor_position()
    } else {
        wm::cursor_position()
    }
}

/// Auto-detected platform/session capabilities and active enhancements.
pub fn system_diagnostics() -> iris_config::SystemDiagnostics {
    wm::collect_diagnostics()
}

pub use gnome_extension::{
    GNOME_EXTENSION_UUID, GnomeExtensionStatus, GnomeSetupOutcome, extension_status,
    is_gnome_session,
};
pub use service::{APP_ID, acquire_single_instance, signal_existing_instance};

/// Ensure the GNOME helper extension is ready when element detection is on.
pub fn ensure_element_detection() -> GnomeSetupOutcome {
    if is_x11() {
        GnomeSetupOutcome::NotGnome
    } else {
        gnome_extension::ensure_gnome_extension()
    }
}

/// True when GNOME element detection needs interactive install/enable consent.
pub fn element_setup_required() -> bool {
    !is_x11() && gnome_extension::setup_required()
}

/// Async X11 or compositor window detector with optional AT-SPI refinement.
pub fn ui_detector() -> Arc<dyn UiElementDetector> {
    Arc::new(DetectorHost::new(ui_detect::LinuxDetectorEngine::new()))
}
