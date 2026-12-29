//! Windows platform layer: WGC capture service, adapter pool, display metadata,
//! hotkeys, tray, single instance and clipboard.

#![cfg(windows)]

pub mod capture;
pub mod clipboard;
pub mod diagnostics;
pub mod display;
#[cfg(feature = "wgpu-backend")]
pub mod gpu;
pub mod startup;
pub mod tray;
pub mod ui_detect;
pub mod window;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// Assemble the Windows platform backends behind the shared traits.
pub fn platform() -> Result<iris_platform::Platform, iris_platform::CaptureError> {
    use std::sync::Arc;

    let capture = Arc::new(capture::CaptureHandle::start()?);
    Ok(iris_platform::Platform::new(
        capture,
        Arc::new(clipboard::WindowsClipboard),
        Arc::new(window::WindowsWindowOps),
    )
    .with_element_detector(Arc::new(ui_detect::WindowsUiDetector::new())))
}

/// Shared-texture importer, kept separate from `Platform` so the UI-side
/// platform seam stays free of wgpu types. Absent in D3D11-only builds.
#[cfg(feature = "wgpu-backend")]
pub fn importer() -> std::sync::Arc<dyn iris_gpu_api::SharedTextureImporter> {
    std::sync::Arc::new(gpu::WindowsImporter)
}

/// Per-monitor-v2 DPI awareness; failures are logged, never fatal.
pub fn init_dpi_awareness() -> bool {
    let ok = unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok()
    };
    if !ok {
        log::warn!("SetProcessDpiAwarenessContext failed");
    }
    ok
}

/// Auto-detected platform/session capabilities and active enhancements.
pub fn system_diagnostics() -> iris_config::SystemDiagnostics {
    diagnostics::collect()
}

/// Return unused pages to the OS after a transient allocation spike (overlay).
pub fn trim_working_set() {
    unsafe {
        let process = windows::Win32::System::Threading::GetCurrentProcess();
        let _ = windows::Win32::System::ProcessStatus::K32EmptyWorkingSet(process);
    }
}

/// Preferred system language as a BCP-47 locale name.
pub fn system_locale() -> Option<String> {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;

    let mut buffer = [0u16; 128];
    let len = unsafe { GetUserDefaultLocaleName(&mut buffer) };
    if len <= 0 {
        return None;
    }
    let len = (len as usize).saturating_sub(1).min(buffer.len());
    let tag = String::from_utf16_lossy(&buffer[..len]);
    (!tag.is_empty()).then_some(tag)
}

/// Mark a window as a tool window: no taskbar button and no Alt+Tab entry.
pub fn hide_from_taskbar(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };

    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let style = (style & !(WS_EX_APPWINDOW.0 as isize)) | WS_EX_TOOLWINDOW.0 as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        // WS_EX_APPWINDOW is re-added by winit whenever it applies window flags;
        // force the taskbar to re-read the style after that.
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Disable DWM open/close transitions for a window (screenshot overlays must
/// appear and disappear instantly, without the Windows fade animation).
pub fn disable_window_transitions(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
    use windows::core::BOOL;

    let disabled = BOOL(1);
    let result = unsafe {
        DwmSetWindowAttribute(
            HWND(hwnd as *mut core::ffi::c_void),
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disabled as *const BOOL as *const core::ffi::c_void,
            std::mem::size_of::<BOOL>() as u32,
        )
    };
    if let Err(err) = result {
        log::debug!("DwmSetWindowAttribute(transitions): {err}");
    } else {
        log::debug!("window transitions disabled");
    }
}

/// Cursor position in physical pixels (per-monitor-v2 aware process).
pub fn cursor_position() -> Option<POINT> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt).ok()? };
    Some(pt)
}

/// Exists only to pin the `Win32_UI_Controls` feature (`MARGINS` lives there).
#[allow(dead_code)]
fn _margins_type_check() -> windows::Win32::UI::Controls::MARGINS {
    windows::Win32::UI::Controls::MARGINS::default()
}
