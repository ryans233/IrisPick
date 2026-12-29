//! Linux compositor/window-manager detection, per-WM runtime enhancements
//! (Niri, Hyprland, Sway, KWin), Wayland global probing, and diagnostics.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use iris_config::{CapabilityItem, CapabilityState, SystemDiagnostics};
use iris_core::frame::MonitorInfo;
use iris_core::geometry::RectI;
use serde_json::Value;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};

pub const PIN_APP_ID: &str = "io.github.irispick.IrisPick.pin";

static PIN_IDS_SEEN: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
static RULES_APPLIED: OnceLock<()> = OnceLock::new();
static KWIN_SCRIPT_SEQ: AtomicU64 = AtomicU64::new(1);

fn seen_pin_ids() -> &'static Mutex<HashSet<u64>> {
    PIN_IDS_SEEN.get_or_init(|| Mutex::new(HashSet::new()))
}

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

struct GlobalsState;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for GlobalsState {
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

/// Query advertised Wayland globals in a single roundtrip.
pub fn probe_wayland_globals() -> Option<WaylandGlobals> {
    let conn = Connection::connect_to_env().ok()?;
    let (globals, _queue) = registry_queue_init::<GlobalsState>(&conn).ok()?;
    let mut info = WaylandGlobals::default();
    globals.contents().with_list(|list| {
        for g in list {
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
    });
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
    if x11_display.is_some_and(|v| !v.is_empty()) {
        return (
            CompositorKind::X11(label.unwrap_or("X11").to_string()),
            "$DISPLAY".into(),
        );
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
    let wayland = std::env::var("WAYLAND_DISPLAY").ok();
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
// Socket helpers
// ---------------------------------------------------------------------------

fn connect_ipc(path: &Path) -> Option<UnixStream> {
    let stream = UnixStream::connect(path).ok()?;
    let timeout = Some(Duration::from_millis(150));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    Some(stream)
}

pub(crate) fn niri_socket_path() -> Option<PathBuf> {
    std::env::var_os("NIRI_SOCKET")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

pub(crate) fn hyprland_socket_path() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty())?;
    let sig = sig.to_string_lossy();
    let mut candidates = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        candidates.push(
            PathBuf::from(runtime)
                .join("hypr")
                .join(sig.as_ref())
                .join(".socket.sock"),
        );
    }
    candidates.push(
        PathBuf::from("/tmp/hypr")
            .join(sig.as_ref())
            .join(".socket.sock"),
    );
    candidates.into_iter().find(|p| p.exists())
}

pub(crate) fn sway_socket_path() -> Option<PathBuf> {
    std::env::var_os("SWAYSOCK")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

fn niri_request(socket: &Path, request: &str) -> Option<String> {
    let mut stream = connect_ipc(socket)?;
    stream.write_all(request.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    Some(line)
}

fn hyprland_request(socket: &Path, request: &str) -> Option<String> {
    let mut stream = connect_ipc(socket)?;
    stream.write_all(request.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut body = String::new();
    stream.read_to_string(&mut body).ok()?;
    Some(body)
}

fn sway_ipc_request(socket: &Path, msg_type: u32, payload: &[u8]) -> Option<String> {
    const MAGIC: &[u8; 6] = b"i3-ipc";
    let mut stream = connect_ipc(socket)?;
    let mut header = [0u8; 14];
    header[..6].copy_from_slice(MAGIC);
    header[6..10].copy_from_slice(&(payload.len() as u32).to_ne_bytes());
    header[10..14].copy_from_slice(&msg_type.to_ne_bytes());
    stream.write_all(&header).ok()?;
    if !payload.is_empty() {
        stream.write_all(payload).ok()?;
    }
    stream.flush().ok()?;
    stream.read_exact(&mut header).ok()?;
    if &header[..6] != MAGIC {
        return None;
    }
    let len = u32::from_ne_bytes([header[6], header[7], header[8], header[9]]) as usize;
    if len == 0 || len > 16 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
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
    if let Some(sock) = hyprland_socket_path()
        && let Some(pos) = hyprland_cursor_physical(&sock)
    {
        return Some(pos);
    }
    if is_kwin()
        && let Some(snap) = kwin_query_state()
        && let Some((cx, cy)) = snap.cursor_logical
    {
        return Some(scale_cursor_with_optional_monitors(monitors, cx, cy));
    }
    if crate::gnome_extension::is_gnome_session()
        && let Some((cx, cy)) = crate::gnome_extension::cursor_position_from_extension()
    {
        return Some(scale_cursor_with_optional_monitors(monitors, cx, cy));
    }
    None
}

fn scale_cursor_with_optional_monitors(
    monitors: Option<&[MonitorInfo]>,
    cx: f64,
    cy: f64,
) -> (i32, i32) {
    match monitors {
        Some(monitors) => scale_logical_cursor(monitors, cx, cy),
        None => scale_logical_cursor(&crate::display::monitors(), cx, cy),
    }
}

fn hyprland_cursor_physical(socket: &Path) -> Option<(i32, i32)> {
    let cursor_json = hyprland_request(socket, "j/cursorpos")?;
    let monitors_json = hyprland_request(socket, "j/monitors")?;
    parse_hyprland_cursor_physical(&cursor_json, &monitors_json)
}

fn parse_hyprland_cursor_physical(cursor_json: &str, monitors_json: &str) -> Option<(i32, i32)> {
    let cursor: Value = serde_json::from_str(cursor_json).ok()?;
    let cx = cursor.get("x").and_then(Value::as_f64)?;
    let cy = cursor.get("y").and_then(Value::as_f64)?;
    let monitors: Value = serde_json::from_str(monitors_json).ok()?;
    for mon in monitors.as_array()? {
        let scale = mon
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0);
        let mx = mon.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let my = mon.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let pw = mon.get("width").and_then(Value::as_f64).unwrap_or(0.0);
        let ph = mon.get("height").and_then(Value::as_f64).unwrap_or(0.0);
        let lw = pw / scale;
        let lh = ph / scale;
        if cx >= mx && cx < mx + lw && cy >= my && cy < my + lh {
            let phys_x = (mx * scale).round() + ((cx - mx) * scale).round();
            let phys_y = (my * scale).round() + ((cy - my) * scale).round();
            return Some((phys_x as i32, phys_y as i32));
        }
    }
    Some((cx.round() as i32, cy.round() as i32))
}

fn scale_logical_cursor(monitors: &[MonitorInfo], cx: f64, cy: f64) -> (i32, i32) {
    for mon in monitors {
        let s = f64::from(mon.scale.max(0.5));
        let lx = f64::from(mon.bounds_phys.x) / s;
        let ly = f64::from(mon.bounds_phys.y) / s;
        let lw = f64::from(mon.bounds_phys.w) / s;
        let lh = f64::from(mon.bounds_phys.h) / s;
        if cx >= lx && cx < lx + lw && cy >= ly && cy < ly + lh {
            return (
                mon.bounds_phys.x + ((cx - lx) * s).round() as i32,
                mon.bounds_phys.y + ((cy - ly) * s).round() as i32,
            );
        }
    }
    (cx.round() as i32, cy.round() as i32)
}

fn scale_kwin_rect_with_scale(
    monitors: &[MonitorInfo],
    lx: f64,
    ly: f64,
    lw: f64,
    lh: f64,
) -> Option<(RectI, f64)> {
    let center_x = lx + lw * 0.5;
    let center_y = ly + lh * 0.5;
    let (scale, bounds) = monitors
        .iter()
        .find_map(|mon| {
            let s = f64::from(mon.scale.max(0.5));
            let ml_x = f64::from(mon.bounds_phys.x) / s;
            let ml_y = f64::from(mon.bounds_phys.y) / s;
            let ml_w = f64::from(mon.bounds_phys.w) / s;
            let ml_h = f64::from(mon.bounds_phys.h) / s;
            (center_x >= ml_x
                && center_x < ml_x + ml_w
                && center_y >= ml_y
                && center_y < ml_y + ml_h)
                .then_some((s, mon.bounds_phys))
        })
        .unwrap_or_else(|| {
            (
                1.0,
                RectI::new(i32::MIN / 4, i32::MIN / 4, i32::MAX / 2, i32::MAX / 2),
            )
        });
    let rect = RectI::new(
        (lx * scale).round() as i32,
        (ly * scale).round() as i32,
        (lw * scale).round() as i32,
        (lh * scale).round() as i32,
    )
    .intersect(&bounds);
    (!rect.is_empty()).then_some((rect, scale))
}

#[cfg(test)]
fn scale_kwin_rect(monitors: &[MonitorInfo], lx: f64, ly: f64, lw: f64, lh: f64) -> Option<RectI> {
    scale_kwin_rect_with_scale(monitors, lx, ly, lw, lh).map(|(rect, _)| rect)
}

// ---------------------------------------------------------------------------
// Dynamic pin window rules & placement (Niri / Hyprland / Sway / KWin)
// ---------------------------------------------------------------------------

/// Apply one-time session rules where supported (Hyprland / Sway).
pub fn ensure_session_pin_rules() {
    RULES_APPLIED.get_or_init(|| {
        if let Some(sock) = hyprland_socket_path() {
            let rules = [
                "keyword windowrulev2 float,class:^(io\\.github\\.irispick\\.IrisPick\\.pin)$",
                "keyword windowrulev2 pin,class:^(io\\.github\\.irispick\\.IrisPick\\.pin)$",
                "keyword windowrulev2 noborder,class:^(io\\.github\\.irispick\\.IrisPick\\.pin)$",
                "keyword windowrulev2 noanim,class:^(io\\.github\\.irispick\\.IrisPick(\\.pin)?)$",
            ];
            for rule in rules {
                let _ = hyprland_request(&sock, rule);
            }
            log::debug!("applied Hyprland dynamic window rules for IrisPick");
        } else if let Some(sock) = sway_socket_path() {
            let cmd = r#"for_window [app_id="io.github.irispick.IrisPick.pin"] floating enable, sticky enable, border none"#;
            let _ = sway_ipc_request(&sock, 0, cmd.as_bytes());
            log::debug!("applied Sway dynamic for_window rule for IrisPick pins");
        }
    });
}

/// Asynchronously auto-float, pin, and position a newly mapped pin window
/// using the active compositor's native IPC.
pub fn spawn_pin_placement(target_phys: Option<(f64, f64)>) {
    let _ = std::thread::Builder::new()
        .name("iris-pin-place".into())
        .spawn(move || {
            if let Some(sock) = niri_socket_path() {
                place_niri_pin(&sock, target_phys);
            } else if let Some(sock) = hyprland_socket_path() {
                place_hyprland_pin(&sock, target_phys);
            } else if let Some(sock) = sway_socket_path() {
                place_sway_pin(&sock, target_phys);
            } else if is_kwin() {
                place_kwin_pin(target_phys);
            } else if crate::gnome_extension::is_gnome_session() {
                place_gnome_pin(target_phys);
            }
        });
}

fn niri_floating_target_from_physical(
    outputs_json: &str,
    phys_x: f64,
    phys_y: f64,
) -> Option<(String, f64, f64)> {
    let val: Value = serde_json::from_str(outputs_json).ok()?;
    let outputs = val.get("Ok")?.get("Outputs")?.as_object()?;
    for (name, output) in outputs {
        let Some(logical) = output.get("logical") else {
            continue;
        };
        let lx = logical.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let ly = logical.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let lw = logical.get("width").and_then(Value::as_f64).unwrap_or(0.0);
        let lh = logical.get("height").and_then(Value::as_f64).unwrap_or(0.0);
        let scale = logical
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0);
        let px0 = lx * scale;
        let py0 = ly * scale;
        let pw = lw * scale;
        let ph = lh * scale;
        if phys_x >= px0 && phys_x < px0 + pw && phys_y >= py0 && phys_y < py0 + ph {
            return Some((name.clone(), (phys_x - px0) / scale, (phys_y - py0) / scale));
        }
    }
    None
}

fn place_niri_pin(socket: &Path, target_phys: Option<(f64, f64)>) {
    let self_pid = u64::from(std::process::id());
    for _ in 0..30 {
        if let Some(windows_json) = niri_request(socket, "\"Windows\"\n")
            && let Ok(val) = serde_json::from_str::<Value>(&windows_json)
            && let Some(windows) = val
                .get("Ok")
                .and_then(|ok| ok.get("Windows"))
                .and_then(Value::as_array)
        {
            let mut found = None;
            for win in windows {
                let Some(id) = win.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                let pid = win.get("pid").and_then(Value::as_u64);
                let app_id = win.get("app_id").and_then(Value::as_str);
                if pid == Some(self_pid) && app_id == Some(PIN_APP_ID) {
                    let mut seen = seen_pin_ids()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if seen.insert(id) {
                        found = Some(id);
                        break;
                    }
                }
            }
            if let Some(id) = found {
                let float_req =
                    format!("{{\"Action\":{{\"MoveWindowToFloating\":{{\"id\":{id}}}}}}}\n");
                let _ = niri_request(socket, &float_req);
                if let Some((px, py)) = target_phys
                    && let Some(outputs_json) = niri_request(socket, "\"Outputs\"\n")
                    && let Some((output, local_x, local_y)) =
                        niri_floating_target_from_physical(&outputs_json, px, py)
                {
                    let move_mon = serde_json::json!({
                        "Action": {
                            "MoveWindowToMonitor": {
                                "id": id,
                                "output": output,
                            }
                        }
                    });
                    let _ = niri_request(socket, &format!("{move_mon}\n"));
                    let move_pos = serde_json::json!({
                        "Action": {
                            "MoveFloatingWindow": {
                                "id": id,
                                "x": { "SetFixed": local_x },
                                "y": { "SetFixed": local_y },
                            }
                        }
                    });
                    let _ = niri_request(socket, &format!("{move_pos}\n"));
                }
                log::debug!("niri: placed pin window id={id}");
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn place_hyprland_pin(socket: &Path, target_phys: Option<(f64, f64)>) {
    ensure_session_pin_rules();
    let self_pid = u64::from(std::process::id());
    for _ in 0..30 {
        if let Some(clients_json) = hyprland_request(socket, "j/clients")
            && let Ok(val) = serde_json::from_str::<Value>(&clients_json)
            && let Some(clients) = val.as_array()
        {
            let mut found = None;
            for client in clients {
                let pid = client.get("pid").and_then(Value::as_u64);
                let class = client.get("class").and_then(Value::as_str);
                let Some(addr_str) = client.get("address").and_then(Value::as_str) else {
                    continue;
                };
                let Ok(addr) = u64::from_str_radix(addr_str.trim_start_matches("0x"), 16) else {
                    continue;
                };
                if pid == Some(self_pid) && class == Some(PIN_APP_ID) {
                    let mut seen = seen_pin_ids()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if seen.insert(addr) {
                        found = Some(addr_str.to_string());
                        break;
                    }
                }
            }
            if let Some(addr) = found {
                let _ = hyprland_request(socket, &format!("dispatch setfloating address:{addr}"));
                let _ = hyprland_request(socket, &format!("dispatch pin address:{addr}"));
                if let Some((px, py)) = target_phys
                    && let Some(monitors_json) = hyprland_request(socket, "j/monitors")
                    && let Some((lx, ly)) = hyprland_logical_from_physical(&monitors_json, px, py)
                {
                    let _ = hyprland_request(
                        socket,
                        &format!("dispatch movewindowpixel exact {lx} {ly},address:{addr}"),
                    );
                }
                log::debug!("hyprland: placed pin window {addr}");
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn hyprland_logical_from_physical(monitors_json: &str, px: f64, py: f64) -> Option<(i32, i32)> {
    let monitors: Value = serde_json::from_str(monitors_json).ok()?;
    for mon in monitors.as_array()? {
        let scale = mon
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0);
        let mx = mon.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let my = mon.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let pw = mon.get("width").and_then(Value::as_f64).unwrap_or(0.0);
        let ph = mon.get("height").and_then(Value::as_f64).unwrap_or(0.0);
        let px0 = mx * scale;
        let py0 = my * scale;
        if px >= px0 && px < px0 + pw && py >= py0 && py < py0 + ph {
            return Some((
                (mx + (px - px0) / scale).round() as i32,
                (my + (py - py0) / scale).round() as i32,
            ));
        }
    }
    Some((px.round() as i32, py.round() as i32))
}

fn find_sway_pin_id(node: &Value, self_pid: u64) -> Option<u64> {
    if node.get("pid").and_then(Value::as_u64) == Some(self_pid)
        && node.get("app_id").and_then(Value::as_str) == Some(PIN_APP_ID)
        && let Some(id) = node.get("id").and_then(Value::as_u64)
    {
        let mut seen = seen_pin_ids()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if seen.insert(id) {
            return Some(id);
        }
    }
    for key in ["floating_nodes", "nodes"] {
        if let Some(children) = node.get(key).and_then(Value::as_array) {
            for child in children {
                if let Some(id) = find_sway_pin_id(child, self_pid) {
                    return Some(id);
                }
            }
        }
    }
    None
}

fn sway_logical_from_physical(outputs_json: &str, px: f64, py: f64) -> Option<(i32, i32)> {
    let outputs: Value = serde_json::from_str(outputs_json).ok()?;
    for out in outputs.as_array()? {
        if out.get("active").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let Some(rect) = out.get("rect") else {
            continue;
        };
        let lx = rect.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let ly = rect.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let lw = rect.get("width").and_then(Value::as_f64).unwrap_or(0.0);
        let lh = rect.get("height").and_then(Value::as_f64).unwrap_or(0.0);
        let scale = out
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0);
        let px0 = (lx * scale).round();
        let py0 = (ly * scale).round();
        let pw = (lw * scale).round();
        let ph = (lh * scale).round();
        if px >= px0 && px < px0 + pw && py >= py0 && py < py0 + ph {
            return Some((
                (lx + (px - px0) / scale).round() as i32,
                (ly + (py - py0) / scale).round() as i32,
            ));
        }
    }
    None
}

fn place_sway_pin(socket: &Path, target_phys: Option<(f64, f64)>) {
    ensure_session_pin_rules();
    let self_pid = u64::from(std::process::id());
    for _ in 0..30 {
        if let Some(tree_json) = sway_ipc_request(socket, 4, &[])
            && let Ok(tree) = serde_json::from_str::<Value>(&tree_json)
            && let Some(id) = find_sway_pin_id(&tree, self_pid)
        {
            let mut cmd = format!("[con_id={id}] floating enable, sticky enable, border none");
            if let Some((px, py)) = target_phys {
                let (lx, ly) = sway_ipc_request(socket, 3, &[])
                    .and_then(|outputs| sway_logical_from_physical(&outputs, px, py))
                    .unwrap_or((px.round() as i32, py.round() as i32));
                cmd.push_str(&format!(", move position {lx} px {ly} px"));
            }
            let _ = sway_ipc_request(socket, 0, cmd.as_bytes());
            log::debug!("sway: placed pin con_id={id}");
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

// ---------------------------------------------------------------------------
// KWin (KDE Plasma) D-Bus scripting bridge
// ---------------------------------------------------------------------------

struct KWinBridge {
    tx: Mutex<Option<std::sync::mpsc::SyncSender<String>>>,
}

#[zbus::interface(name = "io.github.irispick.KWinBridge")]
impl KWinBridge {
    fn report(&self, payload: String) {
        if let Ok(mut guard) = self.tx.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(payload);
        }
    }
}

pub(crate) struct KWinSnapshot {
    pub cursor_logical: Option<(f64, f64)>,
    pub windows: Vec<KWinWindow>,
}

pub(crate) struct KWinWindow {
    pub id: u64,
    pub lx: f64,
    pub ly: f64,
    pub lw: f64,
    pub lh: f64,
    pub class: String,
    pub title: String,
    pub pid: u64,
}

fn run_kwin_script(script_body: &str, expect_reply: bool) -> Option<String> {
    let seq = KWIN_SCRIPT_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let plugin_name = format!("irispick_helper_{pid}_{seq}");
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let script_path = runtime_dir.join(format!("{plugin_name}.js"));

    let (tx, rx) = std::sync::mpsc::sync_channel::<String>(1);
    let script_path_str = script_path.to_string_lossy().to_string();

    futures_lite::future::block_on(async {
        let conn = zbus::connection::Builder::session()
            .ok()?
            .serve_at(
                "/IrisPickKWinHelper",
                KWinBridge {
                    tx: Mutex::new(Some(tx)),
                },
            )
            .ok()?
            .build()
            .await
            .ok()?;
        let bus_name = conn.unique_name()?.to_string();
        let js = script_body.replace("__IRISPICK_BUS__", &bus_name);
        std::fs::write(&script_path, js).ok()?;

        let scripting = zbus::Proxy::new(
            &conn,
            "org.kde.KWin",
            "/Scripting",
            "org.kde.kwin.Scripting",
        )
        .await
        .ok()?;
        let id: i32 = scripting
            .call(
                "loadScript",
                &(script_path_str.as_str(), plugin_name.as_str()),
            )
            .await
            .ok()?;
        if id < 0 {
            let _ = std::fs::remove_file(&script_path);
            return None;
        }
        let script_obj = format!("/Scripting/Script{id}");
        if let Ok(script_proxy) = zbus::Proxy::new(
            &conn,
            "org.kde.KWin",
            script_obj.as_str(),
            "org.kde.kwin.Script",
        )
        .await
        {
            let _: Result<(), _> = script_proxy.call("run", &()).await;
        }
        let out = if expect_reply {
            rx.recv_timeout(Duration::from_millis(200)).ok()
        } else {
            None
        };
        let _: Result<bool, _> = scripting
            .call("unloadScript", &(plugin_name.as_str(),))
            .await;
        let _ = std::fs::remove_file(&script_path);
        out
    })
}

pub(crate) fn kwin_query_state() -> Option<KWinSnapshot> {
    const JS: &str = r#"
(function() {
  var list = (typeof workspace.windowList === "function")
    ? workspace.windowList()
    : workspace.clientList();
  var out = [];
  for (var i = list.length - 1; i >= 0; --i) {
    var w = list[i];
    if (!w || w.minimized || w.hidden || w.deleted || w.desktopWindow) continue;
    if (!w.onAllDesktops) {
      if (Array.isArray(w.desktops) && w.desktops.length > 0 && workspace.currentDesktop) {
        if (w.desktops.indexOf(workspace.currentDesktop) === -1) continue;
      } else if (typeof w.desktop === "number" && w.desktop !== -1 && workspace.currentDesktop !== undefined && w.desktop !== workspace.currentDesktop) {
        continue;
      }
    }
    if (Array.isArray(w.activities) && w.activities.length > 0 && workspace.currentActivity) {
      if (w.activities.indexOf(workspace.currentActivity) === -1) continue;
    }
    var g = w.frameGeometry;
    if (!g || g.width <= 1 || g.height <= 1) continue;
    out.push({
      id: i + 1,
      x: g.x, y: g.y, w: g.width, h: g.height,
      class: String(w.resourceClass || ""),
      title: String(w.caption || ""),
      pid: Number(w.pid || 0)
    });
  }
  var c = workspace.cursorPos;
  callDBus(
    "__IRISPICK_BUS__",
    "/IrisPickKWinHelper",
    "io.github.irispick.KWinBridge",
    "report",
    JSON.stringify({ cursor: c ? [c.x, c.y] : null, windows: out })
  );
})();
"#;
    let payload = run_kwin_script(JS, true)?;
    parse_kwin_snapshot(&payload)
}

pub(crate) fn parse_kwin_snapshot(json: &str) -> Option<KWinSnapshot> {
    let val: Value = serde_json::from_str(json).ok()?;
    let cursor_logical = val
        .get("cursor")
        .and_then(Value::as_array)
        .filter(|arr| arr.len() >= 2)
        .and_then(|arr| Some((arr[0].as_f64()?, arr[1].as_f64()?)));
    let mut windows = Vec::new();
    if let Some(arr) = val.get("windows").and_then(Value::as_array) {
        for item in arr {
            let (Some(lx), Some(ly), Some(lw), Some(lh)) = (
                item.get("x").and_then(Value::as_f64),
                item.get("y").and_then(Value::as_f64),
                item.get("w").and_then(Value::as_f64),
                item.get("h").and_then(Value::as_f64),
            ) else {
                continue;
            };
            windows.push(KWinWindow {
                id: item.get("id").and_then(Value::as_u64).unwrap_or(0),
                lx,
                ly,
                lw,
                lh,
                class: item
                    .get("class")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                title: item
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                pid: item.get("pid").and_then(Value::as_u64).unwrap_or(0),
            });
        }
    }
    Some(KWinSnapshot {
        cursor_logical,
        windows,
    })
}

pub(crate) fn kwin_window_entries(excluded: &[isize]) -> Vec<crate::ui_detect::WindowEntry> {
    let Some(snap) = kwin_query_state() else {
        return Vec::new();
    };
    let monitors = crate::display::monitors();
    snap.windows
        .into_iter()
        .filter_map(|w| {
            if excluded.contains(&(w.id as isize))
                || crate::ui_detect::is_self_window(&w.class, &w.title)
            {
                return None;
            }
            let (rect, scale) = scale_kwin_rect_with_scale(&monitors, w.lx, w.ly, w.lw, w.lh)?;
            Some(crate::ui_detect::WindowEntry {
                id: w.id,
                rect,
                client_rect: rect,
                scale,
                pid: w.pid as u32,
                process: if w.pid > 0 {
                    format!("pid:{}", w.pid)
                } else {
                    w.class.clone()
                },
                class: w.class,
                title: w.title,
            })
        })
        .collect()
}

fn place_kwin_pin(target_phys: Option<(f64, f64)>) {
    let self_pid = std::process::id();
    let pos_js = if let Some((px, py)) = target_phys {
        let monitors = crate::display::monitors();
        let (lx, ly) = monitors
            .iter()
            .find_map(|mon| {
                let s = f64::from(mon.scale.max(0.5));
                let x0 = f64::from(mon.bounds_phys.x);
                let y0 = f64::from(mon.bounds_phys.y);
                let x1 = x0 + f64::from(mon.bounds_phys.w);
                let y1 = y0 + f64::from(mon.bounds_phys.h);
                (px >= x0 && px < x1 && py >= y0 && py < y1).then_some((px / s, py / s))
            })
            .unwrap_or((px, py));
        format!(
            "w.frameGeometry = Object.assign({{}}, w.frameGeometry, {{ x: {}, y: {} }});",
            lx.round() as i32,
            ly.round() as i32
        )
    } else {
        String::new()
    };
    let js = format!(
        r#"
(function() {{
  var list = (typeof workspace.windowList === "function")
    ? workspace.windowList()
    : workspace.clientList();
  for (var i = 0; i < list.length; ++i) {{
    var w = list[i];
    if (!w) continue;
    var cls = String(w.resourceClass || "").toLowerCase();
    if (Number(w.pid || 0) === {self_pid} && cls.indexOf("irispick.pin") !== -1) {{
      w.keepAbove = true;
      w.skipTaskbar = true;
      w.noBorder = true;
      {pos_js}
    }}
  }}
}})();
"#
    );
    let _ = run_kwin_script(&js, false);
}

fn gnome_logical_from_physical(px: f64, py: f64) -> (i32, i32) {
    for mon in crate::display::monitors() {
        let scale = f64::from(mon.scale.max(0.5));
        let x0 = f64::from(mon.bounds_phys.x);
        let y0 = f64::from(mon.bounds_phys.y);
        let x1 = x0 + f64::from(mon.bounds_phys.w);
        let y1 = y0 + f64::from(mon.bounds_phys.h);
        if px >= x0 && px < x1 && py >= y0 && py < y1 {
            return ((px / scale).round() as i32, (py / scale).round() as i32);
        }
    }
    (px.round() as i32, py.round() as i32)
}

fn place_gnome_pin(target_phys: Option<(f64, f64)>) {
    let self_pid = u64::from(std::process::id());
    for _ in 0..30 {
        let Some(pins) = crate::gnome_extension::pin_windows_from_extension() else {
            return;
        };
        let mut found = None;
        for (id, pid) in pins {
            if pid != 0 && pid != self_pid {
                continue;
            }
            let mut seen = seen_pin_ids()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if seen.insert(id) {
                found = Some(id);
                break;
            }
        }
        if let Some(id) = found {
            if let Some((px, py)) = target_phys {
                let (lx, ly) = gnome_logical_from_physical(px, py);
                if crate::gnome_extension::move_pin_from_extension(id, lx, ly) {
                    log::debug!("gnome: placed pin window id={id} at logical ({lx},{ly})");
                }
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

// ---------------------------------------------------------------------------
// Diagnostics assembly
// ---------------------------------------------------------------------------

fn desktop_file_installed() -> bool {
    let rel = "applications/io.github.irispick.IrisPick.desktop";
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty())
        && PathBuf::from(data_home).join(rel).is_file()
    {
        return true;
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty())
        && PathBuf::from(home).join(".local/share").join(rel).is_file()
    {
        return true;
    }
    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        for dir in std::env::split_paths(&data_dirs) {
            if dir.join(rel).is_file() {
                return true;
            }
        }
    }
    Path::new("/usr/local/share").join(rel).is_file() || Path::new("/usr/share").join(rel).is_file()
}

/// Query whether the session bus exposes the GlobalShortcuts portal. This
/// checks the portal interface itself rather than assuming a compositor or
/// its desktop entry is enough.
fn global_shortcuts_portal_available() -> bool {
    crate::gnome_extension::block_on_timeout(Duration::from_millis(600), async {
        let conn = zbus::Connection::session().await.ok()?;
        let proxy = zbus::Proxy::new(
            &conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.GlobalShortcuts",
        )
        .await
        .ok()?;
        let version: u32 = proxy.get_property("version").await.ok()?;
        Some(version >= 1)
    })
    .flatten()
    .unwrap_or(false)
}

fn query_niri_version(socket: &Path) -> Option<String> {
    let line = niri_request(socket, "\"Version\"\n")?;
    let val: Value = serde_json::from_str(&line).ok()?;
    val.get("Ok")?
        .get("Version")?
        .as_str()
        .map(ToOwned::to_owned)
}

fn platform_label() -> String {
    let name = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let rest = line.strip_prefix("PRETTY_NAME=")?;
                Some(rest.trim().trim_matches('"').to_string())
            })
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Linux".to_string());
    format!("{name} ({})", std::env::consts::ARCH)
}

/// Collect live platform/session diagnostics for Settings and
/// `--diagnostics-probe`.
pub fn collect_diagnostics() -> SystemDiagnostics {
    let (kind, detection_source) = detect_compositor();
    let globals = probe_wayland_globals();
    let session_protocol = if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        "Wayland"
    } else if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
        "X11"
    } else {
        "Unknown"
    }
    .to_string();

    let mut compositor = kind.display_name();
    if matches!(kind, CompositorKind::Niri)
        && let Some(sock) = niri_socket_path()
        && let Some(ver) = query_niri_version(&sock)
    {
        compositor = format!("Niri ({ver})");
    }

    let mut capabilities = Vec::new();

    // 1. Screen capture
    let capture_item = if let Some(g) = &globals {
        if g.ext_image_copy_capture {
            CapabilityItem {
                name: iris_i18n::t("Screen capture").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("ext-image-copy-capture-v1").into(),
            }
        } else if g.wlr_screencopy_version > 0 {
            CapabilityItem {
                name: iris_i18n::t("Screen capture").into(),
                state: CapabilityState::Active,
                detail: format!(
                    "{} (v{})",
                    iris_i18n::t("wlr-screencopy-unstable-v1"),
                    g.wlr_screencopy_version
                ),
            }
        } else if matches!(kind, CompositorKind::KWin) {
            CapabilityItem {
                name: iris_i18n::t("Screen capture").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("org.kde.KWin.ScreenShot2 / xdg-desktop-portal").into(),
            }
        } else {
            CapabilityItem {
                name: iris_i18n::t("Screen capture").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("xdg-desktop-portal (ScreenCast / Screenshot)").into(),
            }
        }
    } else {
        CapabilityItem {
            name: iris_i18n::t("Screen capture").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        }
    };
    capabilities.push(capture_item);

    // 2. GPU zero-copy
    let zero_copy_item = match &globals {
        None => CapabilityItem {
            name: iris_i18n::t("GPU zero-copy").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        },
        Some(g)
            if g.linux_dmabuf
                && (g.ext_image_copy_capture || g.wlr_screencopy_version >= 3)
                && cfg!(feature = "wgpu-backend") =>
        {
            CapabilityItem {
                name: iris_i18n::t("GPU zero-copy").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("Vulkan DMA-BUF (zwp_linux_dmabuf_v1)").into(),
            }
        }
        Some(_) if cfg!(feature = "wgpu-backend") => CapabilityItem {
            name: iris_i18n::t("GPU zero-copy").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("CPU wl_shm / portal upload").into(),
        },
        Some(_) => CapabilityItem {
            name: iris_i18n::t("GPU zero-copy").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("built without wgpu-backend").into(),
        },
    };
    capabilities.push(zero_copy_item);

    // 3. HDR display metadata
    let hdr_item = match &globals {
        None => CapabilityItem {
            name: iris_i18n::t("HDR display metadata").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        },
        Some(g) if g.wp_color_manager => {
            let monitors = crate::display::monitors();
            let hdr_count = monitors
                .iter()
                .filter(|monitor| monitor.hdr.is_some())
                .count();
            if hdr_count > 0 {
                CapabilityItem {
                    name: iris_i18n::t("HDR display metadata").into(),
                    state: CapabilityState::Active,
                    detail: iris_i18n::tf(
                        "wp-color-management-v1 (ExtLinear+sRGB scRGB; PQ/HLG degrades to 8-bit sRGB); HDR metadata on {hdr} of {total} display(s)",
                        &[
                            ("hdr", &hdr_count.to_string()),
                            ("total", &monitors.len().to_string()),
                        ],
                    ),
                }
            } else {
                CapabilityItem {
                    name: iris_i18n::t("HDR display metadata").into(),
                    state: CapabilityState::Unavailable,
                    detail: iris_i18n::t(
                        "no HDR display detected (compositor advertises wp_color_manager_v1)",
                    )
                    .into(),
                }
            }
        }
        Some(_) => CapabilityItem {
            name: iris_i18n::t("HDR display metadata").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t(
                "compositor does not advertise wp_color_manager_v1 (HDR display metadata unavailable)",
            )
            .into(),
        },
    };
    capabilities.push(hdr_item);

    // 4. Active monitor & cursor
    let monitor_item = match kind {
        CompositorKind::Hyprland => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Hyprland j/cursorpos + j/monitors").into(),
        },
        CompositorKind::KWin => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("KWin Scripting workspace.cursorPos").into(),
        },
        CompositorKind::Niri => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("Niri FocusedOutput IPC (focused monitor only; no global cursor)")
                .into(),
        },
        CompositorKind::Sway => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("Sway GET_OUTPUTS IPC (focused monitor only; no global cursor)")
                .into(),
        },
        CompositorKind::Gnome => match crate::extension_status() {
            crate::GnomeExtensionStatus::Active => CapabilityItem {
                name: iris_i18n::t("Active monitor & cursor").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("GNOME Shell extension pointer position").into(),
            },
            _ => CapabilityItem {
                name: iris_i18n::t("Active monitor & cursor").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("primary wl_output (GNOME Shell extension inactive)").into(),
            },
        },
        _ => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("primary wl_output").into(),
        },
    };
    capabilities.push(monitor_item);

    // 5. Element auto-detection
    let element_item = match kind {
        CompositorKind::Niri => {
            let tiled_ok = niri_socket_path()
                .and_then(|sock| niri_request(&sock, "\"Windows\"\n"))
                .and_then(|json| crate::ui_detect::niri_tiled_positions_supported(&json));
            if tiled_ok == Some(false) {
                CapabilityItem {
                    name: iris_i18n::t("Element auto-detection").into(),
                    state: CapabilityState::Fallback,
                    detail: iris_i18n::t("Niri floating windows IPC (tiled view positions unavailable on this Niri release)").into(),
                }
            } else {
                CapabilityItem {
                    name: iris_i18n::t("Element auto-detection").into(),
                    state: CapabilityState::Active,
                    detail: iris_i18n::t("Niri scrolling-layout & floating windows IPC").into(),
                }
            }
        }
        CompositorKind::Hyprland => CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Hyprland j/clients + j/layers IPC").into(),
        },
        CompositorKind::Sway => CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Sway GET_TREE windows + split containers").into(),
        },
        CompositorKind::KWin => CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("KWin Scripting stacking order").into(),
        },
        CompositorKind::Gnome => match crate::extension_status() {
            crate::GnomeExtensionStatus::Active => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("GNOME Shell extension + AT-SPI").into(),
            },
            crate::GnomeExtensionStatus::Disabled => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("GNOME Shell extension installed but disabled").into(),
            },
            crate::GnomeExtensionStatus::Error(err) => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Unavailable,
                detail: iris_i18n::tf(
                    "GNOME Shell extension error: {err}",
                    &[("err", &err)],
                ),
            },
            crate::GnomeExtensionStatus::Missing => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Unavailable,
                detail: iris_i18n::t("GNOME Shell extension not installed; enable it in Settings → Advanced → Element Detection").into(),
            },
        },
        _ => CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("manual selection only").into(),
        },
    };
    capabilities.push(element_item);

    // 6. Pin auto-float & placement
    let pin_item = match kind {
        CompositorKind::Niri => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Niri MoveWindowToFloating + MoveFloatingWindow").into(),
        },
        CompositorKind::Hyprland => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Hyprland windowrulev2 + movewindowpixel").into(),
        },
        CompositorKind::Sway => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Sway for_window + move position").into(),
        },
        CompositorKind::KWin => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("KWin keepAbove / skipTaskbar / frameGeometry").into(),
        },
        CompositorKind::Gnome => match crate::extension_status() {
            crate::GnomeExtensionStatus::Active => CapabilityItem {
                name: iris_i18n::t("Pin auto-float & placement").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("GNOME Shell extension window placement").into(),
            },
            _ => CapabilityItem {
                name: iris_i18n::t("Pin auto-float & placement").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("compositor window rules required").into(),
            },
        },
        _ => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("compositor window rules required").into(),
        },
    };
    capabilities.push(pin_item);

    // 7. Overlay shortcut inhibition
    let inhibit_item = match &globals {
        None => CapabilityItem {
            name: iris_i18n::t("Overlay shortcut inhibition").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        },
        Some(g) if g.keyboard_shortcuts_inhibit => CapabilityItem {
            name: iris_i18n::t("Overlay shortcut inhibition").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("zwp_keyboard_shortcuts_inhibit_manager_v1").into(),
        },
        Some(_) => CapabilityItem {
            name: iris_i18n::t("Overlay shortcut inhibition").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("not advertised by compositor").into(),
        },
    };
    capabilities.push(inhibit_item);

    // 8. Persistent clipboard
    let clip_item = match &globals {
        Some(g) if g.ext_data_control => CapabilityItem {
            name: iris_i18n::t("Persistent clipboard").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("ext-data-control-v1 (wl-clipboard-rs)").into(),
        },
        Some(g) if g.wlr_data_control => CapabilityItem {
            name: iris_i18n::t("Persistent clipboard").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("wlr-data-control-unstable-v1 (wl-clipboard-rs)").into(),
        },
        _ => CapabilityItem {
            name: iris_i18n::t("Persistent clipboard").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("arboard seat clipboard").into(),
        },
    };
    capabilities.push(clip_item);

    // 9. Global shortcuts & IPC
    let portal_ok = global_shortcuts_portal_available();
    let desktop_ok = desktop_file_installed();
    let (shortcuts_state, shortcuts_detail) = match (portal_ok, desktop_ok) {
        (true, true) => (
            CapabilityState::Active,
            iris_i18n::t("GlobalShortcuts portal + Unix socket IPC"),
        ),
        (true, false) => (
            CapabilityState::Fallback,
            iris_i18n::t(
                "GlobalShortcuts portal available but desktop entry missing; Unix socket IPC only",
            ),
        ),
        (false, _) => (
            CapabilityState::Fallback,
            iris_i18n::t(
                "Unix socket IPC only (GlobalShortcuts portal unavailable; bind hotkeys in compositor)",
            ),
        ),
    };
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Global shortcuts & IPC").into(),
        state: shortcuts_state,
        detail: shortcuts_detail.into(),
    });

    SystemDiagnostics {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: platform_label(),
        session: session_protocol,
        compositor,
        detection_source,
        capabilities,
        system_action: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn maps_hyprland_cursor_and_niri_pin_coordinates() {
        let monitors = r#"[
            {"x":0,"y":0,"width":2560,"height":1440,"scale":1.0},
            {"x":2560,"y":0,"width":3840,"height":2160,"scale":2.0}
        ]"#;
        let cursor = r#"{"x":3060,"y":200}"#;
        assert_eq!(
            parse_hyprland_cursor_physical(cursor, monitors),
            Some((6120, 400))
        );

        let outputs = r#"{"Ok":{"Outputs":{
            "HDMI-A-1":{"logical":{"x":0,"y":0,"width":2560,"height":1440,"scale":1.0}},
            "DP-1":{"logical":{"x":2560,"y":0,"width":1920,"height":1080,"scale":2.0}}
        }}}"#;
        assert_eq!(
            niri_floating_target_from_physical(outputs, 5320.0, 200.0),
            Some(("DP-1".into(), 100.0, 100.0))
        );
    }

    #[test]
    fn parses_kwin_snapshot_and_scales_rect() {
        let json = r#"{"cursor":[100.5,200.0],"windows":[{"id":1,"x":10,"y":20,"w":800,"h":600,"class":"org.kde.konsole","title":"Konsole","pid":42}]}"#;
        let snap = parse_kwin_snapshot(json).unwrap();
        assert_eq!(snap.cursor_logical, Some((100.5, 200.0)));
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(snap.windows[0].class, "org.kde.konsole");

        let monitors = vec![MonitorInfo {
            id: 0,
            device_name: "DP-1".into(),
            bounds_phys: RectI::new(0, 0, 3840, 2160),
            work_phys: RectI::new(0, 0, 3840, 2160),
            scale: 2.0,
            hdr: None,
            native_handle: 1,
            adapter_luid: 0,
        }];
        assert_eq!(
            scale_kwin_rect(&monitors, 10.0, 20.0, 800.0, 600.0),
            Some(RectI::new(20, 40, 1600, 1200))
        );
    }

    #[test]
    fn converts_sway_physical_coords_to_logical_on_hidpi() {
        let outputs = r#"[
            {"name":"HDMI-A-1","active":true,"scale":1.0,"rect":{"x":0,"y":0,"width":2560,"height":1440}},
            {"name":"DP-1","active":true,"scale":2.0,"rect":{"x":2560,"y":0,"width":1920,"height":1080}}
        ]"#;
        // On DP-1 (scale=2.0), physical x=5120 maps to logical 2560;
        // physical (5320, 200) -> logical (2660, 100).
        assert_eq!(
            sway_logical_from_physical(outputs, 5320.0, 200.0),
            Some((2660, 100))
        );
        // On HDMI-A-1 (scale=1.0), physical (300, 400) -> logical (300, 400).
        assert_eq!(
            sway_logical_from_physical(outputs, 300.0, 400.0),
            Some((300, 400))
        );
    }
}
