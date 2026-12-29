//! Linux compositor/window-manager detection, per-WM runtime enhancements
//! (Niri, Hyprland, Sway, KWin), Wayland global probing, and diagnostics.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use iris_config::{CapabilityItem, CapabilityState, SystemDiagnostics};
use iris_core::frame::MonitorInfo;
use iris_core::geometry::RectF;
#[cfg(test)]
use iris_core::geometry::RectI;
use serde_json::Value;

pub const PIN_APP_ID: &str = "io.github.irispick.IrisPick.pin";

static RULES_APPLIED: OnceLock<()> = OnceLock::new();
static KWIN_SCRIPT_SEQ: AtomicU64 = AtomicU64::new(1);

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
// Socket helpers
// ---------------------------------------------------------------------------

pub(crate) fn connect_ipc(path: &Path) -> Option<UnixStream> {
    crate::connect_unix(path, Some(Duration::from_millis(150))).ok()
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
pub fn spawn_pin_placement(title: String, target_phys: Option<(f64, f64)>, topmost: bool) {
    let bounds = target_phys.map(|(x, y)| RectF::new(x as f32, y as f32, 0.0, 0.0));
    spawn_pin_placement_when_ready(title, bounds, topmost, None);
}

pub(crate) fn spawn_pin_placement_when_ready(
    title: String,
    bounds: Option<RectF>,
    topmost: bool,
    first_frame: Option<crate::wayland::FrameCallback>,
) {
    let _ = std::thread::Builder::new()
        .name("iris-pin-place".into())
        .spawn(move || {
            let target = bounds.and_then(|rect| {
                crate::display::physical_to_logical(&crate::display::monitors(), rect)
            });
            let rounded = target.map(round_pin_target);
            if let Some(sock) = niri_socket_path() {
                place_niri_pin(&sock, &title, rounded);
            } else if let Some(sock) = hyprland_socket_path() {
                place_hyprland_pin(&sock, &title, rounded);
            } else if let Some(sock) = sway_socket_path() {
                place_sway_pin(&sock, &title, rounded);
            } else if is_kwin() || crate::gnome_extension::is_gnome_session() {
                // Fully obscured surfaces may never receive a frame callback.
                // Still try to place the pin if the compositor withholds it.
                if let Some(frame) = first_frame
                    && let Err(err) = frame.wait(crate::wayland::setup_deadline())
                {
                    log::debug!("first frame for {title}: {err}");
                }
                for _ in 0..20 {
                    match configure_pin(&title, target, topmost) {
                        PinUpdate::NotMapped => std::thread::sleep(Duration::from_millis(35)),
                        PinUpdate::Applied => return,
                        PinUpdate::Unavailable => break,
                    }
                }
                log::debug!("compositor could not configure pin {title}");
            }
        });
}

fn round_pin_target(rect: RectF) -> (i32, i32) {
    (rect.x.round() as i32, rect.y.round() as i32)
}

/// Wayland unmaps a hidden pin. Snapshot all of this process's current
/// origins before destroying the windows, including pins moved by the user.
pub(crate) fn pin_window_positions() -> std::collections::HashMap<String, (f64, f64)> {
    if !is_kwin() {
        return Default::default();
    }
    let Some(snapshot) = kwin_query_state() else {
        return Default::default();
    };
    let monitors = crate::display::monitors();
    snapshot
        .windows
        .into_iter()
        .filter_map(|pin| {
            if pin.pid != u64::from(std::process::id())
                || !pin.class.eq_ignore_ascii_case(PIN_APP_ID)
            {
                return None;
            }
            let [x, y, w, h] = pin.frame;
            let (cx, cy) = ((x + w * 0.5).floor() as i32, (y + h * 0.5).floor() as i32);
            let monitor = monitors
                .iter()
                .find(|m| crate::display::logical_bounds(m).contains(cx, cy))?;
            let logical = crate::display::logical_bounds(monitor);
            let origin = crate::display::project_point(logical, monitor.bounds_phys, x, y)?;
            Some((pin.title, origin))
        })
        .collect()
}

fn niri_floating_target(outputs_json: &str, x: i32, y: i32) -> Option<(String, i32, i32)> {
    let val: Value = serde_json::from_str(outputs_json).ok()?;
    let outputs = val.get("Ok")?.get("Outputs")?.as_object()?;
    outputs
        .iter()
        .filter_map(|(name, output)| {
            let logical = output.get("logical")?;
            let local_x = x - logical.get("x")?.as_i64()? as i32;
            let local_y = y - logical.get("y")?.as_i64()? as i32;
            let width = logical.get("width")?.as_i64()? as i32;
            let height = logical.get("height")?.as_i64()? as i32;
            if width <= 0 || height <= 0 {
                return None;
            }
            let distance = local_x
                .abs_diff(local_x.clamp(0, width - 1))
                .saturating_add(local_y.abs_diff(local_y.clamp(0, height - 1)));
            Some((distance, (name.clone(), local_x, local_y)))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, target)| target)
}

fn matches_pin(win: &Value, app_key: &str, title_key: &str, title: &str) -> bool {
    win.get("pid").and_then(Value::as_u64) == Some(u64::from(std::process::id()))
        && win.get(app_key).and_then(Value::as_str) == Some(PIN_APP_ID)
        && win.get(title_key).and_then(Value::as_str) == Some(title)
}

fn place_niri_pin(socket: &Path, title: &str, target: Option<(i32, i32)>) {
    for _ in 0..30 {
        if let Some(windows_json) = niri_request(socket, "\"Windows\"\n")
            && let Ok(val) = serde_json::from_str::<Value>(&windows_json)
            && let Some(windows) = val["Ok"]["Windows"].as_array()
            && let Some(pin) = windows
                .iter()
                .find(|win| matches_pin(win, "app_id", "title", title))
            && let Some(id) = pin["id"].as_u64()
        {
            let float_req =
                format!("{{\"Action\":{{\"MoveWindowToFloating\":{{\"id\":{id}}}}}}}\n");
            let _ = niri_request(socket, &float_req);
            if let Some((x, y)) = target
                && let Some(outputs_json) = niri_request(socket, "\"Outputs\"\n")
                && let Some((output, local_x, local_y)) = niri_floating_target(&outputs_json, x, y)
            {
                let move_mon = serde_json::json!({
                    "Action": { "MoveWindowToMonitor": { "id": id, "output": output } }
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
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn place_hyprland_pin(socket: &Path, title: &str, target: Option<(i32, i32)>) {
    ensure_session_pin_rules();
    for _ in 0..30 {
        if let Some(clients_json) = hyprland_request(socket, "j/clients")
            && let Ok(val) = serde_json::from_str::<Value>(&clients_json)
            && let Some(clients) = val.as_array()
            && let Some(pin) = clients
                .iter()
                .find(|win| matches_pin(win, "class", "title", title))
            && let Some(addr) = pin["address"].as_str()
            && u64::from_str_radix(addr.trim_start_matches("0x"), 16).is_ok()
        {
            let _ = hyprland_request(socket, &format!("dispatch setfloating address:{addr}"));
            if pin["pinned"].as_bool() != Some(true) {
                let _ = hyprland_request(socket, &format!("dispatch pin address:{addr}"));
            }
            if let Some((lx, ly)) = target {
                let _ = hyprland_request(
                    socket,
                    &format!("dispatch movewindowpixel exact {lx} {ly},address:{addr}"),
                );
            }
            log::debug!("hyprland: placed pin window {addr}");
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn find_sway_pin_id(node: &Value, title: &str) -> Option<u64> {
    if matches_pin(node, "app_id", "name", title) {
        return node.get("id").and_then(Value::as_u64);
    }
    for key in ["floating_nodes", "nodes"] {
        if let Some(children) = node.get(key).and_then(Value::as_array) {
            for child in children {
                if let Some(id) = find_sway_pin_id(child, title) {
                    return Some(id);
                }
            }
        }
    }
    None
}

fn place_sway_pin(socket: &Path, title: &str, target: Option<(i32, i32)>) {
    ensure_session_pin_rules();
    for _ in 0..30 {
        if let Some(tree_json) = sway_ipc_request(socket, 4, &[])
            && let Ok(tree) = serde_json::from_str::<Value>(&tree_json)
            && let Some(id) = find_sway_pin_id(&tree, title)
        {
            let mut cmd = format!("[con_id={id}] floating enable, sticky enable, border none");
            if let Some((lx, ly)) = target {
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
    #[zbus(name = "report")]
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
    frame: [f64; 4],
    client: [f64; 4],
    buffer: Option<[f64; 4]>,
    pub class: String,
    pub title: String,
    pub pid: u64,
}

fn run_kwin_script(script_body: &str) -> Option<String> {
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
        let out = rx.recv_timeout(Duration::from_millis(200)).ok();
        let _: Result<bool, _> = scripting
            .call("unloadScript", &(plugin_name.as_str(),))
            .await;
        let _ = std::fs::remove_file(&script_path);
        out
    })
}

const KWIN_QUERY_STATE: &str = r#"
(function() {
  // Qt exposes these lists as indexed sequences, including desktops and activities.
  function includesCurrent(values, current) {
    return !values || !values.length || !current ||
      Array.prototype.indexOf.call(values, current) !== -1;
  }
  // KWin stacks bottom to top. windowList() can retain creation order after a raise.
  var list = workspace.stackingOrder;
  if (!list || typeof list.length !== "number") {
    list = (typeof workspace.windowList === "function")
      ? workspace.windowList()
      : workspace.clientList();
  }
  var out = [];
  for (var i = list.length - 1; i >= 0; --i) {
    var w = list[i];
    if (!w || w.minimized || w.hidden || w.deleted || w.desktopWindow ||
        w.outline || w.dndIcon || w.opacity === 0) continue;
    if (!w.onAllDesktops) {
      if (!includesCurrent(w.desktops, workspace.currentDesktop)) continue;
      if (typeof w.desktop === "number" && typeof workspace.currentDesktop === "number" &&
          w.desktop !== -1 && w.desktop !== workspace.currentDesktop) continue;
    }
    if (!includesCurrent(w.activities, workspace.currentActivity)) continue;
    var g = w.frameGeometry;
    if (!g || g.width <= 1 || g.height <= 1) continue;
    var client = w.clientGeometry || g;
    var buffer = w.bufferGeometry;
    out.push({
      id: i + 1,
      cx: client.x, cy: client.y, cw: client.width, ch: client.height,
      bx: buffer && buffer.x, by: buffer && buffer.y,
      bw: buffer && buffer.width, bh: buffer && buffer.height,
      x: g.x, y: g.y, w: g.width, h: g.height,
      class: String(w.resourceClass || ""),
      title: String(w.captionNormal || w.caption || ""),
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

pub(crate) fn kwin_query_state() -> Option<KWinSnapshot> {
    let payload = run_kwin_script(KWIN_QUERY_STATE)?;
    parse_kwin_snapshot(&payload)
}

pub(crate) fn parse_kwin_snapshot(json: &str) -> Option<KWinSnapshot> {
    fn rect(item: &Value, [x, y, w, h]: [&str; 4]) -> Option<[f64; 4]> {
        let (width, height) = (item[w].as_f64()?, item[h].as_f64()?);
        (width > 0.0 && height > 0.0).then_some([
            item[x].as_f64()?,
            item[y].as_f64()?,
            width,
            height,
        ])
    }

    let val: Value = serde_json::from_str(json).ok()?;
    let cursor_logical = val
        .get("cursor")
        .and_then(Value::as_array)
        .filter(|arr| arr.len() >= 2)
        .and_then(|arr| Some((arr[0].as_f64()?, arr[1].as_f64()?)));
    let mut windows = Vec::new();
    if let Some(arr) = val.get("windows").and_then(Value::as_array) {
        for item in arr {
            let Some(frame) = rect(item, ["x", "y", "w", "h"]) else {
                continue;
            };
            windows.push(KWinWindow {
                id: item.get("id").and_then(Value::as_u64).unwrap_or(0),
                frame,
                client: rect(item, ["cx", "cy", "cw", "ch"]).unwrap_or(frame),
                buffer: rect(item, ["bx", "by", "bw", "bh"]),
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

pub(crate) fn kwin_window_entries(
    excluded: &[isize],
    monitors: &[MonitorInfo],
) -> Vec<crate::ui_detect::WindowEntry> {
    let Some(snap) = kwin_query_state() else {
        return Vec::new();
    };
    kwin_entries(snap, excluded, monitors)
}

fn kwin_entries(
    snap: KWinSnapshot,
    excluded: &[isize],
    monitors: &[MonitorInfo],
) -> Vec<crate::ui_detect::WindowEntry> {
    let mut entries = Vec::new();
    for w in snap.windows {
        if excluded.contains(&(w.id as isize))
            || crate::ui_detect::is_self_window(&w.class, &w.title)
        {
            continue;
        }
        for part in
            crate::ui_detect::window_parts_with_buffer(monitors, 1.0, w.frame, w.client, w.buffer)
        {
            entries.push(crate::ui_detect::WindowEntry {
                id: w.id,
                rect: part.rect,
                scale: part.scale,
                client_rect: part.client_rect,
                buffer_rect: part.buffer_rect,
                pid: w.pid as u32,
                process: if w.pid > 0 {
                    format!("pid:{}", w.pid)
                } else {
                    w.class.clone()
                },
                class: w.class.clone(),
                title: w.title.clone(),
            });
        }
    }
    entries
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PinUpdate {
    NotMapped,
    Applied,
    Unavailable,
}

/// PID and app id identify the process's pins. Only the matching title may
/// receive a geometry or stacking update, even when several map together.
fn kwin_pin_script(title: &str, target: Option<RectF>, topmost: bool) -> String {
    let self_pid = std::process::id();
    let caption = Value::String(title.to_owned());
    let app_id = PIN_APP_ID.to_ascii_lowercase();
    // KWin exposes a value type. Modifying its properties in place can leave
    // the window unmoved. Preserve subpixel positions on fractional outputs.
    let pos_js = target
        .map(|RectF { x, y, w, h }| {
            format!(
                r#"var frame = w.frameGeometry;
    var resize = {w} > 0 && {h} > 0 &&
        (Math.abs(frame.width - {w}) > 1 || Math.abs(frame.height - {h}) > 1);
    w.frameGeometry = {{ x: {x}, y: {y}, width: resize ? Math.round({w}) : frame.width,
                         height: resize ? Math.round({h}) : frame.height }};
    var actual = w.frameGeometry;
    if (Math.abs(actual.x - ({x})) > 0.5 || Math.abs(actual.y - ({y})) > 0.5) break;
    if (resize && (Math.abs(actual.width - {w}) > 1 || Math.abs(actual.height - {h}) > 1)) break;"#
            )
        })
        .unwrap_or_default();
    format!(
        r#"
(function() {{
  var list = (typeof workspace.windowList === "function")
    ? workspace.windowList()
    : workspace.clientList();
  var result = "pending";
  for (var i = 0; i < list.length; ++i) {{
    var w = list[i];
    if (!w || Number(w.pid || 0) !== {self_pid}) continue;
    if (String(w.resourceClass || "").toLowerCase() !== "{app_id}") continue;
    if (String(w.captionNormal || w.caption || "") !== {caption}) continue;
    w.skipTaskbar = true;
    w.noBorder = true;
    w.keepAbove = {topmost};
    {pos_js}
    result = w.keepAbove === {topmost} ? "applied" : "unavailable";
    break;
  }}
  callDBus("__IRISPICK_BUS__", "/IrisPickKWinHelper", "io.github.irispick.KWinBridge",
           "report", result);
}})();
"#
    )
}

fn configure_pin(title: &str, target: Option<RectF>, topmost: bool) -> PinUpdate {
    if is_kwin() {
        let script = kwin_pin_script(title, target, topmost);
        return match run_kwin_script(&script).as_deref() {
            Some("pending") => PinUpdate::NotMapped,
            Some("applied") => PinUpdate::Applied,
            _ => PinUpdate::Unavailable,
        };
    }
    if crate::gnome_extension::is_gnome_session()
        && let Some(pins) = crate::gnome_extension::pin_windows_from_extension()
    {
        let self_pid = u64::from(std::process::id());
        let Some((id, _, _)) = pins
            .into_iter()
            .find(|(_, pid, caption)| *pid == self_pid && caption == title)
        else {
            return PinUpdate::NotMapped;
        };
        if let Some((x, y)) = target.map(round_pin_target)
            && !crate::gnome_extension::move_pin_from_extension(id, x, y)
        {
            return PinUpdate::NotMapped;
        }
        if crate::gnome_extension::set_pin_topmost_from_extension(id, topmost) {
            return PinUpdate::Applied;
        }
    }
    PinUpdate::Unavailable
}

pub(crate) fn set_pin_topmost(title: &str, enabled: bool) -> bool {
    configure_pin(title, None, enabled) == PinUpdate::Applied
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
    let session_protocol = if crate::wayland::is_wayland() {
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

    let x11 = matches!(kind, CompositorKind::X11(_));
    let mut capabilities = if x11 {
        x11_capabilities()
    } else {
        wayland_capabilities(kind)
    };
    let runtime = crate::service::runtime_report();
    let running = runtime.is_some();
    capabilities.push(if running {
        item("Resident IPC", CapabilityState::Active, "Unix socket")
    } else {
        item(
            "Resident IPC",
            CapabilityState::Unavailable,
            iris_i18n::t("No resident response"),
        )
    });
    merge_runtime(&mut capabilities, runtime.unwrap_or_default());
    if !capabilities
        .iter()
        .any(|c| c.name == iris_i18n::t("Global shortcuts"))
    {
        let detail = if x11 {
            iris_i18n::t("X11 GrabKey registration unverified")
        } else if !global_shortcuts_portal_available() {
            iris_i18n::t("GlobalShortcuts portal unavailable")
        } else if !desktop_file_installed() {
            iris_i18n::t("GlobalShortcuts desktop entry missing")
        } else {
            iris_i18n::t("GlobalShortcuts available, binding unverified")
        };
        capabilities.push(item(
            "Global shortcuts",
            CapabilityState::Unavailable,
            detail,
        ));
    }
    let watcher = crate::gnome_extension::block_on_timeout(Duration::from_millis(350), async {
        let conn = zbus::Connection::session().await.ok()?;
        let bus = zbus::fdo::DBusProxy::new(&conn).await.ok()?;
        bus.name_has_owner("org.kde.StatusNotifierWatcher".try_into().ok()?)
            .await
            .ok()
    })
    .flatten()
    .unwrap_or(false);
    capabilities.push(item(
        "Tray host",
        if watcher {
            CapabilityState::Active
        } else {
            CapabilityState::Unavailable
        },
        "org.kde.StatusNotifierWatcher",
    ));
    capabilities.push(match crate::startup::launch_at_login_enabled() {
        Ok(true) => item(
            "Launch at login",
            CapabilityState::Active,
            iris_i18n::t("Enabled"),
        ),
        Ok(false) => item(
            "Launch at login",
            CapabilityState::Unavailable,
            iris_i18n::t("Disabled"),
        ),
        Err(err) => item("Launch at login", CapabilityState::Unavailable, err),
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

fn item(name: &'static str, state: CapabilityState, detail: impl Into<String>) -> CapabilityItem {
    CapabilityItem {
        name: iris_i18n::t(name).into(),
        state,
        detail: detail.into(),
    }
}

fn merge_runtime(rows: &mut Vec<CapabilityItem>, observations: Vec<CapabilityItem>) {
    for observed in observations {
        let key = match observed.name.as_str() {
            "Last capture" => "Last capture",
            "GPU zero-copy" => "GPU zero-copy",
            "Global shortcuts" => "Global shortcuts",
            _ => continue,
        };
        rows.retain(|row| row.name != iris_i18n::t(key));
        rows.push(item(key, observed.state, observed.detail));
    }
}

fn x11_capabilities() -> Vec<CapabilityItem> {
    use CapabilityState::{Active, Fallback, Unavailable};
    if crate::x11::monitors().is_empty() {
        return vec![item(
            "Screen capture",
            Unavailable,
            iris_i18n::t("No X11 connection"),
        )];
    }
    vec![
        item("Screen capture", Active, "X11 GetImage · SDR"),
        item("GPU zero-copy", Fallback, iris_i18n::t("CPU upload")),
        item("HDR display metadata", Unavailable, "SDR"),
        item("Active monitor & cursor", Active, "RandR / QueryPointer"),
        item("Element auto-detection", Active, "EWMH / QueryTree"),
        item("Pin auto-float & placement", Active, "X11 / EWMH"),
        item("Persistent clipboard", Active, "arboard (X11)"),
    ]
}

fn display_mode_item(mode: &crate::display::DisplayMode) -> CapabilityItem {
    let (state, label) = match mode.hdr_enabled {
        Some(true) => (CapabilityState::Active, "HDR"),
        Some(false) => (CapabilityState::Active, "SDR"),
        None => (CapabilityState::Unavailable, iris_i18n::t("Unknown")),
    };
    let mut detail = format!("{} · {label}", mode.connector);
    if let Some(white) = mode.reference_white {
        detail.push_str(" · ");
        detail.push_str(&iris_i18n::tf(
            "reference white {white} nits",
            &[("white", &white.to_string())],
        ));
    }
    if let Some(peak) = mode.peak {
        detail.push_str(" · ");
        detail.push_str(&iris_i18n::tf(
            "peak {peak} nits",
            &[("peak", &format!("{peak:.1}"))],
        ));
    }
    item("Display mode", state, detail)
}

fn wayland_capabilities(kind: CompositorKind) -> Vec<CapabilityItem> {
    let globals = probe_wayland_globals();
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
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("DMA-BUF advertised, import unverified").into(),
            }
        }
        Some(_) if cfg!(feature = "wgpu-backend") => CapabilityItem {
            name: iris_i18n::t("GPU zero-copy").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("PipeWire DMA-BUF import unverified").into(),
        },
        Some(_) => CapabilityItem {
            name: iris_i18n::t("GPU zero-copy").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("built without wgpu-backend").into(),
        },
    };
    capabilities.push(zero_copy_item);

    // 3. Current output modes and available HDR display metadata
    let modes = globals
        .as_ref()
        .map(|_| crate::display::display_modes())
        .unwrap_or_default();
    if modes.is_empty() {
        capabilities.push(item(
            "Display mode",
            CapabilityState::Unavailable,
            iris_i18n::t("Unknown"),
        ));
    }
    capabilities.extend(modes.iter().map(display_mode_item));
    let hdr_item = match &globals {
        None => CapabilityItem {
            name: iris_i18n::t("HDR display metadata").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        },
        Some(g) if g.wp_color_manager => {
            let hdr_count = modes
                .iter()
                .filter(|mode| mode.has_hdr_metadata)
                .count();
            if hdr_count > 0 {
                CapabilityItem {
                    name: iris_i18n::t("HDR display metadata").into(),
                    state: CapabilityState::Active,
                    detail: iris_i18n::tf(
                        "wp-color-management-v1 · HDR metadata on {hdr} of {total} display(s)",
                        &[
                            ("hdr", &hdr_count.to_string()),
                            ("total", &modes.len().to_string()),
                        ],
                    ),
                }
            } else {
                CapabilityItem {
                    name: iris_i18n::t("HDR display metadata").into(),
                    state: CapabilityState::Unavailable,
                    detail: iris_i18n::t(
                        "wp-color-management-v1 · no usable HDR metadata",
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

    let gnome = matches!(kind, CompositorKind::Gnome).then(crate::extension_status);
    // 4. Active monitor & cursor
    let monitor_item = match kind {
        CompositorKind::Hyprland => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Hyprland j/cursorpos + xdg-output").into(),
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
        CompositorKind::Gnome => match gnome.as_ref().expect("GNOME status") {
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
        CompositorKind::Gnome => match gnome.as_ref().expect("GNOME status") {
            crate::GnomeExtensionStatus::Active => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("GNOME Shell extension (optional AT-SPI)").into(),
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
                    &[("err", err)],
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
        CompositorKind::Gnome => match gnome.as_ref().expect("GNOME status") {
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
    // The clipboard owner needs a fresh connection. A single anonymous
    // WAYLAND_SOCKET is already owned by the event loop.
    let named = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let clip_item = match &globals {
        Some(g) if named && g.ext_data_control => CapabilityItem {
            name: iris_i18n::t("Persistent clipboard").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("ext-data-control-v1 (wl-clipboard-rs)").into(),
        },
        Some(g) if named && g.wlr_data_control => CapabilityItem {
            name: iris_i18n::t("Persistent clipboard").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("wlr-data-control-unstable-v1 (wl-clipboard-rs)").into(),
        },
        _ if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) => item(
            "Persistent clipboard",
            CapabilityState::Fallback,
            "arboard (XWayland)",
        ),
        _ => item(
            "Persistent clipboard",
            CapabilityState::Unavailable,
            iris_i18n::t("No data-control protocol or XWayland display"),
        ),
    };
    capabilities.push(clip_item);

    capabilities
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_modes_report_the_connector_and_keep_unknown_distinct_from_sdr() {
        let mut mode = crate::display::DisplayMode {
            connector: "DP-2".into(),
            hdr_enabled: Some(true),
            reference_white: Some(140),
            peak: Some(455.515),
            has_hdr_metadata: true,
        };
        let hdr = display_mode_item(&mode);
        assert_eq!(hdr.state, CapabilityState::Active);
        assert!(hdr.detail.starts_with("DP-2 · HDR"));
        assert!(hdr.detail.contains("140"));
        assert!(hdr.detail.contains("455.5"));
        mode.connector = "HDMI-A-1".into();
        mode.reference_white = None;
        mode.peak = None;
        mode.has_hdr_metadata = false;
        mode.hdr_enabled = Some(false);
        let sdr = display_mode_item(&mode);
        assert_eq!(sdr.state, CapabilityState::Active);
        assert_eq!(sdr.detail, "HDMI-A-1 · SDR");
        mode.hdr_enabled = None;
        let unknown = display_mode_item(&mode);
        assert_eq!(unknown.state, CapabilityState::Unavailable);
        assert!(unknown.detail.contains(iris_i18n::t("Unknown")));
    }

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
    fn reported_import_replaces_the_protocol_prediction() {
        let mut rows = vec![item(
            "GPU zero-copy",
            CapabilityState::Fallback,
            "unverified",
        )];
        merge_runtime(
            &mut rows,
            vec![CapabilityItem {
                name: "GPU zero-copy".into(),
                state: CapabilityState::Active,
                detail: "verified".into(),
            }],
        );
        assert_eq!(
            rows,
            [item("GPU zero-copy", CapabilityState::Active, "verified")]
        );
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

    #[test]
    fn maps_hyprland_cursor_and_niri_pin_coordinates() {
        let cursor = r#"{"x":3060,"y":200}"#;
        assert_eq!(parse_hyprland_cursor(cursor), Some((3060.0, 200.0)));

        let outputs = r#"{"Ok":{"Outputs":{
            "HDMI-A-1":{"logical":{"x":0,"y":0,"width":2560,"height":1440,"scale":1.0}},
            "DP-1":{"logical":{"x":2560,"y":0,"width":1920,"height":1080,"scale":2.0}}
        }}}"#;
        assert_eq!(
            niri_floating_target(outputs, 2660, 100),
            Some(("DP-1".into(), 100, 100))
        );
    }

    #[test]
    fn parses_kwin_snapshot_and_scales_rect() {
        let json = r#"{"cursor":[100.5,200.0],"windows":[{"id":1,"x":10,"y":20,"w":800,"h":600,"class":"org.kde.konsole","title":"Konsole","pid":42}]}"#;
        let snap = parse_kwin_snapshot(json).unwrap();
        assert_eq!(snap.cursor_logical, Some((100.5, 200.0)));
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(snap.windows[0].class, "org.kde.konsole");
        assert_eq!(snap.windows[0].buffer, None);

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
            kwin_entries(snap, &[], &monitors).first().map(|w| w.rect),
            Some(RectI::new(20, 40, 1600, 1200))
        );
    }

    #[test]
    fn kwin_hit_order_preserves_overlaps_and_unclipped_buffers() {
        let snap = parse_kwin_snapshot(
            r#"{"windows":[
                {"id":5,"x":0,"y":0,"w":200,"h":180,"class":"io.github.irispick.IrisPick.pin"},
                {"id":4,"x":0,"y":0,"w":200,"h":180},
                {"id":3,"x":-4.25,"y":16,"w":280,"h":200,
                  "cx":-3,"cy":36.5,"cw":274,"ch":176,
                  "bx":-20.25,"by":-1.5,"bw":313.5,"bh":234},
                {"id":2,"x":0,"y":0,"w":480,"h":320,"bx":0,"by":0,"bw":0,"bh":320},
                {"id":1,"x":0,"y":0,"w":200,"h":180,"bx":12}
            ]}"#,
        )
        .unwrap();
        let bounds = RectI::new(0, 0, 1920, 1200);
        let monitor = MonitorInfo {
            id: 0,
            device_name: "test-kwin".into(),
            bounds_phys: bounds,
            work_phys: bounds,
            scale: 1.5,
            hdr: None,
            native_handle: 1,
            adapter_luid: 0,
        };
        let entries = kwin_entries(snap, &[4], &[monitor]);
        assert_eq!(entries.iter().map(|w| w.id).collect::<Vec<_>>(), [3, 2, 1]);
        let top = entries.iter().find(|w| w.rect.contains(120, 120)).unwrap();
        assert_eq!(top.rect, RectI::new(0, 24, 414, 300));
        assert_eq!(top.client_rect, RectI::new(-5, 55, 412, 264));
        assert_eq!(top.buffer_rect, Some(RectI::new(-30, -2, 470, 351)));
        assert_eq!(entries[1].buffer_rect, None);
        assert_eq!(entries[2].buffer_rect, None);
    }

    #[test]
    fn converts_pin_physical_coords_to_logical_on_hidpi() {
        let monitor = |name: &str, x: i32, width: i32, scale: f32| {
            let bounds = RectI::new(x, 0, width, 1440);
            MonitorInfo {
                id: 0,
                device_name: name.to_owned(),
                bounds_phys: bounds,
                work_phys: bounds,
                scale,
                hdr: None,
                native_handle: 1,
                adapter_luid: 0,
            }
        };
        let screens = [
            monitor("HDMI-A-1", 0, 2560, 1.0),
            monitor("DP-1", 5120, 3840, 2.0),
        ];
        let project = |screens: &[MonitorInfo], x, y| {
            crate::display::physical_to_logical(screens, RectF::new(x, y, 0., 0.))
                .map(|r| (r.x, r.y))
        };
        assert_eq!(project(&screens, 5320.0, 200.0), Some((2660.0, 100.0)));
        assert_eq!(project(&screens, 300.0, 400.0), Some((300.0, 400.0)));
        assert_eq!(project(&screens, 5320.0, -10.0), Some((2660.0, -5.0)));
        assert_eq!(project(&[], 300.0, 400.0), None);
        let adjacent = [
            monitor("left", 0, 1920, 1.5),
            monitor("right", 1920, 1920, 1.0),
        ];
        // The cursor is on the right output while the outer corner is on the left.
        let seam = RectF::new(1816., 476., 268., 148.);
        assert_eq!(
            crate::display::physical_to_logical(&adjacent, seam),
            Some(seam)
        );
        let pin =
            crate::display::physical_to_logical(&adjacent, RectF::new(190., 202., 270., 150.))
                .unwrap();
        assert_eq!(pin, RectF::new(190. / 1.5, 202. / 1.5, 180., 100.));
    }

    #[test]
    fn pin_matching_is_per_window_and_process() {
        let pid = std::process::id();
        let tree = serde_json::json!({"floating_nodes": [
            {"id":1, "pid":pid, "app_id":PIN_APP_ID, "name":"Pin #1"},
            {"id":2, "pid":0, "app_id":PIN_APP_ID, "name":"Pin #2"},
            {"id":3, "pid":pid, "app_id":PIN_APP_ID, "name":"Pin #2"},
        ]});
        assert_eq!(find_sway_pin_id(&tree, "Pin #1"), Some(1));
        assert_eq!(find_sway_pin_id(&tree, "Pin #2"), Some(3));
        assert_eq!(find_sway_pin_id(&tree, "Pin #3"), None);
    }

    #[test]
    fn kwin_scripts_call_the_exported_dbus_method() {
        use zbus::object_server::Interface;

        let mut xml = String::new();
        KWinBridge {
            tx: Mutex::new(None),
        }
        .introspect_to_writer(&mut xml, 0);
        assert!(xml.contains(r#"<method name="report">"#));
        for js in [KWIN_QUERY_STATE, &kwin_pin_script("Pin", None, true)] {
            assert!(js.contains(r#""report","#));
        }
    }

    #[test]
    fn kwin_only_moves_the_named_pin_and_confirms_stacking() {
        let script = kwin_pin_script("贴图 #2", Some(RectF::new(-85.5, 60.25, 180., 100.)), true);
        let caption = script.find(r#"!== "贴图 #2""#).unwrap();
        assert!(
            script
                .find("w.frameGeometry = { x: -85.5, y: 60.25")
                .unwrap()
                > caption
        );
        assert!(script.contains("width: resize ? Math.round(180) : frame.width"));
        assert!(script.contains("height: resize ? Math.round(100) : frame.height"));
        assert!(script.contains("Math.abs(actual.x - (-85.5))"));
        assert!(script.contains("Math.abs(actual.y - (60.25))"));
        assert!(script.contains("w.keepAbove === true"));
        let toggle = kwin_pin_script("Pin \"A\" #7", None, false);
        assert!(toggle.contains(r#"!== "Pin \"A\" #7""#));
        assert!(!toggle.contains("w.frameGeometry"));
        assert!(toggle.contains("w.keepAbove === false"));
    }
}
