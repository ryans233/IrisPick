//! Linux compositor/window-manager detection, Wayland global probing and
//! global cursor position.
//!
//! Pin placement lives in `pins`, KWin's scripting bridge in `kwin` and
//! diagnostics assembly in `diagnostics`.

use std::path::Path;
use std::time::Duration;

use iris_core::frame::MonitorInfo;
use serde_json::Value;

use crate::compositor_ipc::{hyprland_request, hyprland_socket_path};

mod diagnostics;
mod kwin;
mod pins;

pub use diagnostics::collect_diagnostics;
pub(crate) use kwin::{kwin_query_state, kwin_window_entries};
pub use pins::ensure_session_pin_rules;
pub(crate) use pins::{pin_window_positions, set_pin_topmost, spawn_pin_placement_when_ready};

/// Application id shared by pin windows, compositor rules and KWin scripts.
pub const PIN_APP_ID: &str = "io.github.irispick.IrisPick.pin";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompositorKind {
    Niri,
    Hyprland,
    Sway,
    KWin,
    Gnome,
    OtherWayland(String),
    X11(String),
    Unknown,
}

impl CompositorKind {
    pub fn display_name(&self) -> String {
        match self {
            Self::Niri => "Niri".into(),
            Self::Hyprland => "Hyprland".into(),
            Self::Sway => "Sway".into(),
            Self::KWin => "KWin (KDE Plasma)".into(),
            Self::Gnome => "GNOME".into(),
            Self::OtherWayland(name) => name.clone(),
            Self::X11(name) => name.clone(),
            Self::Unknown => "Unknown".into(),
        }
    }
}

/// Summary of Wayland globals advertised by the running compositor.
#[derive(Debug, Clone, Default)]
pub struct WaylandGlobals {
    pub ext_image_copy_capture: bool,
    pub wlr_screencopy_version: u32,
    pub linux_dmabuf: bool,
    pub wp_color_manager: bool,
    pub wlr_layer_shell: bool,
    pub keyboard_shortcuts_inhibit: bool,
    pub ext_data_control: bool,
    pub wlr_data_control: bool,
    pub xdg_output: bool,
}

/// Query advertised Wayland globals in a single roundtrip.
pub fn probe_wayland_globals() -> Option<WaylandGlobals> {
    let deadline = crate::wayland::setup_deadline();
    let conn = crate::wayland::connect().ok()?;
    let (globals, _queue) = crate::wayland::registry_queue_init::<()>(&conn, deadline).ok()?;
    let mut info = WaylandGlobals::default();
    for g in globals.list() {
        match g.interface.as_str() {
            "ext_image_copy_capture_manager_v1" => info.ext_image_copy_capture = true,
            "zwlr_screencopy_manager_v1" => {
                info.wlr_screencopy_version = info.wlr_screencopy_version.max(g.version);
            }
            "zwp_linux_dmabuf_v1" => info.linux_dmabuf = true,
            "wp_color_manager_v1" => info.wp_color_manager = true,
            "zwlr_layer_shell_v1" => info.wlr_layer_shell = true,
            "zwp_keyboard_shortcuts_inhibit_manager_v1" => {
                info.keyboard_shortcuts_inhibit = true;
            }
            "ext_data_control_manager_v1" => info.ext_data_control = true,
            "zwlr_data_control_manager_v1" => info.wlr_data_control = true,
            "zxdg_output_manager_v1" => info.xdg_output = true,
            _ => {}
        }
    }
    Some(info)
}

/// Pure compositor detection helper (env + socket flags -> kind + source).
#[allow(clippy::too_many_arguments)]
pub fn detect_compositor_from(
    has_niri_sock: bool,
    has_hypr_sock: bool,
    has_sway_sock: bool,
    has_kwin_dbus: bool,
    kde_full_session: Option<&str>,
    xdg_current_desktop: Option<&str>,
    xdg_session_desktop: Option<&str>,
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
) -> (CompositorKind, String) {
    if wayland_display.is_none_or(str::is_empty) && x11_display.is_some_and(|v| !v.is_empty()) {
        let label = xdg_current_desktop
            .filter(|v| !v.is_empty())
            .or_else(|| xdg_session_desktop.filter(|v| !v.is_empty()))
            .unwrap_or("X11");
        return (CompositorKind::X11(label.into()), "$DISPLAY".into());
    }
    if has_niri_sock {
        return (CompositorKind::Niri, "$NIRI_SOCKET".into());
    }
    if has_hypr_sock {
        return (
            CompositorKind::Hyprland,
            "$HYPRLAND_INSTANCE_SIGNATURE".into(),
        );
    }
    if has_sway_sock {
        return (CompositorKind::Sway, "$SWAYSOCK".into());
    }
    let contains_kde = |s: &str| {
        let lower = s.to_ascii_lowercase();
        lower.contains("kde") || lower.contains("plasma") || lower.contains("kwin")
    };
    if kde_full_session.is_some_and(|v| !v.is_empty()) {
        return (CompositorKind::KWin, "$KDE_FULL_SESSION".into());
    }
    if let Some(cur) = xdg_current_desktop.filter(|v| !v.is_empty()) {
        let lower = cur.to_ascii_lowercase();
        if lower.contains("niri") {
            return (CompositorKind::Niri, "$XDG_CURRENT_DESKTOP".into());
        }
        if lower.contains("hyprland") {
            return (CompositorKind::Hyprland, "$XDG_CURRENT_DESKTOP".into());
        }
        if lower.contains("sway") {
            return (CompositorKind::Sway, "$XDG_CURRENT_DESKTOP".into());
        }
        if contains_kde(cur) {
            return (CompositorKind::KWin, "$XDG_CURRENT_DESKTOP".into());
        }
        if lower.contains("gnome") || lower.contains("ubuntu") {
            return (CompositorKind::Gnome, "$XDG_CURRENT_DESKTOP".into());
        }
    }
    if let Some(sess) = xdg_session_desktop.filter(|v| !v.is_empty()) {
        let lower = sess.to_ascii_lowercase();
        if lower.contains("niri") {
            return (CompositorKind::Niri, "$XDG_SESSION_DESKTOP".into());
        }
        if lower.contains("hyprland") {
            return (CompositorKind::Hyprland, "$XDG_SESSION_DESKTOP".into());
        }
        if lower.contains("sway") {
            return (CompositorKind::Sway, "$XDG_SESSION_DESKTOP".into());
        }
        if contains_kde(sess) {
            return (CompositorKind::KWin, "$XDG_SESSION_DESKTOP".into());
        }
        if lower.contains("gnome") || lower.contains("ubuntu") {
            return (CompositorKind::Gnome, "$XDG_SESSION_DESKTOP".into());
        }
    }
    if has_kwin_dbus {
        return (CompositorKind::KWin, "org.kde.KWin (D-Bus)".into());
    }
    let label = xdg_current_desktop
        .filter(|v| !v.is_empty())
        .or_else(|| xdg_session_desktop.filter(|v| !v.is_empty()));
    if wayland_display.is_some_and(|v| !v.is_empty()) {
        let name = label.unwrap_or("Wayland compositor").to_string();
        let src = if xdg_current_desktop.is_some_and(|v| !v.is_empty()) {
            "$XDG_CURRENT_DESKTOP"
        } else if xdg_session_desktop.is_some_and(|v| !v.is_empty()) {
            "$XDG_SESSION_DESKTOP"
        } else {
            "$WAYLAND_DISPLAY"
        };
        return (CompositorKind::OtherWayland(name), src.into());
    }
    (CompositorKind::Unknown, "none".into())
}

/// Detect the active Linux compositor/WM and report how it was identified.
pub fn detect_compositor() -> (CompositorKind, String) {
    let niri_sock = std::env::var_os("NIRI_SOCKET")
        .filter(|v| !v.is_empty())
        .is_some_and(|p| Path::new(&p).exists());
    let hypr_sock = hyprland_socket_path().is_some();
    let sway_sock = std::env::var_os("SWAYSOCK")
        .filter(|v| !v.is_empty())
        .is_some_and(|p| Path::new(&p).exists());
    let kde_full = std::env::var("KDE_FULL_SESSION").ok();
    let xdg_cur = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let xdg_sess = std::env::var("XDG_SESSION_DESKTOP").ok();
    let wayland = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(crate::wayland::socket_session_id);
    let x11 = std::env::var("DISPLAY").ok();

    let (kind, source) = detect_compositor_from(
        niri_sock,
        hypr_sock,
        sway_sock,
        false,
        kde_full.as_deref(),
        xdg_cur.as_deref(),
        xdg_sess.as_deref(),
        wayland.as_deref(),
        x11.as_deref(),
    );
    if matches!(
        kind,
        CompositorKind::OtherWayland(_) | CompositorKind::Unknown
    ) && kwin_dbus_present()
    {
        return (CompositorKind::KWin, "org.kde.KWin (D-Bus)".into());
    }
    if source == "$WAYLAND_DISPLAY" && crate::wayland::socket_session_id().is_some() {
        return (kind, "$WAYLAND_SOCKET".into());
    }
    (kind, source)
}

pub fn is_kwin() -> bool {
    matches!(detect_compositor().0, CompositorKind::KWin)
}

fn kwin_dbus_present() -> bool {
    futures_lite::future::block_on(futures_lite::future::or(
        async {
            let Ok(conn) = zbus::Connection::session().await else {
                return false;
            };
            let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
                return false;
            };
            let Ok(name) = zbus::names::BusName::try_from("org.kde.KWin") else {
                return false;
            };
            dbus.name_has_owner(name).await.unwrap_or(false)
        },
        async {
            async_io_sleep_ms(50).await;
            false
        },
    ))
}

async fn async_io_sleep_ms(ms: u64) {
    let (tx, rx) = async_channel::bounded::<()>(1);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        let _ = tx.try_send(());
    });
    let _ = rx.recv().await;
}

// ---------------------------------------------------------------------------
// Cursor position (Hyprland, KWin & GNOME Shell extension)
// ---------------------------------------------------------------------------

/// Query global physical cursor position on compositors that expose it
/// (Hyprland `j/cursorpos`, KWin scripting bridge, GNOME Shell extension).
pub fn cursor_position() -> Option<(i32, i32)> {
    cursor_position_reusing_monitors(None)
}

/// Cursor position reusing monitors already enumerated by the caller, avoiding
/// a second Wayland connection and roundtrips on KWin/GNOME hotkey paths.
pub(crate) fn cursor_position_for_monitors(monitors: &[MonitorInfo]) -> Option<(i32, i32)> {
    cursor_position_reusing_monitors(Some(monitors))
}

fn cursor_position_reusing_monitors(monitors: Option<&[MonitorInfo]>) -> Option<(i32, i32)> {
    let (x, y) = if let Some(sock) = hyprland_socket_path() {
        parse_hyprland_cursor(&hyprland_request(&sock, "j/cursorpos")?)?
    } else if is_kwin() {
        kwin_query_state()?.cursor_logical?
    } else if crate::gnome_extension::is_gnome_session() {
        crate::gnome_extension::cursor_position_from_extension()?
    } else {
        return None;
    };
    let enumerated;
    let monitors = match monitors {
        Some(list) => list,
        None => {
            enumerated = crate::display::monitors();
            &enumerated
        }
    };
    crate::display::logical_to_physical(monitors, x, y)
}

fn parse_hyprland_cursor(json: &str) -> Option<(f64, f64)> {
    let cursor: Value = serde_json::from_str(json).ok()?;
    Some((cursor.get("x")?.as_f64()?, cursor.get("y")?.as_f64()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_desktop_labels_do_not_enable_wayland_paths() {
        for desktop in ["GNOME", "KDE"] {
            let (kind, _) = detect_compositor_from(
                false,
                false,
                false,
                true,
                None,
                Some(desktop),
                None,
                None,
                Some(":1"),
            );
            assert_eq!(kind, CompositorKind::X11(desktop.into()));
        }
    }

    #[test]
    fn detects_all_four_target_wms_and_fallbacks() {
        assert_eq!(
            detect_compositor_from(
                true,
                false,
                false,
                false,
                None,
                None,
                None,
                Some("wayland-1"),
                None
            ),
            (CompositorKind::Niri, "$NIRI_SOCKET".into())
        );
        assert_eq!(
            detect_compositor_from(
                false,
                true,
                false,
                false,
                None,
                None,
                None,
                Some("wayland-1"),
                None
            ),
            (
                CompositorKind::Hyprland,
                "$HYPRLAND_INSTANCE_SIGNATURE".into()
            )
        );
        assert_eq!(
            detect_compositor_from(
                false,
                false,
                true,
                false,
                None,
                None,
                None,
                Some("wayland-1"),
                None
            ),
            (CompositorKind::Sway, "$SWAYSOCK".into())
        );
        assert_eq!(
            detect_compositor_from(
                false,
                false,
                false,
                true,
                None,
                None,
                None,
                Some("wayland-0"),
                None
            ),
            (CompositorKind::KWin, "org.kde.KWin (D-Bus)".into())
        );
        assert_eq!(
            detect_compositor_from(
                false,
                false,
                false,
                false,
                Some("true"),
                Some("KDE"),
                None,
                Some("wayland-0"),
                None
            ),
            (CompositorKind::KWin, "$KDE_FULL_SESSION".into())
        );
        assert_eq!(
            detect_compositor_from(
                false,
                false,
                false,
                false,
                None,
                Some("GNOME"),
                None,
                Some("wayland-0"),
                None
            ),
            (CompositorKind::Gnome, "$XDG_CURRENT_DESKTOP".into())
        );
    }
}
