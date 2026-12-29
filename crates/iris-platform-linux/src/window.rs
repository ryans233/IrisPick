//! Wayland-safe window and process hooks.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use iris_core::frame::MonitorInfo;
use iris_platform::{PinMenuAction, PinMenuResult, WindowOps};
use wayland_backend::sys::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1;
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::{Fullscreen, Window, WindowAttributes};

pub struct LinuxWindowOps;

struct InhibitorState;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for InhibitorState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(InhibitorState: ignore WlSeat);
delegate_noop!(InhibitorState: ignore ZwpKeyboardShortcutsInhibitManagerV1);
delegate_noop!(InhibitorState: ignore ZwpKeyboardShortcutsInhibitorV1);

struct OverlayShortcutInhibitor {
    conn: Connection,
    inhibitor: ZwpKeyboardShortcutsInhibitorV1,
    manager: ZwpKeyboardShortcutsInhibitManagerV1,
    seat: WlSeat,
}

impl Drop for OverlayShortcutInhibitor {
    fn drop(&mut self) {
        self.inhibitor.destroy();
        self.manager.destroy();
        if self.seat.version() >= 5 {
            self.seat.release();
        }
        let _ = self.conn.flush();
    }
}

static OVERLAY_INHIBITOR: Mutex<Option<OverlayShortcutInhibitor>> = Mutex::new(None);
static PENDING_PIN_POS: Mutex<Option<(f64, f64)>> = Mutex::new(None);

fn install_shortcut_inhibitor(window: &Window) -> Option<OverlayShortcutInhibitor> {
    let RawDisplayHandle::Wayland(display_handle) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    let RawWindowHandle::Wayland(window_handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let display_ptr = display_handle.display.as_ptr();
    let surface_ptr = window_handle.surface.as_ptr();
    if display_ptr.is_null() || surface_ptr.is_null() {
        return None;
    }

    let backend = unsafe { Backend::from_foreign_display(display_ptr.cast()) };
    let conn = Connection::from_backend(backend);
    let obj_id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface_ptr.cast()) }.ok()?;
    let surface = WlSurface::from_id(&conn, obj_id).ok()?;

    let (globals, queue) = registry_queue_init::<InhibitorState>(&conn).ok()?;
    let qh = queue.handle();
    let manager: ZwpKeyboardShortcutsInhibitManagerV1 = globals.bind(&qh, 1..=1, ()).ok()?;
    let seat: WlSeat = globals.bind(&qh, 1..=5, ()).ok()?;
    let inhibitor = manager.inhibit_shortcuts(&surface, &seat, &qh, ());
    let _ = conn.flush();
    Some(OverlayShortcutInhibitor {
        conn,
        inhibitor,
        manager,
        seat,
    })
}

fn wayland_session_present() -> bool {
    // Matches winit's Linux backend selection: Wayland wins whenever a
    // Wayland display or socket is present, and Wayland cannot keep an
    // xdg_toplevel hidden at creation time.
    let non_empty = |key: &str| std::env::var_os(key).is_some_and(|value| !value.is_empty());
    non_empty("WAYLAND_DISPLAY") || non_empty("WAYLAND_SOCKET")
}

fn parse_xdg_user_dir(contents: &str, key: &str, home: &Path) -> Option<PathBuf> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            continue;
        };
        if lhs.trim() != key {
            continue;
        }
        let raw = rhs.trim().trim_matches('"');
        if raw.is_empty() {
            return None;
        }
        if let Some(rest) = raw.strip_prefix("$HOME") {
            let rel = rest.trim_start_matches('/');
            return Some(if rel.is_empty() {
                home.to_path_buf()
            } else {
                home.join(rel)
            });
        }
        return Some(PathBuf::from(raw));
    }
    None
}

fn resolve_pictures_dir(
    xdg_pictures: Option<&str>,
    user_dirs_contents: Option<&str>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = xdg_pictures.filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir).join("IrisPick"));
    }
    if let (Some(contents), Some(home)) = (user_dirs_contents, home)
        && let Some(dir) = parse_xdg_user_dir(contents, "XDG_PICTURES_DIR", home)
    {
        return Some(dir.join("IrisPick"));
    }
    home.map(|home| home.join("Pictures").join("IrisPick"))
}

impl WindowOps for LinuxWindowOps {
    fn init_process(&self) {
        crate::wm::ensure_session_pin_rules();
    }

    fn local_utc_offset_secs(&self) -> i32 {
        chrono::Local::now().offset().local_minus_utc()
    }

    fn pictures_dir(&self) -> Option<PathBuf> {
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let xdg_pictures = std::env::var("XDG_PICTURES_DIR").ok();
        let user_dirs_path = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(".config")))
            .map(|config| config.join("user-dirs.dirs"));
        let contents = user_dirs_path.and_then(|path| std::fs::read_to_string(path).ok());
        resolve_pictures_dir(
            xdg_pictures.as_deref(),
            contents.as_deref(),
            home.as_deref(),
        )
    }

    fn overlay_attributes(
        &self,
        attrs: WindowAttributes,
        _owner: Option<isize>,
        _monitor: &MonitorInfo,
    ) -> WindowAttributes {
        attrs
            .with_name(crate::APP_ID, "irispick-overlay")
            .with_fullscreen(Some(Fullscreen::Borderless(None)))
    }

    fn prepare_overlay(&self, _window: &Window) {}

    fn place_overlay(&self, window: &Window, monitor: &MonitorInfo) {
        let matched = window
            .available_monitors()
            .find(|candidate| candidate.name().as_deref() == Some(monitor.device_name.as_str()));
        if matched.is_some() {
            window.set_fullscreen(Some(Fullscreen::Borderless(matched)));
        }
    }

    fn overlay_shown(&self, window: &Window) {
        let mut slot = OVERLAY_INHIBITOR
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = None;
        if let Some(inhibitor) = install_shortcut_inhibitor(window) {
            log::debug!("overlay: compositor keyboard shortcuts inhibited");
            *slot = Some(inhibitor);
        }
    }

    fn native_handle(&self, _window: &Window) -> Option<isize> {
        None
    }

    fn trim_memory(&self) {
        crate::trim_working_set();
    }

    fn show_error(&self, title: &str, message: &str) {
        log::error!("{title}: {message}");
        let _ = rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Error)
            .show();
    }

    fn supports_window_opacity(&self) -> bool {
        false
    }

    fn can_present_before_show(&self) -> bool {
        false
    }

    fn supports_window_parking(&self) -> bool {
        false
    }

    fn supports_hidden_windows(&self) -> bool {
        !wayland_session_present()
    }

    fn set_mouse_passthrough(&self, window: &Window, enabled: bool) {
        let _ = window.set_cursor_hittest(!enabled);
    }

    fn pin_window_scale(&self) -> f64 {
        // Clear any stale target from a previous pin before resolving this one.
        *PENDING_PIN_POS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        crate::display::monitor_at_pointer()
            .or_else(|| crate::display::monitors().into_iter().next())
            .map(|monitor| f64::from(monitor.scale))
            .unwrap_or(1.0)
    }

    fn pin_position_from_physical(&self, x: f64, y: f64) -> Option<winit::dpi::Position> {
        *PENDING_PIN_POS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((x, y));
        Some(winit::dpi::Position::Physical(
            winit::dpi::PhysicalPosition::new(x.round() as i32, y.round() as i32),
        ))
    }

    fn cursor_position(&self) -> Option<winit::dpi::PhysicalPosition<i32>> {
        crate::cursor_position().map(|(x, y)| winit::dpi::PhysicalPosition::new(x, y))
    }

    fn floating_window_shown(&self, _window: &Window) {
        let target_pos = PENDING_PIN_POS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        crate::wm::spawn_pin_placement(target_pos);
    }

    fn show_pin_menu(
        &self,
        window: &Window,
        position: winit::dpi::PhysicalPosition<i32>,
        items: &[PinMenuAction],
    ) -> PinMenuResult {
        crate::pin_menu::show_pin_menu(window, position, items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_xdg_pictures_dir_from_env_and_user_dirs() {
        let home = Path::new("/home/alice");
        assert_eq!(
            resolve_pictures_dir(Some("/mnt/pics"), None, Some(home)),
            Some(PathBuf::from("/mnt/pics/IrisPick"))
        );

        let user_dirs =
            "# comment\nXDG_DESKTOP_DIR=\"$HOME/桌面\"\nXDG_PICTURES_DIR=\"$HOME/图片\"\n";
        assert_eq!(
            resolve_pictures_dir(None, Some(user_dirs), Some(home)),
            Some(PathBuf::from("/home/alice/图片/IrisPick"))
        );

        let absolute = "XDG_PICTURES_DIR=\"/data/Pictures\"\n";
        assert_eq!(
            resolve_pictures_dir(None, Some(absolute), Some(home)),
            Some(PathBuf::from("/data/Pictures/IrisPick"))
        );

        assert_eq!(
            resolve_pictures_dir(None, None, Some(home)),
            Some(PathBuf::from("/home/alice/Pictures/IrisPick"))
        );
    }
}
