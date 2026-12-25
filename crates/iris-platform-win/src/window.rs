//! Window/process hooks for Windows: DWM transitions, taskbar, DPI, memory
//! trimming and native error dialogs.

use iris_platform::{PinMenuAction, PinMenuResult, WindowOps};
use std::path::PathBuf;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

pub struct WindowsWindowOps;

/// Native HWND of a winit window.
pub fn hwnd(window: &Window) -> Option<isize> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

fn pin_menu_label(action: PinMenuAction) -> &'static str {
    match action {
        PinMenuAction::CopyImage => iris_i18n::t("Copy image"),
        PinMenuAction::SaveImage => iris_i18n::t("Save image"),
        PinMenuAction::CopyOriginal => iris_i18n::t("Copy original image"),
        PinMenuAction::SaveOriginal => iris_i18n::t("Save original image as"),
        PinMenuAction::Thumbnail => iris_i18n::t("Thumbnail mode"),
        PinMenuAction::Brighten => iris_i18n::t("Brightness +10%"),
        PinMenuAction::Darken => iris_i18n::t("Brightness -10%"),
        PinMenuAction::RestoreImage => iris_i18n::t("Restore original image"),
        PinMenuAction::ResetZoom => iris_i18n::t("Reset zoom to 100%"),
        PinMenuAction::CopyText => iris_i18n::t("Copy all text"),
        PinMenuAction::PlainText => iris_i18n::t("Ignore formatting"),
        PinMenuAction::Topmost => iris_i18n::t("Pin on top"),
        PinMenuAction::Lock => iris_i18n::t("Lock"),
        PinMenuAction::Passthrough => iris_i18n::t("Mouse passthrough"),
        PinMenuAction::OpacityDown => iris_i18n::t("Opacity -5%"),
        PinMenuAction::OpacityUp => iris_i18n::t("Opacity +5%"),
        PinMenuAction::Close => iris_i18n::t("Close"),
    }
}

/// `TPM_RETURNCMD` returns the picked id directly; winit owns the window's
/// wndproc, so we cannot rely on `WM_COMMAND` delivery here.
fn native_pin_menu(
    window: &Window,
    position: winit::dpi::PhysicalPosition<i32>,
    items: &[PinMenuAction],
) -> PinMenuResult {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, MF_STRING, SetForegroundWindow, TPM_BOTTOMALIGN,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    };
    use windows::core::PCWSTR;

    let Some(handle) = hwnd(window) else {
        return PinMenuResult::Unsupported;
    };
    if items.is_empty() {
        return PinMenuResult::Cancelled;
    }
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return PinMenuResult::Unsupported;
        };
        for (index, action) in items.iter().enumerate() {
            let label: Vec<u16> = pin_menu_label(*action)
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let _ = AppendMenuW(menu, MF_STRING, index + 1, PCWSTR(label.as_ptr()));
        }
        let owner = HWND(handle as *mut core::ffi::c_void);
        let _ = SetForegroundWindow(owner);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            position.x,
            position.y,
            None,
            owner,
            None,
        );
        let _ = DestroyMenu(menu);
        match selected.0 as usize {
            0 => PinMenuResult::Cancelled,
            id if id <= items.len() => PinMenuResult::Selected(items[id - 1]),
            _ => PinMenuResult::Cancelled,
        }
    }
}

impl WindowOps for WindowsWindowOps {
    fn init_process(&self) {
        crate::init_dpi_awareness();
    }
    fn local_utc_offset_secs(&self) -> i32 {
        chrono::Local::now().offset().local_minus_utc()
    }
    fn pictures_dir(&self) -> Option<PathBuf> {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{
            FOLDERID_Pictures, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
        };
        unsafe {
            let path = SHGetKnownFolderPath(&FOLDERID_Pictures, KNOWN_FOLDER_FLAG(0), None).ok()?;
            let text = path.to_string().ok();
            CoTaskMemFree(Some(path.as_ptr().cast()));
            text.filter(|dir| !dir.is_empty())
                .map(|dir| PathBuf::from(dir).join("IrisPick"))
        }
    }

    fn overlay_attributes(
        &self,
        attrs: winit::window::WindowAttributes,
        owner: Option<isize>,
        _monitor: &iris_core::frame::MonitorInfo,
    ) -> winit::window::WindowAttributes {
        use winit::platform::windows::WindowAttributesExtWindows;

        // Owned windows never get a taskbar button (winit skips
        // WS_EX_APPWINDOW for them); the owner is the hidden tray window.
        match owner.filter(|hwnd| *hwnd != 0) {
            Some(owner) => attrs.with_owner_window(owner),
            None => attrs,
        }
    }

    fn prepare_overlay(&self, window: &Window) {
        if let Some(hwnd) = hwnd(window) {
            crate::disable_window_transitions(hwnd);
        }
    }

    fn overlay_shown(&self, window: &Window) {
        if let Some(hwnd) = hwnd(window) {
            crate::hide_from_taskbar(hwnd);
        }
    }

    fn prepare_floating_window(&self, window: &Window) {
        if let Some(handle) = hwnd(window) {
            crate::disable_window_transitions(handle);
            crate::hide_from_taskbar(handle);
        }
    }

    fn floating_window_shown(&self, window: &Window) {
        if let Some(handle) = hwnd(window) {
            crate::hide_from_taskbar(handle);
        }
    }

    fn native_handle(&self, window: &Window) -> Option<isize> {
        hwnd(window)
    }

    fn trim_memory(&self) {
        crate::trim_working_set();
    }

    fn show_error(&self, title: &str, message: &str) {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::PCWSTR;

        let wide =
            |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
        let title = wide(title);
        let message = wide(message);
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(message.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    fn set_window_opacity(&self, window: &Window, opacity: f32) {
        use windows::Win32::Foundation::{COLORREF, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes,
            SetWindowLongPtrW, WS_EX_LAYERED,
        };

        let Some(handle) = hwnd(window) else {
            return;
        };
        let hwnd = HWND(handle as *mut core::ffi::c_void);
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let layered = WS_EX_LAYERED.0 as isize;
            if style & layered == 0 {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | layered);
            }
            let alpha = (opacity.clamp(0.1, 1.0) * 255.0).round() as u8;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
    }

    fn set_mouse_passthrough(&self, window: &Window, enabled: bool) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            SetWindowLongPtrW, SetWindowPos, WS_EX_TRANSPARENT,
        };

        let Some(handle) = hwnd(window) else {
            return;
        };
        let hwnd = HWND(handle as *mut core::ffi::c_void);
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let transparent = WS_EX_TRANSPARENT.0 as isize;
            let next = if enabled {
                style | transparent
            } else {
                style & !transparent
            };
            if next != style {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
                );
            }
        }
    }

    fn cursor_position(&self) -> Option<winit::dpi::PhysicalPosition<i32>> {
        crate::cursor_position().map(|point| winit::dpi::PhysicalPosition::new(point.x, point.y))
    }

    fn pin_window_scale(&self) -> f64 {
        crate::display::monitor_at_cursor()
            .map(|monitor| f64::from(monitor.scale))
            .unwrap_or(1.0)
    }

    fn pin_position_from_physical(&self, x: f64, y: f64) -> Option<winit::dpi::Position> {
        Some(winit::dpi::PhysicalPosition::new(x.round() as i32, y.round() as i32).into())
    }

    fn chord_modifiers_down(&self) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
        };
        [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .iter()
            .any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000 != 0)
    }

    fn show_pin_menu(
        &self,
        window: &Window,
        position: winit::dpi::PhysicalPosition<i32>,
        items: &[PinMenuAction],
    ) -> PinMenuResult {
        native_pin_menu(window, position, items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_dir_uses_known_folder() {
        let dir = WindowsWindowOps
            .pictures_dir()
            .expect("Pictures known folder must resolve on Windows");
        assert!(dir.ends_with("IrisPick"));
        assert!(dir.is_absolute());
        eprintln!("resolved save dir: {}", dir.display());
    }
}
