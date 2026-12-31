//! Dynamic pin window rules and placement (Niri / Hyprland / Sway / KWin).

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use iris_core::geometry::RectF;
use serde_json::Value;

use super::kwin::{kwin_pin_script, kwin_query_state, run_kwin_script};
use super::{PIN_APP_ID, is_kwin};
use crate::compositor_ipc::{
    hyprland_request, hyprland_socket_path, niri_request, niri_socket_path, sway_request,
    sway_socket_path,
};

static RULES_APPLIED: OnceLock<()> = OnceLock::new();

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
            let _ = sway_request(&sock, 0, cmd.as_bytes());
            log::debug!("applied Sway dynamic for_window rule for IrisPick pins");
        }
    });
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
        if let Some(tree_json) = sway_request(socket, 4, &[])
            && let Ok(tree) = serde_json::from_str::<Value>(&tree_json)
            && let Some(id) = find_sway_pin_id(&tree, title)
        {
            let mut cmd = format!("[con_id={id}] floating enable, sticky enable, border none");
            if let Some((lx, ly)) = target {
                cmd.push_str(&format!(", move position {lx} px {ly} px"));
            }
            let _ = sway_request(socket, 0, cmd.as_bytes());
            log::debug!("sway: placed pin con_id={id}");
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PinUpdate {
    NotMapped,
    Applied,
    Unavailable,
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

#[cfg(test)]
mod tests {
    use super::super::parse_hyprland_cursor;
    use super::*;
    use iris_core::frame::MonitorInfo;
    use iris_core::geometry::RectI;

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
}
