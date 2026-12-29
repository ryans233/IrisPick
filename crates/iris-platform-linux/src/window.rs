//! Wayland-safe window and process hooks.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use iris_core::frame::MonitorInfo;
use iris_core::geometry::RectI;
use iris_platform::{PinMenuAction, PinMenuResult, WindowOps};
use wayland_backend::sys::client::{Backend, ObjectId};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy, delegate_noop};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1;
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::{Fullscreen, Window, WindowAttributes};

pub struct LinuxWindowOps;

struct SurfaceState;

delegate_noop!(SurfaceState: ignore WlCompositor);
delegate_noop!(SurfaceState: ignore WlRegion);
delegate_noop!(SurfaceState: ignore WlSeat);
delegate_noop!(SurfaceState: ignore ZwpKeyboardShortcutsInhibitManagerV1);
delegate_noop!(SurfaceState: ignore ZwpKeyboardShortcutsInhibitorV1);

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
static NEXT_PIN: AtomicU64 = AtomicU64::new(1);

fn wayland_surface(window: &Window) -> Option<(Connection, WlSurface)> {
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

    // Both handles belong to the same live winit window. Protocol requests
    // borrow its display and surface and never take ownership of either.
    let conn = crate::wayland::window_connection()
        .filter(|c| c.backend().display_ptr().cast() == display_ptr)
        .unwrap_or_else(|| {
            let backend = unsafe { Backend::from_foreign_display(display_ptr.cast()) };
            Connection::from_backend(backend)
        });
    let obj_id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface_ptr.cast()) }.ok()?;
    let surface = WlSurface::from_id(&conn, obj_id).ok()?;

    Some((conn, surface))
}

fn logical_input_region(rect: RectI, scale: f64) -> RectI {
    let x = (f64::from(rect.x) / scale).floor() as i32;
    let y = (f64::from(rect.y) / scale).floor() as i32;
    let right = (f64::from(rect.right()) / scale).ceil() as i32;
    let bottom = (f64::from(rect.bottom()) / scale).ceil() as i32;
    RectI::new(x, y, right - x, bottom - y)
}

fn restrict_pin_input(window: &Window, rect: RectI) -> Option<()> {
    let (conn, surface) = wayland_surface(window)?;
    let rect = logical_input_region(rect, window.scale_factor());
    if rect.is_empty() {
        return None;
    }
    let (globals, queue) = crate::wayland::registry_queue_init::<SurfaceState>(
        &conn,
        crate::wayland::setup_deadline(),
    )
    .ok()?;
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=7, ()).ok()?;
    let region = compositor.create_region(&qh, ());
    region.add(rect.x, rect.y, rect.w, rect.h);
    surface.set_input_region(Some(&region));
    region.destroy();
    if compositor.version() >= 7 {
        compositor.release();
    }
    // The host's next present commits the input region along with the bar.
    window.request_redraw();
    Some(())
}

fn x11_window(window: &Window) -> Option<u32> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        _ => None,
    }
}

fn x11_opacity(window: &Window, opacity: f32) -> Option<()> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    let id = x11_window(window)?;
    let (conn, _) = x11rb::connect(None).ok()?;
    let atom = conn
        .intern_atom(false, b"_NET_WM_WINDOW_OPACITY")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let value = (f64::from(opacity.clamp(0.0, 1.0)) * f64::from(u32::MAX)).round() as u32;
    conn.change_property32(PropMode::REPLACE, id, atom, AtomEnum::CARDINAL, &[value])
        .ok()?
        .check()
        .ok()
}

fn x11_pin_input(window: &Window, exit: Option<RectI>) -> Option<()> {
    use x11rb::protocol::shape::{ConnectionExt, SK, SO};
    use x11rb::protocol::xproto::{ClipOrdering, Rectangle};

    let id = x11_window(window)?;
    let (conn, _) = x11rb::connect(None).ok()?;
    if let Some(rect) = exit {
        let shape = Rectangle {
            x: rect.x.try_into().ok()?,
            y: rect.y.try_into().ok()?,
            width: rect.w.try_into().ok()?,
            height: rect.h.try_into().ok()?,
        };
        conn.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            id,
            0,
            0,
            &[shape],
        )
        .ok()?
        .check()
        .ok()?;
    } else {
        // Remove the restriction so the default input shape follows resizes.
        conn.shape_mask(SO::SET, SK::INPUT, id, 0, 0, x11rb::NONE)
            .ok()?
            .check()
            .ok()?;
    }
    Some(())
}

fn install_shortcut_inhibitor(window: &Window) -> Option<OverlayShortcutInhibitor> {
    let (conn, surface) = wayland_surface(window)?;
    let (globals, queue) = crate::wayland::registry_queue_init::<SurfaceState>(
        &conn,
        crate::wayland::setup_deadline(),
    )
    .ok()?;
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
            .find(|candidate| candidate.name().as_deref() == Some(monitor.device_name.as_str()))
            .or_else(|| {
                // A RandR monitor can have a different name from its output.
                if !crate::is_x11() {
                    return None;
                }
                window.available_monitors().find(|candidate| {
                    let pos = candidate.position();
                    let size = candidate.size();
                    let bounds = monitor.bounds_phys;
                    pos.x == bounds.x
                        && pos.y == bounds.y
                        && size.width == bounds.width_u32()
                        && size.height == bounds.height_u32()
                })
            });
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

    fn native_handle(&self, window: &Window) -> Option<isize> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Xlib(h) => Some(h.window as isize),
            RawWindowHandle::Xcb(h) => Some(h.window.get() as isize),
            _ => None,
        }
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
        // The X11 compositor reads the property even if it starts after us.
        crate::is_x11()
    }

    fn set_window_opacity(&self, window: &Window, opacity: f32) {
        if crate::is_x11() && x11_opacity(window, opacity).is_none() {
            log::warn!("failed to set X11 pin opacity");
        }
    }

    fn can_present_before_show(&self) -> bool {
        crate::is_x11()
    }

    fn supports_window_parking(&self) -> bool {
        false
    }

    fn supports_hidden_windows(&self) -> bool {
        !crate::wayland::is_wayland()
    }

    fn set_mouse_passthrough(&self, window: &Window, enabled: bool) {
        let _ = window.set_cursor_hittest(!enabled);
    }

    fn set_pin_input_region(&self, window: &Window, exit: Option<RectI>) -> bool {
        if !is_wayland_window(window) {
            return x11_pin_input(window, exit).is_some();
        }
        match exit {
            Some(rect) => restrict_pin_input(window, rect).is_some(),
            None => window.set_cursor_hittest(true).is_ok(),
        }
    }

    fn set_pin_topmost(&self, window: &Window, enabled: bool) -> bool {
        if is_wayland_window(window) {
            return crate::wm::set_pin_topmost(&window.title(), enabled);
        }
        window.set_window_level(if enabled {
            winit::window::WindowLevel::AlwaysOnTop
        } else {
            winit::window::WindowLevel::Normal
        });
        true
    }

    fn pin_window_scale(&self) -> f64 {
        // Clear any stale target from a previous pin before resolving this one.
        *PENDING_PIN_POS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let monitor = if crate::is_x11() {
            crate::x11::monitor_at_pointer().or_else(|| crate::x11::monitors().into_iter().next())
        } else {
            crate::display::monitor_at_pointer()
                .or_else(|| crate::display::monitors().into_iter().next())
        };
        monitor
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

    fn prepare_floating_window(&self, window: &Window) {
        if is_wayland_window(window) {
            // The app id stays stable for compositor rules. Distinguish even
            // simultaneous new pins by their unique, non-content titles.
            let seq = NEXT_PIN.fetch_add(1, Ordering::Relaxed);
            window.set_title(&format!("{} #{seq}", window.title()));
        }
    }

    fn pin_window_shown(&self, window: &Window, topmost: bool) {
        let target_pos = PENDING_PIN_POS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if is_wayland_window(window) {
            // Shell can list a 0×0 pin before Mutter has placed it. Its first
            // layout would overwrite a move sent at that point.
            let first_frame = if crate::is_gnome_session() {
                wayland_surface(window)
                    // Only the retained display can outlive this window on the worker.
                    .filter(|(conn, _)| crate::wayland::window_connection().as_ref() == Some(conn))
                    .map(|(conn, surface)| crate::wayland::FrameCallback::request(&conn, &surface))
            } else {
                None
            };
            crate::wm::spawn_pin_placement_when_ready(
                window.title(),
                target_pos,
                topmost,
                first_frame,
            );
        }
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

fn is_wayland_window(window: &Window) -> bool {
    window
        .window_handle()
        .is_ok_and(|handle| matches!(handle.as_raw(), RawWindowHandle::Wayland(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_region_rounds_both_edges_outwards() {
        let physical = RectI::new(11, 10, 51, 31);
        assert_eq!(logical_input_region(physical, 1.0), physical);
        assert_eq!(
            logical_input_region(physical, 1.5),
            RectI::new(7, 6, 35, 22)
        );
        assert_eq!(
            logical_input_region(RectI::new(0, 0, 1, 1), 2.0),
            RectI::new(0, 0, 1, 1)
        );
    }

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
