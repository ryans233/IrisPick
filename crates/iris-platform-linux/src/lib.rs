//! Linux / Wayland platform layer (Stage 3).
//!
//! Provides Wayland output enumeration (`wp-color-management-v1` HDR metadata),
//! active monitor IPC (Niri/Hyprland/Sway), multi-tier screen capture
//! (`ext-image-copy-capture-v1`, `wlr-screencopy`, `xdg-desktop-portal` with
//! Vulkan DMA-BUF zero-copy import), compositor window element detection,
//! persistent clipboard hosting (`wl-clipboard-rs` with one-shot helper handoff
//! and `arboard` fallback), single-instance Unix socket IPC,
//! `StatusNotifierItem` tray + `dbusmenu`, `GlobalShortcuts` portal with host
//! app-id registration, keyboard-shortcuts inhibition on overlays, and XDG
//! autostart management.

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

use std::sync::Arc;

use iris_element::{DetectorHost, UiElementDetector};
use iris_gpu_api::SharedTextureImporter;
use iris_platform::{CaptureError, Platform};

/// Assemble the Linux backends behind the shared platform traits.
pub fn platform() -> Result<Platform, CaptureError> {
    Ok(Platform::new(
        Arc::new(capture::LinuxCapture::new()),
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

/// Global physical cursor position on compositors that expose it (Hyprland / KWin).
pub fn cursor_position() -> Option<(i32, i32)> {
    wm::cursor_position()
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
    gnome_extension::ensure_gnome_extension()
}

/// True when GNOME element detection needs interactive install/enable consent.
pub fn element_setup_required() -> bool {
    gnome_extension::setup_required()
}

/// Async compositor window detector backed by Niri / Hyprland / Sway IPC.
pub fn ui_detector() -> Arc<dyn UiElementDetector> {
    Arc::new(DetectorHost::new(ui_detect::LinuxDetectorEngine::new()))
}
