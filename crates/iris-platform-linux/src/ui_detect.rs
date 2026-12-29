//! Linux window snapshots and optional AT-SPI control detection.
//!
//! Queries window geometry in Z-order from the active compositor's IPC socket:
//! - Niri (`$NIRI_SOCKET`)
//! - Hyprland (`$HYPRLAND_INSTANCE_SIGNATURE`)
//! - Sway / i3 (`$SWAYSOCK`)

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use iris_core::frame::MonitorInfo;
use iris_core::geometry::RectI;
use iris_element::{
    DetectionPolicy, DetectorConfig, DetectorEngine, ElementKind, ElementQuery, PointCache,
    UiElement,
};
use serde_json::Value;

use crate::atspi_tree::{AppRef, AtspiClient};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WindowEntry {
    pub id: u64,
    pub rect: RectI,
    /// Client content origin/size in physical pixels; used to map AT-SPI
    /// window-local logical rectangles.
    pub client_rect: RectI,
    /// Unclipped surface bounds, including any client-drawn shadows.
    pub buffer_rect: Option<RectI>,
    pub scale: f64,
    pub pid: u32,
    pub process: String,
    pub class: String,
    pub title: String,
}

pub struct LinuxDetectorEngine {
    snapshot: Vec<WindowEntry>,
    atspi: Option<AtspiClient>,
    atspi_apps: std::collections::HashMap<u32, Vec<AppRef>>,
    monitors: Vec<MonitorInfo>,
    enabled: bool,
}

impl Default for LinuxDetectorEngine {
    fn default() -> Self {
        Self {
            snapshot: Vec::new(),
            atspi: None,
            atspi_apps: std::collections::HashMap::new(),
            monitors: Vec::new(),
            enabled: true,
        }
    }
}

impl LinuxDetectorEngine {
    pub fn new() -> Self {
        Self::default()
    }

    fn atspi_candidates(
        &mut self,
        top: &WindowEntry,
        point: iris_element::PointI,
        policy: &DetectionPolicy,
    ) -> Vec<RectI> {
        if self.atspi.is_none() {
            self.atspi = AtspiClient::connect();
        }
        let Some(client) = self.atspi.as_ref() else {
            return Vec::new();
        };
        if let Some(apps) = self.atspi_apps.get(&top.pid) {
            for app in apps {
                let candidates = client
                    .collect_candidates(app, top, point, &self.monitors, policy)
                    .unwrap_or_default();
                if !candidates.is_empty() {
                    return candidates;
                }
            }
            return Vec::new();
        }
        // The application may have started after the snapshot rebuild.
        let apps = client.list_apps();
        let Some(matching) = apps.get(&top.pid).cloned() else {
            return Vec::new();
        };
        self.atspi_apps.extend(apps);
        for app in &matching {
            let candidates = client
                .collect_candidates(app, top, point, &self.monitors, policy)
                .unwrap_or_default();
            if !candidates.is_empty() {
                return candidates;
            }
        }
        Vec::new()
    }
}

impl DetectorEngine for LinuxDetectorEngine {
    fn rebuild(&mut self, config: &DetectorConfig, _policy: &DetectionPolicy) {
        self.enabled = config.linux_elements;
        if !self.enabled {
            self.snapshot.clear();
            self.atspi = None;
            self.atspi_apps.clear();
            return;
        }
        if crate::is_x11() {
            // X11 screen coordinates are already physical, regardless of Xft DPI.
            self.monitors.clear();
            self.snapshot = crate::x11::windows(&config.excluded);
        } else {
            self.monitors = crate::display::monitors();
            self.snapshot = query_compositor_windows(&config.excluded, &self.monitors);
        }
        // Connect lazily on the first control query. A window-only
        // snapshot must not contact the accessibility bus.
        self.atspi_apps.clear();
        if config.only_window {
            self.atspi = None;
        }
    }

    fn detect(
        &mut self,
        query: ElementQuery,
        cache: &mut PointCache,
        config: &DetectorConfig,
        policy: &DetectionPolicy,
    ) -> Option<UiElement> {
        if !self.enabled || !config.linux_elements {
            return None;
        }
        let point = query.point();
        let matching: Vec<&WindowEntry> = self
            .snapshot
            .iter()
            .filter(|win| win.rect.contains(point.x, point.y))
            .collect();
        let top = (*matching.first()?).clone();

        let mut candidates = if config.only_window || top.pid == 0 {
            Vec::new()
        } else {
            self.atspi_candidates(&top, point, policy)
        };
        candidates.retain(|rect| !rect.is_empty() && rect.intersect(&top.rect) == *rect);
        candidates.push(top.rect);

        let smallest_at_point = |candidates: &[RectI], max_area: i64| -> Option<RectI> {
            candidates
                .iter()
                .copied()
                .filter(|rect| rect.contains(point.x, point.y))
                .filter(|rect| max_area < 0 || rect.area() < max_area)
                .min_by_key(|rect| (rect.area(), -i64::from(rect.w) - i64::from(rect.h)))
        };

        let cached = cache.filter(|(id, _)| *id == top.id as isize);
        let rect = match query {
            ElementQuery::Hit(_) => smallest_at_point(&candidates, -1).unwrap_or(top.rect),
            ElementQuery::Parent(_) => {
                if let Some((_, current)) = cached
                    && !config.only_window
                {
                    candidates
                        .iter()
                        .copied()
                        .filter(|rect| rect.contains_rect(current) && rect.area() > current.area())
                        .min_by_key(|rect| rect.area())
                        .unwrap_or(top.rect)
                } else {
                    top.rect
                }
            }
            ElementQuery::Child(_) => {
                if config.only_window {
                    top.rect
                } else {
                    let current = cached.map(|(_, rect)| rect).unwrap_or(top.rect);
                    let current_area = current.area();
                    candidates
                        .iter()
                        .copied()
                        .filter(|rect| rect.contains(point.x, point.y))
                        .filter(|rect| rect.area() < current_area)
                        .min_by_key(|rect| rect.area())
                        .unwrap_or(current)
                }
            }
        };
        *cache = Some((top.id as isize, rect));
        let kind = if rect == top.rect {
            ElementKind::Window
        } else {
            ElementKind::Accessible
        };

        Some(UiElement {
            rect,
            kind,
            process: top.process,
            class: top.class,
            title: top.title,
        })
    }
}

pub(crate) fn is_self_window(app_id: &str, title: &str) -> bool {
    let lower = app_id.to_ascii_lowercase();
    lower == "irispick"
        || lower == "irispick-overlay"
        || lower == "io.github.irispick.irispick"
        || lower.starts_with("io.github.irispick.irispick.")
        || title == "IrisPick Overlay"
}

fn query_compositor_windows(excluded: &[isize], outputs: &[MonitorInfo]) -> Vec<WindowEntry> {
    if let Some(socket) = std::env::var_os("NIRI_SOCKET").filter(|v| !v.is_empty())
        && let Some(windows) = query_niri_windows(Path::new(&socket), excluded, outputs)
    {
        return windows;
    }
    if let Some(sig) = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty()) {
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
        for socket in candidates {
            if let Some(windows) = query_hyprland_windows(&socket, excluded, outputs) {
                return windows;
            }
        }
    }
    if let Some(socket) = std::env::var_os("SWAYSOCK").filter(|v| !v.is_empty())
        && let Some(windows) = query_sway_windows(Path::new(&socket), excluded, outputs)
    {
        return windows;
    }
    if crate::wm::is_kwin() {
        return crate::wm::kwin_window_entries(excluded, outputs);
    }
    if crate::gnome_extension::is_gnome_session()
        && let Some(windows) = query_gnome_windows(excluded, outputs)
    {
        return windows;
    }
    Vec::new()
}

fn query_gnome_windows(excluded: &[isize], outputs: &[MonitorInfo]) -> Option<Vec<WindowEntry>> {
    let items = crate::gnome_extension::windows_from_extension()?;
    Some(parse_gnome_windows(&items, excluded, outputs))
}

fn parse_gnome_windows(
    items: &[Value],
    excluded: &[isize],
    monitors: &[MonitorInfo],
) -> Vec<WindowEntry> {
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_u64) else {
            continue;
        };
        if excluded.contains(&(id as isize)) {
            continue;
        }
        let Some(x) = item.get("x").and_then(Value::as_f64) else {
            continue;
        };
        let Some(y) = item.get("y").and_then(Value::as_f64) else {
            continue;
        };
        let Some(w) = item.get("w").and_then(Value::as_f64) else {
            continue;
        };
        let Some(h) = item.get("h").and_then(Value::as_f64) else {
            continue;
        };
        let scale = item
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|scale| *scale > 0.0)
            .unwrap_or(1.0);
        let class = item
            .get("class")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if is_self_window(&class, &title) {
            continue;
        }
        let pid = item.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
        let cx = item.get("cx").and_then(Value::as_f64).unwrap_or(x);
        let cy = item.get("cy").and_then(Value::as_f64).unwrap_or(y);
        let cw = item.get("cw").and_then(Value::as_f64).unwrap_or(w);
        let ch = item.get("ch").and_then(Value::as_f64).unwrap_or(h);
        for part in window_parts(monitors, scale, [x, y, w, h], [cx, cy, cw, ch]) {
            out.push(WindowEntry {
                id,
                rect: part.rect,
                client_rect: part.client_rect,
                buffer_rect: part.buffer_rect,
                scale: part.scale,
                pid,
                process: if pid > 0 {
                    format!("pid:{pid}")
                } else {
                    class.clone()
                },
                class: class.clone(),
                title: title.clone(),
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Niri IPC
// ---------------------------------------------------------------------------

fn niri_request(socket: &Path, request: &str) -> Option<String> {
    let mut stream = crate::wm::connect_ipc(socket)?;
    stream.write_all(request.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    Some(line)
}

fn query_niri_windows(
    socket: &Path,
    excluded: &[isize],
    layout: &[MonitorInfo],
) -> Option<Vec<WindowEntry>> {
    let outputs = niri_request(socket, "\"Outputs\"\n")?;
    let workspaces = niri_request(socket, "\"Workspaces\"\n")?;
    let windows = niri_request(socket, "\"Windows\"\n")?;
    parse_niri_windows(&outputs, &workspaces, &windows, layout, excluded)
}

#[derive(Clone, Copy)]
pub(crate) struct OutputRect {
    logical_x: f64,
    logical_y: f64,
    scale: f64,
    scale_y: f64,
    bounds_phys: RectI,
}

impl OutputRect {
    fn standalone(scale: f64) -> Self {
        Self {
            logical_x: 0.0,
            logical_y: 0.0,
            scale,
            scale_y: scale,
            bounds_phys: RectI::new(0, 0, 0, 0),
        }
    }

    fn from_monitor(m: &MonitorInfo) -> Self {
        let logical = crate::display::logical_bounds(m);
        Self {
            logical_x: f64::from(logical.x),
            logical_y: f64::from(logical.y),
            scale: f64::from(m.bounds_phys.w) / f64::from(logical.w.max(1)),
            scale_y: f64::from(m.bounds_phys.h) / f64::from(logical.h.max(1)),
            bounds_phys: m.bounds_phys,
        }
    }

    pub(crate) fn at_point(monitors: &[MonitorInfo], point: iris_element::PointI) -> Self {
        monitors
            .iter()
            .find(|m| m.bounds_phys.contains(point.x, point.y))
            .map(Self::from_monitor)
            .unwrap_or_else(|| Self::standalone(1.0))
    }

    fn named(mut self, monitors: &[MonitorInfo], name: &str) -> Self {
        if let Some(m) = monitors.iter().find(|m| m.device_name == name) {
            self.bounds_phys = m.bounds_phys;
        }
        self
    }

    pub(crate) fn unclipped(self, [x, y, w, h]: [f64; 4]) -> RectI {
        let px = |v: f64| {
            (f64::from(self.bounds_phys.x) + (v - self.logical_x) * self.scale).round() as i32
        };
        let py = |v: f64| {
            (f64::from(self.bounds_phys.y) + (v - self.logical_y) * self.scale_y).round() as i32
        };
        RectI::new(
            px(x),
            py(y),
            px(x + w).saturating_sub(px(x)),
            py(y + h).saturating_sub(py(y)),
        )
    }

    fn clip(self, rect: RectI) -> RectI {
        if self.bounds_phys.is_empty() {
            rect
        } else {
            rect.intersect(&self.bounds_phys)
        }
    }

    fn project(self, x: f64, y: f64, w: f64, h: f64) -> RectI {
        self.clip(self.unclipped([x, y, w, h]))
    }

    fn part(
        self,
        frame: [f64; 4],
        client: [f64; 4],
        buffer: Option<[f64; 4]>,
    ) -> Option<WindowPart> {
        let full = self.unclipped(frame);
        let rect = self.clip(full);
        if rect.is_empty() {
            return None;
        }
        let client_rect = self.unclipped(client);
        Some(WindowPart {
            rect,
            client_rect: if client_rect.is_empty() {
                full
            } else {
                client_rect
            },
            buffer_rect: buffer.map(|b| self.unclipped(b)).filter(|r| !r.is_empty()),
            scale: self.scale,
        })
    }
}

pub(crate) struct WindowPart {
    pub rect: RectI,
    pub client_rect: RectI,
    pub buffer_rect: Option<RectI>,
    pub scale: f64,
}

/// A spanning window has one hit region per output. Project its complete
/// client rectangle in each output's coordinates for window-local AT-SPI.
fn window_parts(
    monitors: &[MonitorInfo],
    scale: f64,
    frame: [f64; 4],
    client: [f64; 4],
) -> impl Iterator<Item = WindowPart> {
    window_parts_with_buffer(monitors, scale, frame, client, None)
}

pub(crate) fn window_parts_with_buffer(
    monitors: &[MonitorInfo],
    scale: f64,
    frame: [f64; 4],
    client: [f64; 4],
    buffer: Option<[f64; 4]>,
) -> impl Iterator<Item = WindowPart> {
    monitors
        .iter()
        .map(OutputRect::from_monitor)
        .chain(monitors.is_empty().then(|| OutputRect::standalone(scale)))
        .filter_map(move |out| out.part(frame, client, buffer))
}

/// Returns `Some(true)` if non-floating Niri windows expose
/// `layout.tile_pos_in_workspace_view`, `Some(false)` if tiled windows exist
/// and all have `null` positions (older Niri releases), or `None` if there are
/// currently no tiled windows.
pub(crate) fn niri_tiled_positions_supported(windows_json: &str) -> Option<bool> {
    let val: Value = serde_json::from_str(windows_json).ok()?;
    let windows = val.get("Ok")?.get("Windows")?.as_array()?;
    let mut saw_tiled = false;
    for win in windows {
        let is_floating = win
            .get("is_floating")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_floating {
            continue;
        }
        saw_tiled = true;
        let has_pos = win
            .get("layout")
            .and_then(|l| l.get("tile_pos_in_workspace_view"))
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.len() >= 2 && arr[0].is_number() && arr[1].is_number());
        if has_pos {
            return Some(true);
        }
    }
    saw_tiled.then_some(false)
}

fn parse_niri_windows(
    outputs_json: &str,
    workspaces_json: &str,
    windows_json: &str,
    layout: &[MonitorInfo],
    excluded: &[isize],
) -> Option<Vec<WindowEntry>> {
    let outputs_val: Value = serde_json::from_str(outputs_json).ok()?;
    let workspaces_val: Value = serde_json::from_str(workspaces_json).ok()?;
    let windows_val: Value = serde_json::from_str(windows_json).ok()?;

    let mut outputs: HashMap<String, OutputRect> = HashMap::new();
    let outputs_obj = outputs_val.get("Ok")?.get("Outputs")?.as_object()?;
    for (name, output) in outputs_obj {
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
        let bounds_phys = RectI::new(
            (lx * scale).round() as i32,
            (ly * scale).round() as i32,
            (lw * scale).round() as i32,
            (lh * scale).round() as i32,
        );
        outputs.insert(
            name.clone(),
            OutputRect {
                logical_x: lx,
                logical_y: ly,
                scale,
                scale_y: scale,
                bounds_phys,
            }
            .named(layout, name),
        );
    }

    let mut active_ws: HashMap<u64, String> = HashMap::new();
    for ws in workspaces_val.get("Ok")?.get("Workspaces")?.as_array()? {
        if ws.get("is_active").and_then(Value::as_bool) == Some(true)
            && let (Some(id), Some(output)) = (
                ws.get("id").and_then(Value::as_u64),
                ws.get("output").and_then(Value::as_str),
            )
        {
            active_ws.insert(id, output.to_string());
        }
    }

    struct Ranked {
        floating: bool,
        focused: bool,
        focus_ts: (u64, u64),
        entry: WindowEntry,
    }

    let mut ranked = Vec::new();
    for win in windows_val.get("Ok")?.get("Windows")?.as_array()? {
        let Some(id) = win.get("id").and_then(Value::as_u64) else {
            continue;
        };
        if excluded.contains(&(id as isize)) {
            continue;
        }
        let Some(ws_id) = win.get("workspace_id").and_then(Value::as_u64) else {
            continue;
        };
        let Some(output_name) = active_ws.get(&ws_id) else {
            continue;
        };
        let Some(out) = outputs.get(output_name) else {
            continue;
        };
        let Some(layout) = win.get("layout") else {
            continue;
        };
        let Some(tile_pos) = layout
            .get("tile_pos_in_workspace_view")
            .and_then(Value::as_array)
        else {
            continue;
        };
        let Some(win_size) = layout.get("window_size").and_then(Value::as_array) else {
            continue;
        };
        if tile_pos.len() < 2 || win_size.len() < 2 {
            continue;
        }
        let (Some(tx), Some(ty)) = (tile_pos[0].as_f64(), tile_pos[1].as_f64()) else {
            continue;
        };
        let (Some(w), Some(h)) = (win_size[0].as_f64(), win_size[1].as_f64()) else {
            continue;
        };
        let (ox, oy) = layout
            .get("window_offset_in_tile")
            .and_then(Value::as_array)
            .filter(|arr| arr.len() >= 2)
            .map(|arr| {
                (
                    arr[0].as_f64().unwrap_or(0.0),
                    arr[1].as_f64().unwrap_or(0.0),
                )
            })
            .unwrap_or((0.0, 0.0));

        let class = win
            .get("app_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let title = win
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if is_self_window(&class, &title) {
            continue;
        }

        // Niri's scrolling workspace is clipped to its owning output.
        let client_rect = out.unclipped([out.logical_x + tx + ox, out.logical_y + ty + oy, w, h]);
        let rect = out.clip(client_rect);
        if rect.is_empty() {
            continue;
        }

        let floating = win
            .get("is_floating")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let focused = win
            .get("is_focused")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let focus_ts = win
            .get("focus_timestamp")
            .map(|ts| {
                (
                    ts.get("secs").and_then(Value::as_u64).unwrap_or(0),
                    ts.get("nanos").and_then(Value::as_u64).unwrap_or(0),
                )
            })
            .unwrap_or((0, 0));
        let pid = win.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
        let process = if pid > 0 {
            format!("pid:{pid}")
        } else {
            class.clone()
        };

        ranked.push(Ranked {
            floating,
            focused,
            focus_ts,
            entry: WindowEntry {
                id,
                rect,
                client_rect,
                buffer_rect: None,
                scale: out.scale,
                pid,
                process,
                class,
                title,
            },
        });
    }

    ranked.sort_by(|a, b| {
        b.floating
            .cmp(&a.floating)
            .then_with(|| b.focused.cmp(&a.focused))
            .then_with(|| b.focus_ts.cmp(&a.focus_ts))
    });
    Some(ranked.into_iter().map(|r| r.entry).collect())
}

// ---------------------------------------------------------------------------
// Hyprland IPC
// ---------------------------------------------------------------------------

fn hyprland_request(socket: &Path, request: &str) -> Option<String> {
    let mut stream = crate::wm::connect_ipc(socket)?;
    stream.write_all(request.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut body = String::new();
    stream.read_to_string(&mut body).ok()?;
    Some(body)
}

fn query_hyprland_windows(
    socket: &Path,
    excluded: &[isize],
    layout: &[MonitorInfo],
) -> Option<Vec<WindowEntry>> {
    let monitors = hyprland_request(socket, "j/monitors")?;
    let clients = hyprland_request(socket, "j/clients")?;
    let layers = hyprland_request(socket, "j/layers");
    parse_hyprland_scene(&monitors, &clients, layers.as_deref(), layout, excluded)
}

#[cfg(test)]
fn parse_hyprland_clients(
    monitors_json: &str,
    clients_json: &str,
    excluded: &[isize],
) -> Option<Vec<WindowEntry>> {
    parse_hyprland_scene(monitors_json, clients_json, None, &[], excluded)
}

fn parse_hyprland_scene(
    monitors_json: &str,
    clients_json: &str,
    layers_json: Option<&str>,
    layout: &[MonitorInfo],
    excluded: &[isize],
) -> Option<Vec<WindowEntry>> {
    let monitors_val: Value = serde_json::from_str(monitors_json).ok()?;
    let clients_val: Value = serde_json::from_str(clients_json).ok()?;

    let mut active_ws: HashMap<i64, (OutputRect, bool)> = HashMap::new();
    let mut monitor_scales: HashMap<String, OutputRect> = HashMap::new();
    for mon in monitors_val.as_array()? {
        let scale = mon
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0);
        let x = mon.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let y = mon.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let mut w = mon.get("width").and_then(Value::as_i64).unwrap_or(0) as i32;
        let mut h = mon.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
        if matches!(
            mon.get("transform").and_then(Value::as_i64),
            Some(1 | 3 | 5 | 7)
        ) {
            std::mem::swap(&mut w, &mut h);
        }
        let bounds = RectI::new((x * scale).round() as i32, (y * scale).round() as i32, w, h);
        let name = mon.get("name").and_then(Value::as_str).unwrap_or_default();
        let output = OutputRect {
            logical_x: x,
            logical_y: y,
            scale,
            scale_y: scale,
            bounds_phys: bounds,
        }
        .named(layout, name);
        monitor_scales.insert(name.to_string(), output);
        if let Some(id) = mon
            .get("activeWorkspace")
            .and_then(|ws| ws.get("id"))
            .and_then(Value::as_i64)
        {
            active_ws.insert(id, (output, false));
        }
        if let Some(id) = mon
            .get("specialWorkspace")
            .and_then(|ws| ws.get("id"))
            .and_then(Value::as_i64)
            && id != 0
        {
            active_ws.insert(id, (output, true));
        }
    }

    struct Ranked {
        special: bool,
        pinned: bool,
        floating: bool,
        focus_history: i64,
        entry: WindowEntry,
    }

    let mut ranked = Vec::new();
    for (idx, client) in clients_val.as_array()?.iter().enumerate() {
        if client.get("mapped").and_then(Value::as_bool) != Some(true)
            || client.get("hidden").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let Some(ws_id) = client
            .get("workspace")
            .and_then(|ws| ws.get("id"))
            .and_then(Value::as_i64)
        else {
            continue;
        };
        let Some(&(output, special)) = active_ws.get(&ws_id) else {
            continue;
        };
        let class = client
            .get("class")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let title = client
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if is_self_window(&class, &title) {
            continue;
        }
        let id = client
            .get("address")
            .and_then(Value::as_str)
            .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
            .unwrap_or(idx as u64 + 1);
        if excluded.contains(&(id as isize)) {
            continue;
        }
        let Some(at) = client.get("at").and_then(Value::as_array) else {
            continue;
        };
        let Some(size) = client.get("size").and_then(Value::as_array) else {
            continue;
        };
        if at.len() < 2 || size.len() < 2 {
            continue;
        }
        let (Some(lx), Some(ly)) = (at[0].as_f64(), at[1].as_f64()) else {
            continue;
        };
        let (Some(lw), Some(lh)) = (size[0].as_f64(), size[1].as_f64()) else {
            continue;
        };
        let pinned = client
            .get("pinned")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let floating = client
            .get("floating")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let focus_history = client
            .get("focusHistoryID")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX);
        let pid = client.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
        let process = if pid > 0 {
            format!("pid:{pid}")
        } else {
            class.clone()
        };
        let frame = [lx, ly, lw, lh];
        let outputs = if floating || pinned {
            monitor_scales.values().copied().collect::<Vec<_>>()
        } else {
            vec![output]
        };
        for part in outputs
            .into_iter()
            .filter_map(|out| out.part(frame, frame, None))
        {
            ranked.push(Ranked {
                special,
                pinned,
                floating,
                focus_history,
                entry: WindowEntry {
                    id,
                    rect: part.rect,
                    client_rect: part.client_rect,
                    buffer_rect: part.buffer_rect,
                    scale: part.scale,
                    pid,
                    process: process.clone(),
                    class: class.clone(),
                    title: title.clone(),
                },
            });
        }
    }

    ranked.sort_by(|a, b| {
        b.special
            .cmp(&a.special)
            .then_with(|| b.pinned.cmp(&a.pinned))
            .then_with(|| b.floating.cmp(&a.floating))
            .then_with(|| a.focus_history.cmp(&b.focus_history))
    });
    let mut top_layers = Vec::new();
    let mut bottom_layers = Vec::new();
    if let Some(raw_layers) = layers_json
        && let Ok(layers_val) = serde_json::from_str::<Value>(raw_layers)
        && let Some(obj) = layers_val.as_object()
    {
        let mut next_layer_id = 0xFFFF_0000_0000_0001u64;
        for (mon_name, entry) in obj {
            let Some(&output) = monitor_scales.get(mon_name) else {
                continue;
            };
            let Some(levels) = entry.get("levels").and_then(Value::as_object) else {
                continue;
            };
            for level_key in ["3", "2", "1"] {
                let Some(surfaces) = levels.get(level_key).and_then(Value::as_array) else {
                    continue;
                };
                for surface in surfaces {
                    let ns = surface
                        .get("namespace")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if ns.is_empty() || ns.to_ascii_lowercase().contains("irispick") {
                        continue;
                    }
                    let lx = surface.get("x").and_then(Value::as_f64).unwrap_or(0.0);
                    let ly = surface.get("y").and_then(Value::as_f64).unwrap_or(0.0);
                    let lw = surface.get("w").and_then(Value::as_f64).unwrap_or(0.0);
                    let lh = surface.get("h").and_then(Value::as_f64).unwrap_or(0.0);
                    let scale = output.scale;
                    let rect = output.project(lx, ly, lw, lh);
                    if rect.is_empty() {
                        continue;
                    }
                    let item = WindowEntry {
                        id: next_layer_id,
                        rect,
                        client_rect: rect,
                        buffer_rect: None,
                        scale,
                        pid: 0,
                        process: "layer-shell".into(),
                        class: ns.to_string(),
                        title: ns.to_string(),
                    };
                    next_layer_id += 1;
                    if level_key == "1" {
                        bottom_layers.push(item);
                    } else {
                        top_layers.push(item);
                    }
                }
            }
        }
    }
    let mut out = top_layers;
    out.extend(ranked.into_iter().map(|r| r.entry));
    out.extend(bottom_layers);
    Some(out)
}

// ---------------------------------------------------------------------------
// Sway / i3 IPC
// ---------------------------------------------------------------------------

fn sway_request(socket: &Path, msg_type: u32) -> Option<String> {
    const MAGIC: &[u8; 6] = b"i3-ipc";
    let mut stream = crate::wm::connect_ipc(socket)?;
    let mut header = [0u8; 14];
    header[..6].copy_from_slice(MAGIC);
    header[6..10].copy_from_slice(&0u32.to_ne_bytes());
    header[10..14].copy_from_slice(&msg_type.to_ne_bytes());
    stream.write_all(&header).ok()?;
    stream.flush().ok()?;
    stream.read_exact(&mut header).ok()?;
    if &header[..6] != MAGIC {
        return None;
    }
    let len = u32::from_ne_bytes([header[6], header[7], header[8], header[9]]) as usize;
    if len == 0 || len > 16 * 1024 * 1024 {
        return None;
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).ok()?;
    String::from_utf8(payload).ok()
}

fn query_sway_windows(
    socket: &Path,
    excluded: &[isize],
    layout: &[MonitorInfo],
) -> Option<Vec<WindowEntry>> {
    const GET_OUTPUTS: u32 = 3;
    const GET_TREE: u32 = 4;
    let outputs = sway_request(socket, GET_OUTPUTS)?;
    let tree = sway_request(socket, GET_TREE)?;
    parse_sway_tree(&outputs, &tree, layout, excluded)
}

#[derive(Default)]
struct SwayStack {
    floating: Vec<WindowEntry>,
    tiled: Vec<WindowEntry>,
    containers: Vec<WindowEntry>,
}

fn collect_sway_leaves(
    node: &Value,
    output: OutputRect,
    excluded: &[isize],
    in_floating: bool,
    layout: &[MonitorInfo],
    stack: &mut SwayStack,
) {
    let scale = output.scale;
    if let Some(floating_nodes) = node.get("floating_nodes").and_then(Value::as_array) {
        // Later floating nodes sit on top in Sway's stacking order.
        for child in floating_nodes.iter().rev() {
            collect_sway_leaves(child, output, excluded, true, layout, stack);
        }
    }
    let children = node.get("nodes").and_then(Value::as_array);
    let has_children = children.is_some_and(|c| !c.is_empty());
    if has_children {
        let node_type = node.get("type").and_then(Value::as_str).unwrap_or_default();
        if node_type == "con"
            && children.is_some_and(|c| c.len() > 1)
            && let Some(rect_obj) = node.get("rect")
        {
            let rx = rect_obj.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let ry = rect_obj.get("y").and_then(Value::as_f64).unwrap_or(0.0);
            let rw = rect_obj.get("width").and_then(Value::as_f64).unwrap_or(0.0);
            let rh = rect_obj
                .get("height")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let rect = output.project(rx, ry, rw, rh);
            if !rect.is_empty() {
                stack.containers.push(WindowEntry {
                    id: node.get("id").and_then(Value::as_u64).unwrap_or(0),
                    rect,
                    client_rect: rect,
                    buffer_rect: None,
                    scale,
                    pid: 0,
                    process: "sway-container".into(),
                    class: "container".into(),
                    title: node
                        .get("layout")
                        .and_then(Value::as_str)
                        .unwrap_or("container")
                        .to_string(),
                });
            }
        }
        if let Some(children) = children {
            for child in children {
                collect_sway_leaves(child, output, excluded, in_floating, layout, stack);
            }
        }
        return;
    }

    let node_type = node.get("type").and_then(Value::as_str).unwrap_or_default();
    if node_type != "con" && node_type != "floating_con" {
        return;
    }
    let id = node.get("id").and_then(Value::as_u64).unwrap_or(0);
    if excluded.contains(&(id as isize)) {
        return;
    }
    let class = node
        .get("app_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            node.get("window_properties")
                .and_then(|wp| wp.get("class"))
                .and_then(Value::as_str)
        })
        .unwrap_or_default()
        .to_string();
    let title = node
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if is_self_window(&class, &title) {
        return;
    }
    let Some(rect_obj) = node.get("rect") else {
        return;
    };
    let rx = rect_obj.get("x").and_then(Value::as_f64).unwrap_or(0.0);
    let ry = rect_obj.get("y").and_then(Value::as_f64).unwrap_or(0.0);
    let rw = rect_obj.get("width").and_then(Value::as_f64).unwrap_or(0.0);
    let rh = rect_obj
        .get("height")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let pid = node.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
    let frame = [rx, ry, rw, rh];
    let client = node
        .get("window_rect")
        .map(|r| {
            [
                rx + r["x"].as_f64().unwrap_or(0.0),
                ry + r["y"].as_f64().unwrap_or(0.0),
                r["width"].as_f64().unwrap_or(rw),
                r["height"].as_f64().unwrap_or(rh),
            ]
        })
        .unwrap_or(frame);
    let floating = in_floating || node_type == "floating_con";
    let mut push = |part: WindowPart| {
        let entries = if floating {
            &mut stack.floating
        } else {
            &mut stack.tiled
        };
        entries.push(WindowEntry {
            id,
            rect: part.rect,
            client_rect: part.client_rect,
            buffer_rect: part.buffer_rect,
            scale: part.scale,
            pid,
            process: if pid > 0 {
                format!("pid:{pid}")
            } else {
                class.clone()
            },
            class: class.clone(),
            title: title.clone(),
        });
    };
    if floating {
        window_parts(layout, scale, frame, client).for_each(push);
    } else if let Some(part) = output.part(frame, client, None) {
        push(part);
    }
}

fn parse_sway_tree(
    outputs_json: &str,
    tree_json: &str,
    layout: &[MonitorInfo],
    excluded: &[isize],
) -> Option<Vec<WindowEntry>> {
    let outputs_val: Value = serde_json::from_str(outputs_json).ok()?;
    let tree_val: Value = serde_json::from_str(tree_json).ok()?;

    let mut active_outputs: HashMap<String, (OutputRect, String)> = HashMap::new();
    let mut active_ws_names: HashSet<String> = HashSet::new();
    for out in outputs_val.as_array()? {
        if out.get("active").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let Some(name) = out.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(ws) = out.get("current_workspace").and_then(Value::as_str) else {
            continue;
        };
        let scale = out
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0);
        let output = layout
            .iter()
            .find(|m| m.device_name == name)
            .map(OutputRect::from_monitor)
            .unwrap_or_else(|| OutputRect::standalone(scale));
        active_outputs.insert(name.to_string(), (output, ws.to_string()));
        active_ws_names.insert(ws.to_string());
    }

    let mut stack = SwayStack::default();
    if let Some(output_nodes) = tree_val.get("nodes").and_then(Value::as_array) {
        for output_node in output_nodes {
            let out_name = output_node
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(&(output, ref active_ws)) = active_outputs.get(out_name) else {
                continue;
            };
            if let Some(workspaces) = output_node.get("nodes").and_then(Value::as_array) {
                for ws_node in workspaces {
                    let ws_name = ws_node
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if ws_name == active_ws.as_str() && active_ws_names.contains(ws_name) {
                        collect_sway_leaves(ws_node, output, excluded, false, layout, &mut stack);
                    }
                }
            }
        }
    }
    stack.floating.extend(stack.tiled);
    stack.floating.extend(stack.containers);
    Some(stack.floating)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secondary() -> MonitorInfo {
        let bounds = RectI::new(2560, 0, 3840, 2160);
        MonitorInfo {
            id: 1,
            device_name: "DP-1".into(),
            bounds_phys: bounds,
            work_phys: bounds,
            scale: 2.0,
            hdr: None,
            native_handle: 2,
            adapter_luid: 0,
        }
    }

    fn adjacent_monitors() -> [MonitorInfo; 2] {
        let mut left = secondary();
        left.device_name = "left".into();
        left.scale = 1.0;
        left.bounds_phys = RectI::new(-1920, 0, 1920, 1080);
        left.work_phys = left.bounds_phys;
        let mut right = secondary();
        right.bounds_phys = RectI::new(0, 0, 3840, 2160);
        right.work_phys = right.bounds_phys;
        [left, right]
    }

    #[test]
    fn spanning_window_uses_each_output_and_keeps_the_client_origin() {
        let items = [serde_json::json!({
            "id": 7, "class": "org.gnome.Nautilus", "title": "Files",
            "x": -120, "y": 20, "w": 200, "h": 300,
            "cx": -110, "cy": 40, "cw": 180, "ch": 260
        })];
        let layout = adjacent_monitors();
        let list = parse_gnome_windows(&items, &[], &layout);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].rect, RectI::new(-120, 20, 120, 300));
        assert_eq!(list[0].client_rect, RectI::new(-110, 40, 180, 260));
        assert_eq!(list[1].rect, RectI::new(0, 40, 160, 600));
        assert_eq!(list[1].client_rect, RectI::new(-220, 80, 360, 520));
        assert_eq!(list[1].scale, 2.0);
        assert!(!list[0].rect.contains(0, 60));
        assert!(list[1].rect.contains(0, 60));
        assert!(parse_gnome_windows(&items, &[7], &layout).is_empty());
    }

    #[test]
    fn spanning_window_keeps_the_unclipped_buffer_for_each_output() {
        let frame = [-120.0, 20.0, 200.0, 300.0];
        let buffer = [-145.0, -3.0, 250.0, 352.0];
        let layout = adjacent_monitors();
        let parts: Vec<_> =
            window_parts_with_buffer(&layout, 1.0, frame, frame, Some(buffer)).collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].rect, RectI::new(-120, 20, 120, 300));
        assert_eq!(parts[0].buffer_rect, Some(RectI::new(-145, -3, 250, 352)));
        assert_eq!(parts[1].rect, RectI::new(0, 40, 160, 600));
        assert_eq!(parts[1].buffer_rect, Some(RectI::new(-290, -6, 500, 704)));
    }

    #[test]
    fn sway_floating_client_offset_survives_the_output_boundary() {
        let outputs = r#"[{"name":"left","active":true,"current_workspace":"1","scale":1}]"#;
        let tree = r#"{"nodes":[{"name":"left","nodes":[{"name":"1","floating_nodes":[
            {"type":"floating_con","id":23,"app_id":"editor",
            "rect":{"x":-60,"y":10,"width":100,"height":200},
            "window_rect":{"x":5,"y":20,"width":90,"height":170}}
        ]}]}]}"#;
        let list = parse_sway_tree(outputs, tree, &adjacent_monitors(), &[]).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].rect, RectI::new(0, 20, 80, 400));
        assert_eq!(list[1].client_rect, RectI::new(-110, 60, 180, 340));
    }

    #[test]
    fn parses_gnome_extension_windows_and_client_rect() {
        let monitors = vec![MonitorInfo {
            id: 0,
            device_name: "DP-2".into(),
            bounds_phys: RectI::new(0, 0, 3840, 2160),
            work_phys: RectI::new(0, 0, 3840, 2160),
            scale: 2.0,
            hdr: None,
            native_handle: 1,
            adapter_luid: 0,
        }];
        let items = vec![
            serde_json::json!({
                "id": 7, "pid": 1234, "class": "org.gnome.Nautilus", "title": "Files",
                "x": 100.0, "y": 50.0, "w": 800.0, "h": 600.0,
                "cx": 110.0, "cy": 70.0, "cw": 780.0, "ch": 560.0, "scale": 2.0
            }),
            serde_json::json!({
                "id": 8, "pid": 999, "class": "io.github.irispick.IrisPick", "title": "IrisPick Overlay",
                "x": 0.0, "y": 0.0, "w": 1920.0, "h": 1080.0, "scale": 2.0
            }),
        ];
        let list = parse_gnome_windows(&items, &[], &monitors);
        assert_eq!(list.len(), 1);
        let win = &list[0];
        assert_eq!(win.pid, 1234);
        assert_eq!(win.rect, RectI::new(200, 100, 1600, 1200));
        assert_eq!(win.client_rect, RectI::new(220, 140, 1560, 1120));
        assert_eq!(win.scale, 2.0);
        assert_eq!(win.class, "org.gnome.Nautilus");
    }

    #[test]
    fn parses_niri_windows_with_z_order_clipping_and_self_exclusion() {
        let outputs = r#"{"Ok":{"Outputs":{
            "HDMI-A-1":{"logical":{"x":0,"y":0,"width":2560,"height":1440,"scale":1.0}},
            "DP-1":{"logical":{"x":2560,"y":0,"width":1920,"height":1080,"scale":2.0}}
        }}}"#;
        let workspaces = r#"{"Ok":{"Workspaces":[
            {"id":1,"output":"HDMI-A-1","is_active":true},
            {"id":2,"output":"DP-1","is_active":true},
            {"id":3,"output":"DP-1","is_active":false}
        ]}}"#;
        let windows = r#"{"Ok":{"Windows":[
            {"id":10,"title":"Browser","app_id":"firefox","pid":100,"workspace_id":2,"is_focused":false,"is_floating":false,"layout":{"tile_pos_in_workspace_view":[10.0,20.0],"window_offset_in_tile":[0.0,0.0],"window_size":[900,600]},"focus_timestamp":{"secs":10,"nanos":0}},
            {"id":11,"title":"Float","app_id":"kitty","pid":101,"workspace_id":2,"is_focused":true,"is_floating":true,"layout":{"tile_pos_in_workspace_view":[100.0,100.0],"window_offset_in_tile":[0.0,0.0],"window_size":[400,300]},"focus_timestamp":{"secs":20,"nanos":0}},
            {"id":12,"title":"HiddenWS","app_id":"emacs","pid":102,"workspace_id":3,"is_focused":false,"is_floating":false,"layout":{"tile_pos_in_workspace_view":[0.0,0.0],"window_offset_in_tile":[0.0,0.0],"window_size":[500,500]}},
            {"id":13,"title":"Offscreen","app_id":"term","pid":103,"workspace_id":1,"is_focused":false,"is_floating":false,"layout":{"tile_pos_in_workspace_view":null,"window_offset_in_tile":[0.0,0.0],"window_size":[500,500]}},
            {"id":14,"title":"IrisPick Overlay","app_id":"io.github.irispick.IrisPick.overlay","pid":104,"workspace_id":1,"is_focused":true,"is_floating":true,"layout":{"tile_pos_in_workspace_view":[0.0,0.0],"window_offset_in_tile":[0.0,0.0],"window_size":[2560,1440]}}
        ]}}"#;

        let list = parse_niri_windows(outputs, workspaces, windows, &[secondary()], &[]).unwrap();
        assert_eq!(list.len(), 2);
        // Floating window comes first and is scaled by DP-1 scale=2.0.
        assert_eq!(list[0].id, 11);
        assert_eq!(list[0].rect, RectI::new(2760, 200, 800, 600));
        assert_eq!(list[1].id, 10);
        assert_eq!(list[1].rect, RectI::new(2580, 40, 1800, 1200));
    }

    #[test]
    fn parses_hyprland_clients_filtering_hidden_and_sorting() {
        let monitors = r#"[
            {"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"activeWorkspace":{"id":1},"specialWorkspace":{"id":0}}
        ]"#;
        let clients = r#"[
            {"address":"0x1","mapped":true,"hidden":false,"at":[0,0],"size":[1280,1440],"workspace":{"id":1},"floating":false,"pinned":false,"focusHistoryID":1,"class":"kitty","title":"term","pid":10},
            {"address":"0x2","mapped":true,"hidden":false,"at":[200,200],"size":[600,400],"workspace":{"id":1},"floating":true,"pinned":false,"focusHistoryID":2,"class":"pavucontrol","title":"audio","pid":11},
            {"address":"0x3","mapped":true,"hidden":true,"at":[0,0],"size":[500,500],"workspace":{"id":1},"floating":false,"pinned":false,"focusHistoryID":0,"class":"hidden","title":"h","pid":12},
            {"address":"0x4","mapped":true,"hidden":false,"at":[0,0],"size":[500,500],"workspace":{"id":2},"floating":false,"pinned":false,"focusHistoryID":0,"class":"otherws","title":"o","pid":13}
        ]"#;

        let list = parse_hyprland_clients(monitors, clients, &[]).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].class, "pavucontrol");
        assert_eq!(list[1].class, "kitty");
    }

    #[test]
    fn parses_sway_tree_floating_before_tiled() {
        let outputs = r#"[
            {"name":"DP-1","active":true,"current_workspace":"1","scale":1.0}
        ]"#;
        let tree = r#"{"type":"root","nodes":[
            {"type":"output","name":"DP-1","nodes":[
                {"type":"workspace","name":"1","nodes":[
                    {"type":"con","id":20,"app_id":"foot","name":"shell","pid":50,"rect":{"x":0,"y":0,"width":1920,"height":1080},"nodes":[],"floating_nodes":[]}
                ],"floating_nodes":[
                    {"type":"floating_con","id":21,"app_id":"imv","name":"bottom","pid":51,"rect":{"x":100,"y":100,"width":400,"height":300},"nodes":[],"floating_nodes":[]},
                    {"type":"floating_con","id":22,"app_id":"mpv","name":"top","pid":52,"rect":{"x":150,"y":150,"width":400,"height":300},"nodes":[],"floating_nodes":[]}
                ]}
            ]}
        ]}"#;

        let list = parse_sway_tree(outputs, tree, &[], &[]).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, 22);
        assert_eq!(list[1].id, 21);
        assert_eq!(list[2].id, 20);
    }

    #[test]
    fn parses_hyprland_layers_around_windows() {
        let monitors = r#"[
            {"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"activeWorkspace":{"id":1},"specialWorkspace":{"id":0}}
        ]"#;
        let clients = r#"[
            {"address":"0x1","mapped":true,"hidden":false,"at":[0,30],"size":[1280,1410],"workspace":{"id":1},"floating":false,"pinned":false,"focusHistoryID":0,"class":"kitty","title":"term","pid":10}
        ]"#;
        let layers = r#"{
            "DP-1": {
                "levels": {
                    "0": [{"x":0,"y":0,"w":2560,"h":1440,"namespace":"swww-daemon"}],
                    "1": [{"x":20,"y":20,"w":300,"h":200,"namespace":"desktop-widget"}],
                    "2": [{"x":0,"y":0,"w":2560,"h":30,"namespace":"waybar"}],
                    "3": [{"x":100,"y":100,"w":400,"h":200,"namespace":"wofi"}]
                }
            }
        }"#;

        let list = parse_hyprland_scene(monitors, clients, Some(layers), &[], &[]).unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].class, "wofi");
        assert_eq!(list[1].class, "waybar");
        assert_eq!(list[2].class, "kitty");
        assert_eq!(list[3].class, "desktop-widget");
    }

    #[test]
    fn detects_niri_tiled_position_support() {
        let supported = r#"{"Ok":{"Windows":[
            {"id":1,"is_floating":false,"layout":{"tile_pos_in_workspace_view":[8.0,8.0],"window_size":[2544,1390]}}
        ]}}"#;
        assert_eq!(niri_tiled_positions_supported(supported), Some(true));

        let older_niri = r#"{"Ok":{"Windows":[
            {"id":1,"is_floating":false,"layout":{"tile_pos_in_workspace_view":null,"window_size":[1280,720]}},
            {"id":2,"is_floating":true,"layout":{"tile_pos_in_workspace_view":[120.0,80.0],"window_size":[400,300]}}
        ]}}"#;
        assert_eq!(niri_tiled_positions_supported(older_niri), Some(false));

        let floating_only = r#"{"Ok":{"Windows":[
            {"id":2,"is_floating":true,"layout":{"tile_pos_in_workspace_view":[120.0,80.0],"window_size":[400,300]}}
        ]}}"#;
        assert_eq!(niri_tiled_positions_supported(floating_only), None);
    }

    #[test]
    fn handles_hyprland_mixed_scale_bounds_and_negative_special_workspace() {
        let monitors = r#"[
            {"name":"HDMI-A-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":0,"activeWorkspace":{"id":1},"specialWorkspace":{"id":0}},
            {"name":"DP-1","x":2560,"y":0,"width":3840,"height":2160,"scale":2.0,"transform":0,"activeWorkspace":{"id":2},"specialWorkspace":{"id":-98}}
        ]"#;
        let clients = r#"[
            {"address":"0x1","mapped":true,"hidden":false,"at":[3600,100],"size":[800,600],"workspace":{"id":2},"floating":false,"pinned":false,"focusHistoryID":1,"class":"firefox","title":"web","pid":10},
            {"address":"0x2","mapped":true,"hidden":false,"at":[2700,200],"size":[500,400],"workspace":{"id":-98},"floating":true,"pinned":false,"focusHistoryID":0,"class":"scratchpad","title":"term","pid":11}
        ]"#;

        let list = parse_hyprland_scene(monitors, clients, None, &[secondary()], &[]).unwrap();
        assert_eq!(list.len(), 2);
        // Negative special workspace window ranks above tiled windows.
        assert_eq!(list[0].class, "scratchpad");
        assert_eq!(list[0].rect, RectI::new(2840, 400, 1000, 800));
        // Only the offset within the 2x monitor is scaled.
        assert_eq!(list[1].class, "firefox");
        assert_eq!(list[1].rect, RectI::new(4640, 200, 1600, 1200));
    }
}
