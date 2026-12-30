//! Linux platform adapters for Wayland and X11. Wayland uses direct capture
//! protocols or an interactive desktop portal. X11 uses RandR, GetImage,
//! EWMH and passive key grabs. Both share the clipboard, tray and resident IPC.

#![cfg(target_os = "linux")]

mod atspi_tree;
mod capture;
mod clipboard;
mod compositor_ipc;
mod display;
mod element_setup;
mod gnome_extension;
#[cfg(feature = "wgpu-backend")]
mod gpu;
mod pin_menu;
mod pipewire_capture;
mod portal;
mod sandbox;
mod service;
mod startup;
mod tray;
mod ui_detect;
mod wayland;
mod window;
mod wm;
mod x11;
mod x11_hotkeys;

pub use wayland::bind_display;
pub(crate) use wayland::is_x11;

use std::sync::Arc;

use iris_element::{DetectorHost, UiElementDetector};
use iris_gpu_api::SharedTextureImporter;
use iris_platform::{CaptureError, Platform};

/// Connect without blocking on a full Unix listen backlog. Wayland polls
/// the nonblocking descriptor directly. Request/reply clients switch back
/// to blocking I/O with bounded reads and writes after connecting.
fn connect_unix(
    path: &std::path::Path,
    timeout: Option<std::time::Duration>,
) -> std::io::Result<std::os::unix::net::UnixStream> {
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, socket_with};

    let addr = SocketAddrUnix::new(path)?;
    let fd = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )?;
    rustix::net::connect(&fd, &addr)?;
    let stream = std::os::unix::net::UnixStream::from(fd);
    if let Some(timeout) = timeout {
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        stream.set_nonblocking(false)?;
    }
    Ok(stream)
}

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
pub fn init_process() -> Result<(), String> {
    // winit consumes WAYLAND_SOCKET when it builds its event loop.
    wayland::remember_session()?;
    if std::env::var_os(clipboard::HELPER_ENV).is_some() {
        clipboard::run_clipboard_helper_and_exit();
    }
    Ok(())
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

pub use display::wayland_logical_size;
pub use element_setup::{
    configure_element_detection, element_setup_required, ensure_element_setup,
};
pub(crate) use gnome_extension::{GnomeExtensionStatus, extension_status, is_gnome_session};
pub use service::{
    APP_ID, PlatformService, acquire_single_instance, activate_resident, ipc_path,
    resident_running, signal_existing_instance,
};
pub use startup::{launch_at_login_enabled, set_launch_at_login};
pub use window::apply_attributes;

/// Async X11 or compositor window detector with optional AT-SPI refinement.
pub fn ui_detector() -> Arc<dyn UiElementDetector> {
    Arc::new(DetectorHost::new(ui_detect::LinuxDetectorEngine::new()))
}
