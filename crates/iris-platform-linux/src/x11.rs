//! Native SDR capture and window snapshots for X11 sessions. The root drawable,
//! RandR monitor rectangles and pointer positions all use physical pixels.

use std::sync::Arc;

use iris_core::color::ColorState;
use iris_core::frame::{CapturedFrame, FrameFormat, MonitorInfo};
use iris_core::geometry::RectI;
use iris_platform::{Capture, CaptureError};
use x11rb::connection::Connection;
use x11rb::image::{BitsPerPixel, Image, ImageOrder, PixelLayout};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, GetPropertyReply, MapState, Screen, VisualClass, Visualtype,
    Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;

use crate::ui_detect::{WindowEntry, is_self_window};

pub(crate) struct X11Capture;

fn backend_error(error: impl std::fmt::Display) -> CaptureError {
    CaptureError::Backend(format!("X11: {error}"))
}

fn screen_bounds(screen: &Screen) -> RectI {
    RectI::new(
        0,
        0,
        screen.width_in_pixels.into(),
        screen.height_in_pixels.into(),
    )
}

fn scale_override(conn: &RustConnection) -> Option<f32> {
    let value = std::env::var("WINIT_X11_SCALE_FACTOR").unwrap_or_default();
    let scale = if value.is_empty() {
        x11rb::resource_manager::new_from_resource_manager(conn)
            .ok()??
            .get_string("Xft.dpi", "")?
            .parse::<f32>()
            .ok()?
            / 96.0
    } else {
        value.parse().ok()?
    };
    scale.is_finite().then(|| scale.clamp(0.5, 4.0))
}

fn output_list(conn: &RustConnection, screen: &Screen) -> Vec<MonitorInfo> {
    let bounds = screen_bounds(screen);
    let scale = scale_override(conn);
    let mut monitors = Vec::new();
    // GetMonitors was introduced with RandR 1.5. Older servers still expose
    // the real virtual desktop dimensions through the X11 screen setup.
    if let Ok(cookie) = conn.randr_query_version(1, 5)
        && let Ok(version) = cookie.reply()
        && (version.major_version, version.minor_version) >= (1, 5)
        && let Ok(cookie) = conn.randr_get_monitors(screen.root, true)
        && let Ok(mut reply) = cookie.reply()
    {
        reply.monitors.sort_by_key(|m| !m.primary);
        for m in reply.monitors {
            let rect = RectI::new(m.x.into(), m.y.into(), m.width.into(), m.height.into())
                .intersect(&bounds);
            if rect.is_empty() {
                continue;
            }
            let name = conn
                .get_atom_name(m.name)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|reply| String::from_utf8_lossy(&reply.name).into_owned())
                .unwrap_or_else(|| format!("X11-{}", m.name));
            let scale = scale.unwrap_or_else(|| {
                if m.width_in_millimeters == 0 || m.height_in_millimeters == 0 {
                    return 1.0;
                }
                let pixels = f32::from(m.width) * f32::from(m.height);
                let area_mm = m.width_in_millimeters as f32 * m.height_in_millimeters as f32;
                let dpi = (pixels / area_mm).sqrt() * 25.4;
                ((dpi / 96.0 * 12.0).round() / 12.0).clamp(1.0, 4.0)
            });
            monitors.push(MonitorInfo {
                id: m.name,
                device_name: name,
                bounds_phys: rect,
                work_phys: rect,
                scale,
                hdr: None,
                native_handle: m.outputs.first().copied().unwrap_or_default() as isize,
                adapter_luid: 0,
            });
        }
    }
    if monitors.is_empty() && !bounds.is_empty() {
        monitors.push(MonitorInfo {
            id: screen.root,
            device_name: "X11".into(),
            bounds_phys: bounds,
            work_phys: bounds,
            scale: scale.unwrap_or(1.0),
            hdr: None,
            native_handle: screen.root as isize,
            adapter_luid: 0,
        });
    }
    monitors
}

pub(crate) fn monitors() -> Vec<MonitorInfo> {
    let Ok((conn, screen)) = x11rb::connect(None) else {
        return Vec::new();
    };
    output_list(&conn, &conn.setup().roots[screen])
}

fn pointer(conn: &RustConnection, root: Window) -> Option<(i32, i32)> {
    let reply = conn.query_pointer(root).ok()?.reply().ok()?;
    reply
        .same_screen
        .then_some((reply.root_x.into(), reply.root_y.into()))
}

pub(crate) fn cursor_position() -> Option<(i32, i32)> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    pointer(&conn, conn.setup().roots[screen].root)
}

pub(crate) fn monitor_at_pointer() -> Option<MonitorInfo> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[screen];
    let outputs = output_list(&conn, screen);
    pointer(&conn, screen.root)
        .and_then(|(x, y)| outputs.iter().find(|m| m.bounds_phys.contains(x, y)))
        .or_else(|| outputs.first())
        .cloned()
}

fn bgra(image: &Image<'_>, visual: Visualtype) -> Result<Arc<[u8]>, CaptureError> {
    if visual.class != VisualClass::TRUE_COLOR {
        return Err(backend_error("capture requires a TrueColor visual"));
    }
    let size = usize::from(image.width()) * usize::from(image.height()) * 4;
    if image.bits_per_pixel() == BitsPerPixel::B32
        && image.byte_order() == ImageOrder::LsbFirst
        && (visual.red_mask, visual.green_mask, visual.blue_mask) == (0xff0000, 0xff00, 0xff)
    {
        let mut bytes = Arc::<[u8]>::from(&image.data()[..size]);
        for pixel in Arc::make_mut(&mut bytes).as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        return Ok(bytes);
    }

    // Image handles padded scanlines and server byte order. PixelLayout expands
    // the visual's channel masks, including RGB565 and 10-bit TrueColor.
    let layout = PixelLayout::from_visual_type(visual).map_err(backend_error)?;
    let mut bytes = Vec::with_capacity(size);
    for y in 0..image.height() {
        for x in 0..image.width() {
            let (r, g, b) = layout.decode(image.get_pixel(x, y));
            bytes.extend_from_slice(&[(b >> 8) as u8, (g >> 8) as u8, (r >> 8) as u8, 255]);
        }
    }
    Ok(bytes.into())
}

impl Capture for X11Capture {
    fn monitors(&self) -> Vec<MonitorInfo> {
        monitors()
    }

    fn monitor_at_pointer(&self) -> Option<MonitorInfo> {
        monitor_at_pointer()
    }

    fn capture(&self, monitor: &MonitorInfo, _shared: bool) -> Result<CapturedFrame, CaptureError> {
        let (conn, index) = x11rb::connect(None).map_err(backend_error)?;
        let screen = &conn.setup().roots[index];
        let rect = monitor.bounds_phys;
        if !screen_bounds(screen).contains_rect(rect)
            || !output_list(&conn, screen).iter().any(|current| {
                current.id == monitor.id
                    && current.bounds_phys == rect
                    && current.native_handle == monitor.native_handle
            })
        {
            return Err(CaptureError::NoMonitor);
        }
        let (image, id) = Image::get(
            &conn,
            screen.root,
            rect.x.try_into().map_err(backend_error)?,
            rect.y.try_into().map_err(backend_error)?,
            rect.w.try_into().map_err(backend_error)?,
            rect.h.try_into().map_err(backend_error)?,
        )
        .map_err(backend_error)?;
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|depth| &depth.visuals)
            .find(|visual| visual.visual_id == id)
            .ok_or_else(|| backend_error("GetImage returned an unknown visual"))?;
        let frame = CapturedFrame {
            width: rect.width_u32(),
            height: rect.height_u32(),
            stride: rect.w as usize * 4,
            format: FrameFormat::Bgra8Srgb,
            bytes: bgra(&image, *visual)?,
            shared: None,
            monitor: monitor.clone(),
            color_state: ColorState::SDR,
        };
        crate::service::record_capture("X11 GetImage", &frame);
        Ok(frame)
    }

    fn discard(&self) {}
    fn release_idle(&self) {}
}

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_CLIENT_LIST_STACKING,
        _NET_CURRENT_DESKTOP,
        _NET_WM_DESKTOP,
        _NET_WM_STATE,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_FRAME_EXTENTS,
        UTF8_STRING,
    }
}

fn first_cardinal(reply: &GetPropertyReply) -> Option<u32> {
    reply.value32()?.next()
}

fn outer_rect(client: RectI, extents: &[u32]) -> RectI {
    let [left, right, top, bottom] = extents else {
        return client;
    };
    // A client can supply arbitrary property values. Reject implausibly large
    // frame decorations before doing signed rectangle arithmetic.
    if extents.iter().any(|&value| value > u16::MAX.into()) {
        return client;
    }
    RectI::new(
        client.x - *left as i32,
        client.y - *top as i32,
        client.w + (*left + *right) as i32,
        client.h + (*top + *bottom) as i32,
    )
}

struct Snapshot<'a> {
    conn: &'a RustConnection,
    screen: &'a Screen,
    atoms: Atoms,
    desktop: Option<u32>,
}

impl Snapshot<'_> {
    fn entry(&self, id: Window) -> Option<WindowEntry> {
        let conn = self.conn;
        let atoms = &self.atoms;
        // Batch requests for each client. A window can disappear at any time.
        let property =
            |name, kind: AtomEnum, count| conn.get_property(false, id, name, kind, 0, count).ok();
        let attributes = conn.get_window_attributes(id).ok()?;
        let geometry = conn.get_geometry(id).ok()?;
        let position = conn
            .translate_coordinates(id, self.screen.root, 0, 0)
            .ok()?;
        let desktop = property(atoms._NET_WM_DESKTOP, AtomEnum::CARDINAL, 1)?;
        let state = property(atoms._NET_WM_STATE, AtomEnum::ATOM, 64)?;
        let kind = property(atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, 16)?;
        let pid = property(atoms._NET_WM_PID, AtomEnum::CARDINAL, 1)?;
        let extents = property(atoms._NET_FRAME_EXTENTS, AtomEnum::CARDINAL, 4)?;
        let class = property(AtomEnum::WM_CLASS.into(), AtomEnum::STRING, 256)?;
        let title = conn
            .get_property(false, id, atoms._NET_WM_NAME, atoms.UTF8_STRING, 0, 1024)
            .ok()?;

        let attributes = attributes.reply().ok()?;
        if attributes.map_state != MapState::VIEWABLE || attributes.class == WindowClass::INPUT_ONLY
        {
            return None;
        }
        if let (Some(current), Some(owner)) = (self.desktop, first_cardinal(&desktop.reply().ok()?))
            && owner != current
            && owner != u32::MAX
        {
            return None;
        }
        if state
            .reply()
            .ok()?
            .value32()
            .is_some_and(|mut states| states.any(|v| v == atoms._NET_WM_STATE_HIDDEN))
            || kind
                .reply()
                .ok()?
                .value32()
                .is_some_and(|mut kinds| kinds.any(|v| v == atoms._NET_WM_WINDOW_TYPE_DESKTOP))
        {
            return None;
        }
        let pid = first_cardinal(&pid.reply().ok()?).unwrap_or_default();
        let class = class.reply().ok()?.value;
        let class = class
            .split(|&b| b == 0)
            .rfind(|part| !part.is_empty())
            .unwrap_or_default();
        let class = String::from_utf8_lossy(class).into_owned();
        let mut title = title.reply().ok()?.value;
        if title.is_empty() {
            title = property(AtomEnum::WM_NAME.into(), AtomEnum::STRING, 1024)?
                .reply()
                .ok()?
                .value;
        }
        let title = String::from_utf8_lossy(&title).into_owned();
        if pid == std::process::id() || is_self_window(&class, &title) {
            return None;
        }
        let geometry = geometry.reply().ok()?;
        let position = position.reply().ok()?;
        let client_rect = RectI::new(
            position.dst_x.into(),
            position.dst_y.into(),
            geometry.width.into(),
            geometry.height.into(),
        );
        let extents = extents
            .reply()
            .ok()?
            .value32()
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        let rect = outer_rect(client_rect, &extents).intersect(&screen_bounds(self.screen));
        if rect.is_empty() {
            return None;
        }
        Some(WindowEntry {
            id: id.into(),
            rect,
            client_rect,
            buffer_rect: None,
            scale: 1.0,
            pid,
            process: if pid > 0 {
                format!("pid:{pid}")
            } else {
                class.clone()
            },
            class,
            title,
        })
    }
}

pub(crate) fn windows(excluded: &[isize]) -> Vec<WindowEntry> {
    let Ok((conn, screen)) = x11rb::connect(None) else {
        return Vec::new();
    };
    let screen = &conn.setup().roots[screen];
    let Some(atoms) = Atoms::new(&conn)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
    else {
        return Vec::new();
    };
    let root_property = |name, kind: AtomEnum, count| {
        conn.get_property(false, screen.root, name, kind, 0, count)
            .ok()?
            .reply()
            .ok()
    };
    let desktop = root_property(atoms._NET_CURRENT_DESKTOP, AtomEnum::CARDINAL, 1)
        .as_ref()
        .and_then(first_cardinal);
    // EWMH and QueryTree both list windows from bottom to top. The detector
    // picks the first rectangle containing the pointer, so reverse the order.
    let ids = root_property(atoms._NET_CLIENT_LIST_STACKING, AtomEnum::WINDOW, 65536)
        .and_then(|reply| Some(reply.value32()?.collect::<Vec<_>>()))
        .or_else(|| Some(conn.query_tree(screen.root).ok()?.reply().ok()?.children))
        .unwrap_or_default();
    let snapshot = Snapshot {
        conn: &conn,
        screen,
        atoms,
        desktop,
    };
    ids.into_iter()
        .rev()
        .filter(|id| !excluded.contains(&(*id as isize)))
        .filter_map(|id| snapshot.entry(id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::image::ScanlinePad;

    fn rgb_visual() -> Visualtype {
        Visualtype {
            class: VisualClass::TRUE_COLOR,
            red_mask: 0xff0000,
            green_mask: 0xff00,
            blue_mask: 0xff,
            ..Default::default()
        }
    }

    #[test]
    fn packed_bgrx_is_opaque() {
        let image = Image::new(
            2,
            1,
            ScanlinePad::Pad32,
            24,
            BitsPerPixel::B32,
            ImageOrder::LsbFirst,
            vec![1, 2, 3, 0, 4, 5, 6, 77].into(),
        )
        .unwrap();
        assert_eq!(
            &*bgra(&image, rgb_visual()).unwrap(),
            &[1, 2, 3, 255, 4, 5, 6, 255]
        );
    }

    #[test]
    fn padded_msb_rows_and_565_decode_using_server_layout() {
        let image = Image::new(
            1,
            2,
            ScanlinePad::Pad32,
            24,
            BitsPerPixel::B24,
            ImageOrder::MsbFirst,
            vec![1, 2, 3, 0xee, 4, 5, 6, 0xff].into(),
        )
        .unwrap();
        assert_eq!(
            &*bgra(&image, rgb_visual()).unwrap(),
            &[3, 2, 1, 255, 6, 5, 4, 255]
        );

        let image = Image::new(
            2,
            1,
            ScanlinePad::Pad32,
            16,
            BitsPerPixel::B16,
            ImageOrder::LsbFirst,
            vec![0xe0, 0x07, 0x00, 0xf8].into(),
        )
        .unwrap();
        let visual = Visualtype {
            red_mask: 0xf800,
            green_mask: 0x07e0,
            blue_mask: 0x001f,
            ..rgb_visual()
        };
        assert_eq!(
            &*bgra(&image, visual).unwrap(),
            &[0, 255, 0, 255, 0, 0, 255, 255]
        );
        assert!(bgra(&image, Visualtype::default()).is_err());
    }

    #[test]
    fn window_extents_use_ewmh_order_and_ignore_invalid_values() {
        let client = RectI::new(20, 30, 100, 60);
        assert_eq!(
            outer_rect(client, &[1, 2, 20, 4]),
            RectI::new(19, 10, 103, 84)
        );
        assert_eq!(outer_rect(client, &[]), client);
        assert_eq!(outer_rect(client, &[0, u32::MAX, 0, 0]), client);
    }
}
