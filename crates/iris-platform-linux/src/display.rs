//! Wayland monitor enumeration using `wl_output`, `zxdg_output_v1`, and
//! optional `wp_color_manager_v1` HDR metadata.

use iris_core::frame::{HdrCaptureEncoding, HdrDisplayInfo, MonitorInfo};
use iris_core::geometry::RectI;
use wayland_client::protocol::wl_output::{self, Mode, Transform, WlOutput};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::color_management::v1::client::wp_color_management_output_v1::WpColorManagementOutputV1;
use wayland_protocols::wp::color_management::v1::client::wp_color_manager_v1::{
    Primaries, TransferFunction, WpColorManagerV1,
};
use wayland_protocols::wp::color_management::v1::client::wp_image_description_info_v1::{
    self, WpImageDescriptionInfoV1,
};
use wayland_protocols::wp::color_management::v1::client::wp_image_description_v1::{
    self, WpImageDescriptionV1,
};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::{self, ZxdgOutputV1};

mod kwin;
mod layout;
pub(crate) use layout::{logical_bounds, logical_to_physical, physical_to_logical, project_point};

#[derive(Default)]
struct ColorDescription {
    tf_named: Option<TransferFunction>,
    primaries_named: Option<Primaries>,
    luminances: Option<(u32, u32, u32)>,
    target_luminance: Option<(u32, u32)>,
    target_max_cll: Option<u32>,
    target_max_fall: Option<u32>,
}

/// A compositor can report the current HDR switch even when the display
/// description lacks the metadata needed to set up an HDR capture.
pub(crate) struct DisplayMode {
    pub connector: String,
    pub hdr_enabled: Option<bool>,
    pub reference_white: Option<u32>,
    pub peak: Option<f32>,
    pub has_hdr_metadata: bool,
}

fn reported_peak(
    luminances: Option<(u32, u32, u32)>,
    target_luminance: Option<(u32, u32)>,
    target_max_cll: Option<u32>,
) -> Option<f32> {
    [
        target_max_cll,
        target_luminance.map(|(_, max)| max),
        luminances.map(|(_, max, _)| max),
    ]
    .into_iter()
    .flatten()
    .find(|&value| value > 0)
    .map(|value| value as f32)
}

impl ColorDescription {
    fn display_mode(
        &self,
        connector: &str,
        kwin_hdr: Option<bool>,
        edid_peak: Option<f32>,
        has_hdr_metadata: bool,
    ) -> DisplayMode {
        let reference_white = self.luminances.map(|(_, _, r)| r).filter(|&r| r > 0);
        let peak = reported_peak(self.luminances, self.target_luminance, self.target_max_cll);
        let headroom = peak.zip(reference_white).map(|(p, w)| p > w as f32);
        // Consult only the active output description here. EDID and the
        // compositor's list of supported modes describe capabilities.
        let hdr_enabled = kwin_hdr.or(match (self.tf_named, self.primaries_named) {
            (Some(TransferFunction::St2084Pq | TransferFunction::Hlg), Some(Primaries::Bt2020)) => {
                Some(true)
            }
            (Some(TransferFunction::ExtLinear), Some(Primaries::Srgb)) => {
                headroom.filter(|&hdr| hdr)
            }
            (
                Some(TransferFunction::Srgb | TransferFunction::Gamma22 | TransferFunction::Bt1886),
                Some(Primaries::Srgb),
            ) if headroom != Some(true) => Some(false),
            _ => None,
        });
        // PQ's nominal 10,000 nit range is not a measured panel peak.
        let peak = edid_peak.or(peak.filter(|&p| p < 10_000.0));
        DisplayMode {
            connector: connector.to_owned(),
            hdr_enabled,
            reference_white,
            peak: peak.filter(|_| hdr_enabled == Some(true)),
            has_hdr_metadata,
        }
    }
}

#[derive(Default)]
struct OutputEntry {
    global_name: u32,
    wl_output: Option<WlOutput>,
    xdg_output: Option<ZxdgOutputV1>,
    cm_output: Option<WpColorManagementOutputV1>,
    img_desc: Option<WpImageDescriptionV1>,
    color: ColorDescription,
    name: Option<String>,
    phys_w: i32,
    phys_h: i32,
    swaps_axes: bool,
    wl_scale: i32,
    logical_x: i32,
    logical_y: i32,
    logical_w: i32,
    logical_h: i32,
    has_logical_pos: bool,
    has_logical_size: bool,
}

struct State {
    kwin: kwin::Outputs,
    outputs: Vec<OutputEntry>,
}

impl Dispatch<WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: wl_output::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(entry) = state
            .outputs
            .iter_mut()
            .find(|entry| entry.global_name == *global_name)
        else {
            return;
        };
        match event {
            wl_output::Event::Geometry {
                x, y, transform, ..
            } => {
                entry.swaps_axes = matches!(
                    transform,
                    WEnum::Value(
                        Transform::_90
                            | Transform::_270
                            | Transform::Flipped90
                            | Transform::Flipped270
                    )
                );
                // xdg-output, when present, supersedes the legacy position.
                if !entry.has_logical_pos {
                    entry.logical_x = x;
                    entry.logical_y = y;
                }
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let current = flags
                    .into_result()
                    .is_ok_and(|mode| mode.contains(Mode::Current));
                if current {
                    entry.phys_w = width;
                    entry.phys_h = height;
                }
            }
            wl_output::Event::Scale { factor } => {
                entry.wl_scale = factor.max(1);
            }
            wl_output::Event::Name { name } if !name.is_empty() => {
                entry.name = Some(name);
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore ZxdgOutputManagerV1);
delegate_noop!(State: ignore WpColorManagerV1);
delegate_noop!(State: ignore WpColorManagementOutputV1);

impl Dispatch<WpImageDescriptionV1, u32> for State {
    fn event(
        _state: &mut Self,
        proxy: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        global_name: &u32,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if matches!(
            event,
            wp_image_description_v1::Event::Ready { .. }
                | wp_image_description_v1::Event::Ready2 { .. }
        ) {
            proxy.get_information(qh, *global_name);
        }
    }
}

impl Dispatch<WpImageDescriptionInfoV1, u32> for State {
    fn event(
        state: &mut Self,
        _proxy: &WpImageDescriptionInfoV1,
        event: wp_image_description_info_v1::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(entry) = state
            .outputs
            .iter_mut()
            .find(|entry| entry.global_name == *global_name)
        else {
            return;
        };
        match event {
            wp_image_description_info_v1::Event::TfNamed {
                tf: WEnum::Value(tf),
            } => {
                entry.color.tf_named = Some(tf);
            }
            wp_image_description_info_v1::Event::PrimariesNamed {
                primaries: WEnum::Value(primaries),
            } => {
                entry.color.primaries_named = Some(primaries);
            }
            wp_image_description_info_v1::Event::Primaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                w_x,
                w_y,
            } => {
                // Named primaries are optional. Accept an exact standard
                // chromaticity set when the compositor only sends xy values.
                if entry.color.primaries_named.is_none() {
                    entry.color.primaries_named =
                        known_primaries([r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y]);
                }
            }
            wp_image_description_info_v1::Event::Luminances {
                min_lum,
                max_lum,
                reference_lum,
            } => {
                entry.color.luminances = Some((min_lum, max_lum, reference_lum));
            }
            wp_image_description_info_v1::Event::TargetLuminance { min_lum, max_lum } => {
                entry.color.target_luminance = Some((min_lum, max_lum));
            }
            wp_image_description_info_v1::Event::TargetMaxCll { max_cll } => {
                entry.color.target_max_cll = Some(max_cll);
            }
            wp_image_description_info_v1::Event::TargetMaxFall { max_fall } => {
                entry.color.target_max_fall = Some(max_fall);
            }
            _ => {}
        }
    }
}

/// Decode CTA-861 HDR Static Metadata desired-content luminance from EDID.
///
/// Windows DXGI exposes these as `MaxLuminance` / `MaxFullFrameLuminance`.
/// Wayland's PQ image description reports the 10,000-nit PQ container instead
/// of the panel's actual peak, so use the EDID values when present.
fn parse_edid_hdr_luminance(edid: &[u8]) -> Option<(f32, f32)> {
    const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
    if edid.len() < 128 || !edid.starts_with(&HEADER) {
        return None;
    }
    for block in edid.as_chunks::<128>().0.iter().skip(1) {
        if block[0] != 0x02 {
            continue;
        }
        let dtd_offset = block[2] as usize;
        if !(4..=127).contains(&dtd_offset) {
            continue;
        }
        let mut i = 4;
        while i < dtd_offset {
            let header = block[i];
            let tag = header >> 5;
            let len = (header & 0x1F) as usize;
            let start = i + 1;
            let Some(end) = start.checked_add(len).filter(|end| *end <= dtd_offset) else {
                break;
            };
            if tag == 7 && len >= 4 && block[start] == 0x06 {
                let body = &block[start + 1..end];
                let decode = |code: u8| -> f32 {
                    if code == 0 {
                        0.0
                    } else {
                        50.0 * 2.0_f32.powf(code as f32 / 32.0)
                    }
                };
                let max = decode(body.get(2).copied().unwrap_or(0));
                if max > 0.0 {
                    let full = decode(body.get(3).copied().unwrap_or(0));
                    return Some((max, if full > 0.0 { full } else { max }));
                }
            }
            i = end;
        }
    }
    None
}

/// Read the connector's EDID from DRM sysfs and decode HDR desired luminance.
fn read_drm_hdr_luminance(connector: &str) -> Option<(f32, f32)> {
    let suffix = format!("-{connector}");
    let entries = std::fs::read_dir("/sys/class/drm").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name != connector && !name.ends_with(&suffix) {
            continue;
        }
        let Ok(edid) = std::fs::read(entry.path().join("edid")) else {
            continue;
        };
        if let Some(luminance) = parse_edid_hdr_luminance(&edid) {
            return Some(luminance);
        }
    }
    None
}

fn known_primaries(xy: [i32; 8]) -> Option<Primaries> {
    // wp_image_description_info_v1 expresses CIE xy in millionths.
    const SRGB: [i32; 8] = [
        640000, 330000, 300000, 600000, 150000, 60000, 312700, 329000,
    ];
    const BT2020: [i32; 8] = [
        708000, 292000, 170000, 797000, 131000, 46000, 312700, 329000,
    ];
    match xy {
        SRGB => Some(Primaries::Srgb),
        BT2020 => Some(Primaries::Bt2020),
        _ => None,
    }
}

fn hdr_info_from_color_description(
    tf: Option<TransferFunction>,
    primaries: Option<Primaries>,
    luminances: Option<(u32, u32, u32)>,
    target_luminance: Option<(u32, u32)>,
    target_max_cll: Option<u32>,
    target_max_fall: Option<u32>,
    kwin_hdr: Option<bool>,
) -> Option<HdrDisplayInfo> {
    let ref_nits = luminances.map(|(_, _, r)| r as f32).filter(|v| *v > 0.0);
    let effective_max = reported_peak(luminances, target_luminance, target_max_cll);

    // The output HDR switch and the encoding of a captured frame are
    // independent. In particular Gamma 2.2 with wide primaries is also
    // possible on an SDR output. Only trust an explicit per-output switch.
    if kwin_hdr == Some(false) {
        return None;
    }
    let capture_encoding = match (tf, primaries) {
        (Some(TransferFunction::St2084Pq), Some(Primaries::Bt2020)) => HdrCaptureEncoding::PqBt2020,
        (Some(TransferFunction::ExtLinear), Some(Primaries::Srgb)) => {
            HdrCaptureEncoding::LinearSrgb
        }
        _ if kwin_hdr == Some(true) && ref_nits.is_some() && effective_max.is_some() => {
            HdrCaptureEncoding::Unspecified
        }
        _ => return None,
    };

    let sdr_white_nits = ref_nits.unwrap_or(203.0);
    let max_nits = effective_max.unwrap_or(1000.0).max(sdr_white_nits);
    let max_full_frame_nits = target_max_fall
        .filter(|v| *v > 0)
        .map(|v| v as f32)
        .unwrap_or(max_nits)
        .clamp(sdr_white_nits, max_nits);
    let min_nits = target_luminance
        .map(|(min, _)| min as f32 / 10_000.0)
        .or_else(|| luminances.map(|(min, _, _)| min as f32 / 10_000.0))
        .unwrap_or(0.0);

    Some(HdrDisplayInfo {
        max_nits,
        max_full_frame_nits,
        min_nits,
        sdr_white_nits,
        unit_nits: 80.0,
        capture_encoding,
    })
}

impl Dispatch<ZxdgOutputV1, u32> for State {
    fn event(
        state: &mut Self,
        _proxy: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(entry) = state
            .outputs
            .iter_mut()
            .find(|entry| entry.global_name == *global_name)
        else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                entry.logical_x = x;
                entry.logical_y = y;
                entry.has_logical_pos = true;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                entry.logical_w = width;
                entry.logical_h = height;
                entry.has_logical_size = true;
            }
            zxdg_output_v1::Event::Name { name } if !name.is_empty() => {
                entry.name = Some(name);
            }
            _ => {}
        }
    }
}

impl OutputEntry {
    fn geometry(&self) -> Option<(RectI, RectI, f32)> {
        let (width, height) = if self.swaps_axes {
            (self.phys_h, self.phys_w)
        } else {
            (self.phys_w, self.phys_h)
        };
        if width <= 0 || height <= 0 {
            return None;
        }
        let (lw, lh) = if self.has_logical_size && self.logical_w > 0 && self.logical_h > 0 {
            (self.logical_w, self.logical_h)
        } else {
            let scale = self.wl_scale.max(1) as f32;
            (
                (width as f32 / scale).round() as i32,
                (height as f32 / scale).round() as i32,
            )
        };
        let logical = RectI::new(self.logical_x, self.logical_y, lw.max(1), lh.max(1));
        let scale = (width as f32 / logical.w as f32).clamp(0.5, 4.0);
        Some((logical, RectI::new(0, 0, width, height), scale))
    }
}

fn query_wayland_monitors(mut modes: Option<&mut Vec<DisplayMode>>) -> Option<Vec<MonitorInfo>> {
    let deadline = crate::wayland::setup_deadline();
    let conn = crate::wayland::connect()
        .inspect_err(|err| log::warn!("Wayland display connection: {err}"))
        .ok()?;
    let (globals, mut queue) = crate::wayland::registry_queue_init::<State>(&conn, deadline)
        .inspect_err(|err| log::warn!("Wayland registry: {err}"))
        .ok()?;
    let qh = queue.handle();
    let mut state = State {
        kwin: kwin::Outputs::default(),
        outputs: Vec::new(),
    };

    let xdg_mgr: Option<ZxdgOutputManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
    let color_mgr: Option<WpColorManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    if color_mgr.is_some() || modes.is_some() {
        kwin::bind(&globals, &qh);
    }
    for global in globals.list() {
        if global.interface == "wl_output" {
            let version = global.version.min(4);
            let wl_output: WlOutput =
                globals
                    .registry()
                    .bind(global.name, version, &qh, global.name);
            let xdg_output = xdg_mgr
                .as_ref()
                .map(|mgr| mgr.get_xdg_output(&wl_output, &qh, global.name));
            let cm_output = color_mgr
                .as_ref()
                .map(|mgr| mgr.get_output(&wl_output, &qh, ()));
            let img_desc = cm_output
                .as_ref()
                .map(|out| out.get_image_description(&qh, global.name));
            state.outputs.push(OutputEntry {
                global_name: global.name,
                wl_output: Some(wl_output),
                xdg_output,
                cm_output,
                img_desc,
                wl_scale: 1,
                ..Default::default()
            });
        }
    }

    // The color description's ready event requests additional information.
    // Clean up all bound objects even if a sync times out on a reused display.
    let rounds = if color_mgr.is_some() { 3 } else { 2 };
    let ready = !state.outputs.is_empty()
        && (0..rounds).all(|_| {
            crate::wayland::roundtrip(&conn, &mut queue, &mut state, deadline)
                .inspect_err(|err| log::warn!("Wayland outputs: {err}"))
                .is_ok()
        });
    let mut outputs = Vec::with_capacity(state.outputs.len());
    for entry in state.outputs {
        let geometry = entry.geometry();
        if let Some(desc) = entry.img_desc {
            desc.destroy();
        }
        if let Some(cm) = entry.cm_output {
            cm.destroy();
        }
        if let Some(xdg) = entry.xdg_output {
            xdg.destroy();
        }
        if let Some(wl) = entry.wl_output
            && wl.version() >= 3
        {
            wl.release();
        }
        let Some((logical, bounds, scale)) = geometry.filter(|_| ready) else {
            continue;
        };
        let edid_hdr = if matches!(entry.color.tf_named, Some(TransferFunction::St2084Pq))
            && matches!(entry.color.primaries_named, Some(Primaries::Bt2020))
        {
            entry.name.as_deref().and_then(read_drm_hdr_luminance)
        } else {
            None
        };
        let kwin_hdr = state.kwin.hdr_enabled(entry.name.as_deref());
        let mut hdr = hdr_info_from_color_description(
            entry.color.tf_named,
            entry.color.primaries_named,
            entry.color.luminances,
            entry.color.target_luminance,
            entry.color.target_max_cll,
            entry.color.target_max_fall,
            kwin_hdr,
        );
        if let Some(h) = hdr.as_mut()
            && h.capture_encoding == HdrCaptureEncoding::PqBt2020
        {
            if let Some((max, full)) = edid_hdr {
                h.max_nits = max.max(h.sdr_white_nits);
                h.max_full_frame_nits = full.clamp(h.sdr_white_nits, h.max_nits);
                log::debug!(
                    "EDID HDR luminance for {}: max={:.1} nits full-frame={:.1} nits",
                    entry.name.as_deref().unwrap_or("?"),
                    h.max_nits,
                    h.max_full_frame_nits
                );
            } else if h.max_full_frame_nits >= 9999.0 {
                // The Wayland description only reports the 10,000-nit PQ
                // container when no panel-specific FALL metadata exists.
                h.max_full_frame_nits = 1000.0_f32.max(h.sdr_white_nits).min(h.max_nits);
            }
        }
        let index = outputs.len();
        let device_name = entry.name.unwrap_or_else(|| format!("wl-output-{index}"));
        if let Some(modes) = &mut modes {
            modes.push(entry.color.display_mode(
                &device_name,
                kwin_hdr,
                edid_hdr.map(|(peak, _)| peak),
                hdr.is_some(),
            ));
        }
        outputs.push((
            MonitorInfo {
                id: index as u32,
                device_name,
                bounds_phys: bounds,
                work_phys: bounds,
                scale,
                hdr,
                native_handle: entry.global_name as isize,
                adapter_luid: 0,
            },
            logical,
        ));
    }
    if let Some(mgr) = color_mgr {
        mgr.destroy();
    }
    if let Some(mgr) = xdg_mgr {
        mgr.destroy();
    }
    let _ = conn.flush();
    ready.then(|| layout::publish(outputs))
}

/// Logical (compositor-coordinate) size of the first Wayland output, or
/// `None` when no Wayland output could be queried. Used to clamp default
/// window sizes on fractional-scaling desktops, where winit exposes no
/// primary monitor and only an integer output scale.
pub fn wayland_logical_size() -> Option<(f64, f64)> {
    if crate::is_x11() {
        return None;
    }
    let monitors = query_wayland_monitors(None)?;
    let monitor = monitors.into_iter().next()?;
    if monitor.bounds_phys.w <= 0 || monitor.bounds_phys.h <= 0 {
        return None;
    }
    let logical = logical_bounds(&monitor);
    Some((f64::from(logical.w), f64::from(logical.h)))
}

/// Headless sessions have no real capture target.
pub fn monitors() -> Vec<MonitorInfo> {
    query_wayland_monitors(None).unwrap_or_default()
}

pub(crate) fn display_modes() -> Vec<DisplayMode> {
    let mut modes = Vec::new();
    query_wayland_monitors(Some(&mut modes));
    modes
}

/// Return the active/focused monitor via cursor position (Hyprland / KWin)
/// or compositor focused-output IPC (Niri, Hyprland, Sway/i3).
pub fn monitor_at_pointer() -> Option<MonitorInfo> {
    let list = monitors();
    if list.is_empty() {
        return None;
    }
    if let Some((cx, cy)) = crate::wm::cursor_position_for_monitors(&list)
        && let Some(hit) = list
            .iter()
            .find(|monitor| monitor.bounds_phys.contains(cx, cy))
            .cloned()
    {
        return Some(hit);
    }
    let focused_name = query_focused_output_name()?;
    list.into_iter()
        .find(|monitor| monitor.device_name == focused_name)
}

fn query_focused_output_name() -> Option<String> {
    if let Some(socket) = std::env::var_os("NIRI_SOCKET").filter(|v| !v.is_empty())
        && let Some(name) = query_niri_focused_output(std::path::Path::new(&socket))
    {
        return Some(name);
    }
    if let Some(sig) = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty()) {
        let sig = sig.to_string_lossy();
        let mut candidates = Vec::new();
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            candidates.push(
                std::path::PathBuf::from(runtime)
                    .join("hypr")
                    .join(sig.as_ref())
                    .join(".socket.sock"),
            );
        }
        candidates.push(
            std::path::PathBuf::from("/tmp/hypr")
                .join(sig.as_ref())
                .join(".socket.sock"),
        );
        for socket in candidates {
            if let Some(name) = query_hyprland_focused_output(&socket) {
                return Some(name);
            }
        }
    }
    if let Some(socket) = std::env::var_os("SWAYSOCK").filter(|v| !v.is_empty())
        && let Some(name) = query_sway_focused_output(std::path::Path::new(&socket))
    {
        return Some(name);
    }
    None
}

fn query_niri_focused_output(socket: &std::path::Path) -> Option<String> {
    use std::io::{BufRead, BufReader, Write};
    let mut stream = crate::wm::connect_ipc(socket)?;
    stream.write_all(b"\"FocusedOutput\"\n").ok()?;
    stream.flush().ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    parse_niri_focused_output(&line)
}

fn parse_niri_focused_output(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    value
        .get("Ok")?
        .get("FocusedOutput")?
        .get("name")?
        .as_str()
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
}

fn query_hyprland_focused_output(socket: &std::path::Path) -> Option<String> {
    use std::io::{Read, Write};
    let mut stream = crate::wm::connect_ipc(socket)?;
    stream.write_all(b"j/monitors").ok()?;
    stream.flush().ok()?;
    let mut body = String::new();
    stream.read_to_string(&mut body).ok()?;
    parse_focused_name_from_array(&body)
}

fn query_sway_focused_output(socket: &std::path::Path) -> Option<String> {
    use std::io::{Read, Write};
    const MAGIC: &[u8; 6] = b"i3-ipc";
    const GET_OUTPUTS: u32 = 3;
    let mut stream = crate::wm::connect_ipc(socket)?;
    let mut header = [0u8; 14];
    header[..6].copy_from_slice(MAGIC);
    header[6..10].copy_from_slice(&0u32.to_ne_bytes());
    header[10..14].copy_from_slice(&GET_OUTPUTS.to_ne_bytes());
    stream.write_all(&header).ok()?;
    stream.flush().ok()?;
    stream.read_exact(&mut header).ok()?;
    if &header[..6] != MAGIC {
        return None;
    }
    let len = u32::from_ne_bytes([header[6], header[7], header[8], header[9]]) as usize;
    if len == 0 || len > 4 * 1024 * 1024 {
        return None;
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).ok()?;
    let body = String::from_utf8(payload).ok()?;
    parse_focused_name_from_array(&body)
}

fn parse_focused_name_from_array(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    value.as_array()?.iter().find_map(|entry| {
        if entry.get("focused").and_then(serde_json::Value::as_bool) == Some(true) {
            entry
                .get("name")
                .and_then(serde_json::Value::as_str)
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned)
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_mode_uses_upright_size_before_computing_fractional_scale() {
        let output = OutputEntry {
            phys_w: 3840,
            phys_h: 2160,
            swaps_axes: true,
            has_logical_size: true,
            logical_x: -1440,
            logical_w: 1440,
            logical_h: 2560,
            ..Default::default()
        };
        assert_eq!(
            output.geometry(),
            Some((
                RectI::new(-1440, 0, 1440, 2560),
                RectI::new(0, 0, 2160, 3840),
                1.5
            ))
        );
        assert_eq!(OutputEntry::default().geometry(), None);
    }

    #[test]
    fn legacy_geometry_uses_mode_and_integer_scale_without_xdg_output() {
        let output = OutputEntry {
            phys_w: 3840,
            phys_h: 2160,
            wl_scale: 2,
            logical_x: 1920,
            logical_y: -120,
            ..Default::default()
        };
        assert_eq!(
            output.geometry(),
            Some((
                RectI::new(1920, -120, 1920, 1080),
                RectI::new(0, 0, 3840, 2160),
                2.0
            ))
        );
    }

    #[test]
    fn parses_niri_focused_output() {
        let json = r#"{"Ok":{"FocusedOutput":{"name":"DP-1","make":"Dell"}}}"#;
        assert_eq!(parse_niri_focused_output(json).as_deref(), Some("DP-1"));
        assert_eq!(
            parse_niri_focused_output(r#"{"Ok":{"FocusedOutput":null}}"#),
            None
        );
        assert_eq!(parse_niri_focused_output(r#"{"Err":"nope"}"#), None);
    }

    #[test]
    fn parses_hyprland_and_sway_focused_monitor() {
        let json = r#"[
            {"name":"HDMI-A-1","focused":false},
            {"name":"DP-1","focused":true}
        ]"#;
        assert_eq!(parse_focused_name_from_array(json).as_deref(), Some("DP-1"));
        assert_eq!(
            parse_focused_name_from_array(r#"[{"name":"HDMI-A-1","focused":false}]"#),
            None
        );
    }

    #[test]
    fn parses_edid_hdr_desired_luminance() {
        let mut edid = vec![0u8; 256];
        edid[..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
        let block = &mut edid[128..256];
        block[0] = 0x02;
        block[2] = 4 + 7;
        // CTA tag 7 (extended), length 6: HDR static metadata, SDR+PQ,
        // metadata type 1, 455.5-nit max and max-frame-average, min code 2.
        block[4] = (7 << 5) | 6;
        block[5..11].copy_from_slice(&[0x06, 0x05, 0x01, 0x66, 0x66, 0x02]);
        let (max, full) = parse_edid_hdr_luminance(&edid).unwrap();
        assert!((max - 455.515).abs() < 0.1, "max={max}");
        assert!((full - 455.515).abs() < 0.1, "full={full}");
        assert!(parse_edid_hdr_luminance(&edid[..64]).is_none());
    }

    #[test]
    fn display_mode_uses_the_current_switch_without_requiring_capture_metadata() {
        let unknown = ColorDescription::default();
        let status = unknown.display_mode("DP-2", Some(true), None, false);
        assert_eq!(status.hdr_enabled, Some(true));
        assert!(!status.has_hdr_metadata);
        assert_eq!((status.reference_white, status.peak), (None, None));
        let status = unknown.display_mode("DP-2", None, Some(456.0), false);
        assert_eq!((status.hdr_enabled, status.peak), (None, None));

        let mut color = ColorDescription {
            tf_named: Some(TransferFunction::Gamma22),
            primaries_named: Some(Primaries::Bt2020),
            luminances: Some((0, 456, 140)),
            ..Default::default()
        };
        assert_eq!(
            color.display_mode("DP-2", None, None, false).hdr_enabled,
            None
        );
        let status = color.display_mode("DP-2", Some(true), None, true);
        assert_eq!(status.hdr_enabled, Some(true));
        assert_eq!(
            (status.reference_white, status.peak),
            (Some(140), Some(456.0))
        );
        color.tf_named = Some(TransferFunction::St2084Pq);
        let disabled = color.display_mode("DP-2", Some(false), None, false);
        assert_eq!((disabled.hdr_enabled, disabled.peak), (Some(false), None));
    }

    #[test]
    fn active_wayland_color_description_distinguishes_hdr_sdr_and_unknown() {
        let mut color = ColorDescription {
            tf_named: Some(TransferFunction::St2084Pq),
            primaries_named: Some(Primaries::Bt2020),
            luminances: Some((50, 10_000, 203)),
            ..Default::default()
        };
        let status = color.display_mode("DP-1", None, None, true);
        assert_eq!(status.hdr_enabled, Some(true));
        assert_eq!(status.peak, None);
        let status = color.display_mode("DP-1", None, Some(455.515), true);
        assert_eq!(status.peak, Some(455.515));

        color.primaries_named = Some(Primaries::Srgb);
        color.tf_named = Some(TransferFunction::ExtLinear);
        color.luminances = None;
        assert_eq!(
            color.display_mode("DP-1", None, None, true).hdr_enabled,
            None
        );
        color.luminances = Some((0, 80, 80));
        color.target_luminance = Some((0, 600));
        assert_eq!(
            color.display_mode("DP-1", None, None, true).hdr_enabled,
            Some(true)
        );
        color.tf_named = Some(TransferFunction::Gamma22);
        assert_eq!(
            color.display_mode("DP-1", None, None, false).hdr_enabled,
            None
        );
        color.target_luminance = None;
        assert_eq!(
            color.display_mode("DP-1", None, None, false).hdr_enabled,
            Some(false)
        );
    }

    #[test]
    fn only_identified_srgb_primaries_allow_linear_scrgb() {
        let linear = |xy| {
            hdr_info_from_color_description(
                Some(TransferFunction::ExtLinear),
                known_primaries(xy),
                None,
                None,
                None,
                None,
                None,
            )
        };
        assert!(
            linear([
                640000, 330000, 300000, 600000, 150000, 60000, 312700, 329000
            ])
            .is_some()
        );
        assert!(
            linear([
                680000, 320000, 265000, 690000, 150000, 60000, 312700, 329000
            ])
            .is_none()
        );
        assert!(linear([0; 8]).is_none());
        assert_eq!(
            known_primaries([
                708000, 292000, 170000, 797000, 131000, 46000, 312700, 329000
            ]),
            Some(Primaries::Bt2020)
        );
    }

    #[test]
    fn kwin_gamma22_requires_an_active_hdr_output_and_preserves_reference_white() {
        let output = |enabled| {
            hdr_info_from_color_description(
                Some(TransferFunction::Gamma22),
                Some(Primaries::Bt2020),
                Some((0, 456, 140)),
                Some((50, 456)),
                Some(456),
                Some(456),
                enabled,
            )
        };
        assert!(output(None).is_none());
        assert!(output(Some(false)).is_none());
        let hdr = output(Some(true)).unwrap();
        assert_eq!(hdr.capture_encoding, HdrCaptureEncoding::Unspecified);
        assert_eq!(hdr.sdr_white_nits, 140.0);
        assert_eq!(hdr.max_nits, 456.0);
        assert_eq!(hdr.max_full_frame_nits, 456.0);
        assert_eq!(hdr.min_nits, 0.005);
        assert!(
            hdr_info_from_color_description(None, None, None, None, None, None, Some(true))
                .is_none()
        );
    }

    #[test]
    fn derives_hdr_metadata_from_color_description() {
        // Standard SDR gamma22 / sRGB returns None.
        assert!(
            hdr_info_from_color_description(
                Some(TransferFunction::Gamma22),
                Some(Primaries::Srgb),
                Some((2000, 80, 80)),
                Some((2000, 80)),
                None,
                None,
                None,
            )
            .is_none()
        );

        // PQ/BT.2020 is offered by GNOME ScreenCast and decoded to scRGB by
        // the native portal capture path.
        let pq = hdr_info_from_color_description(
            Some(TransferFunction::St2084Pq),
            Some(Primaries::Bt2020),
            Some((50, 10000, 203)),
            Some((50, 1000)),
            None,
            Some(600),
            None,
        )
        .unwrap();
        assert_eq!(pq.capture_encoding, HdrCaptureEncoding::PqBt2020);
        assert_eq!(pq.max_nits, 1000.0);
        assert_eq!(pq.max_full_frame_nits, 600.0);
        assert_eq!(pq.sdr_white_nits, 203.0);
        assert_eq!(pq.unit_nits, 80.0);
        assert!(
            hdr_info_from_color_description(
                Some(TransferFunction::Hlg),
                Some(Primaries::Bt2020),
                Some((50, 10000, 203)),
                Some((50, 1000)),
                None,
                Some(600),
                None,
            )
            .is_none()
        );
        assert!(
            hdr_info_from_color_description(
                Some(TransferFunction::ExtLinear),
                Some(Primaries::Bt2020),
                Some((0, 400, 100)),
                None,
                Some(800),
                None,
                None,
            )
            .is_none()
        );

        // Extended linear scRGB (sRGB/BT.709 primaries) returns populated metadata.
        let ext = hdr_info_from_color_description(
            Some(TransferFunction::ExtLinear),
            Some(Primaries::Srgb),
            Some((0, 400, 100)),
            None,
            Some(800),
            None,
            None,
        )
        .unwrap();
        assert_eq!(ext.max_nits, 800.0);
        assert_eq!(ext.max_full_frame_nits, 800.0);
        assert_eq!(ext.sdr_white_nits, 100.0);
        assert_eq!(ext.unit_nits, 80.0);
        assert_eq!(ext.capture_encoding, HdrCaptureEncoding::LinearSrgb);
    }
}
