//! Native pin context menu for Linux.
//!
//! The in-window egui fallback is clipped to the pin window. On GNOME the
//! shipped shell extension presents a native Shell `PopupMenu`; on wlroots /
//! KWin Wayland compositors the menu is drawn into a compositor-managed
//! `zwlr_layer_shell_v1` overlay surface, so it extends past the pin and gets
//! pointer/keyboard grab semantics from the shell surface.

use iris_platform::{PinMenuAction, PinMenuResult};
use winit::dpi::PhysicalPosition;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::Window;

fn label(action: PinMenuAction) -> &'static str {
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

const ITEM_HEIGHT: f32 = 28.0;
const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 6.0;
const MIN_WIDTH: f32 = 220.0;
const FONT_PX: f32 = 14.0;

struct TextMask {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

/// Shared layout and CPU rasterizer for the menu surface. Geometry is kept
/// in logical surface units; masks are rasterized at `scale` physical px per
/// logical unit.
struct MenuLayout {
    masks: Vec<Option<TextMask>>,
    scale: u32,
    width: f32,
    height: f32,
}

impl MenuLayout {
    fn new(items: &[PinMenuAction], scale: u32) -> Self {
        let scale = scale.clamp(1, 4);
        let font_px = FONT_PX * scale as f32;
        let masks: Vec<Option<TextMask>> = items
            .iter()
            .map(|action| {
                iris_core::mask::rasterize_text_line(label(*action), font_px, false).map(
                    |(width, height, alpha)| TextMask {
                        width,
                        height,
                        alpha,
                    },
                )
            })
            .collect();
        let max_text = masks
            .iter()
            .flatten()
            .map(|mask| mask.width as f32 / scale as f32)
            .fold(0.0_f32, f32::max);
        let width = (max_text + PAD_X * 2.0).max(MIN_WIDTH).ceil();
        let height = (PAD_Y * 2.0 + ITEM_HEIGHT * items.len() as f32).ceil();
        Self {
            masks,
            scale,
            width,
            height,
        }
    }

    fn item_count(&self) -> usize {
        self.masks.len()
    }

    /// Item under a logical surface-local point, relative to the menu origin.
    fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || x > self.width || y < 0.0 || y > self.height {
            return None;
        }
        let row = ((y - PAD_Y) / ITEM_HEIGHT).floor();
        if row < 0.0 {
            return None;
        }
        let index = row as usize;
        (index < self.masks.len()).then_some(index)
    }

    /// Row height in logical units.
    fn row_top(&self, index: usize) -> f32 {
        PAD_Y + ITEM_HEIGHT * index as f32
    }

    /// Draw the menu into a premultiplied RGBA pixmap at `scale`.
    fn render(&self, hover: Option<usize>, pressed: Option<usize>, opaque: bool) -> Vec<u8> {
        let w = (self.width * self.scale as f32).ceil().max(1.0) as u32;
        let h = (self.height * self.scale as f32).ceil().max(1.0) as u32;
        let Some(mut pixmap) = tiny_skia::Pixmap::new(w, h) else {
            return Vec::new();
        };
        let alpha = if opaque { 255 } else { 245 };
        pixmap.fill(tiny_skia::Color::from_rgba8(28, 28, 30, alpha));
        let border = tiny_skia::Color::from_rgba8(76, 76, 82, 255);
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(border);
        let pw = w as f32;
        let ph = h as f32;
        if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, pw, 1.0) {
            pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
        }
        if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, ph - 1.0, pw, 1.0) {
            pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
        }
        if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, 1.0, ph) {
            pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
        }
        if let Some(rect) = tiny_skia::Rect::from_xywh(pw - 1.0, 0.0, 1.0, ph) {
            pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
        }

        for index in 0..self.masks.len() {
            if hover == Some(index) {
                let alpha = if pressed == Some(index) { 54 } else { 28 };
                let mut highlight = tiny_skia::Paint::default();
                highlight.set_color(tiny_skia::Color::from_rgba8(255, 255, 255, alpha));
                let top = (self.row_top(index) * self.scale as f32).round();
                let row_h = ITEM_HEIGHT * self.scale as f32;
                if let Some(rect) = tiny_skia::Rect::from_xywh(
                    4.0 * self.scale as f32,
                    top,
                    pw - 8.0 * self.scale as f32,
                    row_h,
                ) {
                    pixmap.fill_rect(rect, &highlight, tiny_skia::Transform::identity(), None);
                }
            }
            let Some(mask) = &self.masks[index] else {
                continue;
            };
            let x0 = (PAD_X * self.scale as f32).round() as i32;
            let row_top = self.row_top(index) * self.scale as f32;
            let row_h = ITEM_HEIGHT * self.scale as f32;
            let y0 = (row_top + (row_h - mask.height as f32) * 0.5).round() as i32;
            let data = pixmap.data_mut();
            for my in 0..mask.height as i32 {
                let y = y0 + my;
                if y < 0 || y >= h as i32 {
                    continue;
                }
                for mx in 0..mask.width as i32 {
                    let x = x0 + mx;
                    if x < 0 || x >= w as i32 {
                        continue;
                    }
                    let coverage = mask.alpha[(my as u32 * mask.width + mx as u32) as usize];
                    if coverage == 0 {
                        continue;
                    }
                    let off = ((y as u32 * w + x as u32) * 4) as usize;
                    blend_pixel(&mut data[off..off + 4], 235, 235, 238, coverage);
                }
            }
        }
        pixmap
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|px| [px[2], px[1], px[0], px[3]])
            .collect()
    }
}

fn blend_pixel(px: &mut [u8], r: u8, g: u8, b: u8, coverage: u8) {
    let a = (u32::from(coverage) * 255 + 127) / 255;
    let inv = 255 - a;
    let blend = |src: u8, dst: u8| ((u32::from(src) * a + u32::from(dst) * inv + 127) / 255) as u8;
    px[0] = blend(r, px[0]);
    px[1] = blend(g, px[1]);
    px[2] = blend(b, px[2]);
    px[3] = ((a * 255 + u32::from(px[3]) * inv + 127) / 255).min(255) as u8;
}

fn display_backend(window: &Window) -> Option<&'static str> {
    let handle = window.display_handle().ok()?;
    Some(match handle.as_raw() {
        RawDisplayHandle::Wayland(_) => "wayland",
        RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_) => "x11",
        _ => return None,
    })
}

pub(crate) fn show_pin_menu(
    window: &Window,
    position: PhysicalPosition<i32>,
    items: &[PinMenuAction],
) -> PinMenuResult {
    if items.is_empty() {
        return PinMenuResult::Cancelled;
    }
    let labels: Vec<String> = items
        .iter()
        .map(|action| iris_i18n::t(label(*action)).to_string())
        .collect();
    if !crate::is_x11() && crate::gnome_extension::is_gnome_session() {
        match crate::gnome_extension::show_pin_menu(&labels) {
            crate::gnome_extension::GnomeMenuOutcome::Selected(index) if index < items.len() => {
                return PinMenuResult::Selected(items[index]);
            }
            crate::gnome_extension::GnomeMenuOutcome::Cancelled => {
                return PinMenuResult::Cancelled;
            }
            _ => {}
        }
    }
    match display_backend(window) {
        Some("wayland") => match wayland::show_menu(window, items) {
            Some(result) => result,
            None => PinMenuResult::Unsupported,
        },
        Some("x11") => match x11::show_menu(window, position, items) {
            Some(result) => result,
            None => PinMenuResult::Unsupported,
        },
        _ => PinMenuResult::Unsupported,
    }
}

mod wayland {
    use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
    use std::time::{Duration, Instant};

    use iris_platform::{PinMenuAction, PinMenuResult};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    };
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
    use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
        Layer, ZwlrLayerShellV1,
    };
    use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
        self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1,
    };
    use winit::window::Window;

    use super::MenuLayout;

    const BTN_LEFT: u32 = 0x110;
    const BTN_RIGHT: u32 = 0x111;
    const KEY_ESC: u32 = 1;
    const KEY_ENTER: u32 = 28;
    const KEY_UP: u32 = 103;
    const KEY_DOWN: u32 = 108;
    const KEY_KP_ENTER: u32 = 96;

    struct Mapping {
        ptr: *mut u8,
        len: usize,
    }

    impl Mapping {
        fn as_mut_slice(&mut self) -> &mut [u8] {
            // SAFETY: `ptr`/`len` come from a live MAP_SHARED mmap held by `self`.
            unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
        }
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: matching the mmap in `create_shm_buffer`.
            unsafe {
                libc::munmap(self.ptr.cast(), self.len);
            }
        }
    }

    struct State {
        layout: MenuLayout,
        scale: u32,
        logical_size: (u32, u32),
        configured: bool,
        _compositor: Option<wl_compositor::WlCompositor>,
        _shm: Option<wl_shm::WlShm>,
        _layer_shell: Option<ZwlrLayerShellV1>,
        _seat: Option<wl_seat::WlSeat>,
        pointer: Option<wl_pointer::WlPointer>,
        keyboard: Option<wl_keyboard::WlKeyboard>,
        outputs: Vec<(u32, wl_output::WlOutput, Option<String>)>,
        surface: Option<wl_surface::WlSurface>,
        layer_surface: Option<ZwlrLayerSurfaceV1>,
        pool: Option<wl_shm_pool::WlShmPool>,
        buffer: Option<wl_buffer::WlBuffer>,
        mapping: Option<Mapping>,
        pointer_pos: Option<(f32, f32)>,
        origin: Option<(f32, f32)>,
        hover: Option<usize>,
        pressed: Option<usize>,
        selected: Option<usize>,
        cancelled: bool,
    }

    impl State {
        fn draw(&mut self, qh: &QueueHandle<Self>) {
            let Some(origin) = self.origin else {
                return;
            };
            let Some(buffer) = self.buffer.as_ref() else {
                return;
            };
            let Some(surface) = self.surface.as_ref() else {
                return;
            };
            let menu = self.layout.render(self.hover, self.pressed, false);
            let menu_w = (self.layout.width * self.scale as f32).ceil().max(1.0) as u32;
            let menu_h = (self.layout.height * self.scale as f32).ceil().max(1.0) as u32;
            let ox = (origin.0 * self.scale as f32).round() as i32;
            let oy = (origin.1 * self.scale as f32).round() as i32;
            let buf_w = self.logical_size.0 * self.scale;
            let buf_h = self.logical_size.1 * self.scale;
            let stride = buf_w as usize * 4;
            if let Some(mapping) = self.mapping.as_mut() {
                let dst = mapping.as_mut_slice();
                for row in 0..menu_h as i32 {
                    let y = oy + row;
                    if y < 0 || y >= buf_h as i32 {
                        continue;
                    }
                    let sx = ox.max(0);
                    let sy = row;
                    let w = (ox + menu_w as i32).min(buf_w as i32) - sx;
                    if w <= 0 {
                        continue;
                    }
                    let src_off = ((sy * menu_w as i32 + (sx - ox)) * 4) as usize;
                    let dst_off = (y as usize * stride) + sx as usize * 4;
                    let bytes = w as usize * 4;
                    dst[dst_off..dst_off + bytes].copy_from_slice(&menu[src_off..src_off + bytes]);
                }
            }
            let _ = qh;
            surface.attach(Some(buffer), 0, 0);
            surface.damage_buffer(
                ox.max(0),
                oy.max(0),
                menu_w.min(buf_w) as i32,
                menu_h.min(buf_h) as i32,
            );
            surface.commit();
        }

        fn update_hover(&mut self) {
            let hover = match (self.origin, self.pointer_pos) {
                (Some((ox, oy)), Some((px, py))) => self.layout.item_at(px - ox, py - oy),
                _ => None,
            };
            self.hover = hover;
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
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

    delegate_noop!(State: ignore wl_compositor::WlCompositor);
    delegate_noop!(State: ignore ZwlrLayerShellV1);
    delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
    delegate_noop!(State: ignore wl_buffer::WlBuffer);
    delegate_noop!(State: ignore wl_surface::WlSurface);

    impl Dispatch<wl_shm::WlShm, ()> for State {
        fn event(
            _state: &mut Self,
            _proxy: &wl_shm::WlShm,
            _event: wl_shm::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for State {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            event: wl_seat::Event,
            _data: &(),
            _conn: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities { capabilities } = event {
                let WEnum::Value(capabilities) = capabilities else {
                    return;
                };
                if capabilities.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                    state.pointer = Some(seat.get_pointer(qh, ()));
                }
                if capabilities.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none()
                {
                    state.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            }
        }
    }

    impl Dispatch<wl_output::WlOutput, u32> for State {
        fn event(
            state: &mut Self,
            _proxy: &wl_output::WlOutput,
            event: wl_output::Event,
            global_name: &u32,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            if let wl_output::Event::Name { name } = event
                && let Some(entry) = state
                    .outputs
                    .iter_mut()
                    .find(|(id, _, _)| id == global_name)
            {
                entry.2 = Some(name);
            }
        }
    }

    impl Dispatch<wl_pointer::WlPointer, ()> for State {
        fn event(
            state: &mut Self,
            _proxy: &wl_pointer::WlPointer,
            event: wl_pointer::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            match event {
                wl_pointer::Event::Enter {
                    surface_x,
                    surface_y,
                    ..
                }
                | wl_pointer::Event::Motion {
                    surface_x,
                    surface_y,
                    ..
                } => {
                    state.pointer_pos = Some((surface_x as f32, surface_y as f32));
                    state.update_hover();
                }
                wl_pointer::Event::Leave { .. } => {
                    state.hover = None;
                }
                wl_pointer::Event::Button {
                    button,
                    state: button_state,
                    ..
                } => {
                    let WEnum::Value(button_state) = button_state else {
                        return;
                    };
                    let pressed = button_state == wl_pointer::ButtonState::Pressed;
                    if pressed && button == BTN_RIGHT {
                        state.cancelled = true;
                    } else if button == BTN_LEFT {
                        if pressed {
                            state.update_hover();
                            if state.hover.is_some() {
                                state.pressed = state.hover;
                            } else {
                                state.cancelled = true;
                            }
                        } else if let Some(index) = state.pressed.take() {
                            if state.hover == Some(index) {
                                state.selected = Some(index);
                            } else {
                                state.cancelled = true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
        fn event(
            state: &mut Self,
            _proxy: &wl_keyboard::WlKeyboard,
            event: wl_keyboard::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            match event {
                wl_keyboard::Event::Keymap { fd, .. } => {
                    drop(fd);
                }
                wl_keyboard::Event::Key {
                    key,
                    state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                    ..
                } => match key {
                    KEY_ESC => state.cancelled = true,
                    KEY_ENTER | KEY_KP_ENTER => {
                        if let Some(index) = state.hover.or(state.pressed) {
                            state.selected = Some(index);
                        }
                    }
                    KEY_UP => {
                        let count = state.layout.item_count();
                        if count > 0 {
                            state.hover = Some(match state.hover {
                                Some(0) | None => count - 1,
                                Some(index) => index - 1,
                            });
                        }
                    }
                    KEY_DOWN => {
                        let count = state.layout.item_count();
                        if count > 0 {
                            state.hover = Some(match state.hover {
                                Some(index) if index + 1 < count => index + 1,
                                _ => 0,
                            });
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
        fn event(
            state: &mut Self,
            proxy: &ZwlrLayerSurfaceV1,
            event: zwlr_layer_surface_v1::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_layer_surface_v1::Event::Configure {
                    serial,
                    width,
                    height,
                } => {
                    proxy.ack_configure(serial);
                    if width > 0 && height > 0 {
                        state.logical_size = (width, height);
                    }
                    state.configured = true;
                }
                zwlr_layer_surface_v1::Event::Closed => {
                    state.cancelled = true;
                }
                _ => {}
            }
        }
    }

    fn create_shm_buffer(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<State>,
        width: u32,
        height: u32,
    ) -> Result<(wl_shm_pool::WlShmPool, wl_buffer::WlBuffer, Mapping), String> {
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| "menu buffer stride overflow".to_string())?;
        let len = stride
            .checked_mul(height)
            .ok_or_else(|| "menu buffer size overflow".to_string())? as usize;
        let name = c"irispick-pin-menu";
        // SAFETY: plain libc shm allocation; every fd/mapping is checked.
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            return Err(format!("memfd_create: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: raw_fd is a fresh owned descriptor.
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        if unsafe { libc::ftruncate(fd.as_raw_fd(), len as libc::off_t) } != 0 {
            return Err(format!("ftruncate: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: mmap over the freshly sized memfd.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!("mmap: {}", std::io::Error::last_os_error()));
        }
        let pool = shm.create_pool(fd.as_fd(), len as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
            qh,
            (),
        );
        Ok((
            pool,
            buffer,
            Mapping {
                ptr: ptr.cast(),
                len,
            },
        ))
    }

    fn wait_events(
        queue: &mut wayland_client::EventQueue<State>,
        state: &mut State,
        deadline: Instant,
    ) -> Result<bool, String> {
        queue
            .dispatch_pending(state)
            .map_err(|err| format!("dispatch: {err}"))?;
        queue.flush().map_err(|err| format!("flush: {err}"))?;
        if Instant::now() >= deadline {
            return Ok(false);
        }
        let Some(guard) = queue.prepare_read() else {
            return Ok(true);
        };
        let fd = queue.as_fd().as_raw_fd();
        let mut poll_fd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait_ms = remaining.as_millis().min(50) as i32;
        // SAFETY: single valid pollfd; timeout bounded.
        let ready = unsafe { libc::poll(&mut poll_fd, 1, wait_ms) };
        if ready > 0 {
            guard.read().map_err(|err| format!("read: {err}"))?;
            queue
                .dispatch_pending(state)
                .map_err(|err| format!("dispatch: {err}"))?;
        } else {
            drop(guard);
        }
        Ok(true)
    }

    fn cleanup(state: &mut State, conn: &Connection) {
        if let Some(buffer) = state.buffer.take() {
            buffer.destroy();
        }
        if let Some(pool) = state.pool.take() {
            pool.destroy();
        }
        state.mapping = None;
        if let Some(layer_surface) = state.layer_surface.take() {
            layer_surface.destroy();
        }
        if let Some(surface) = state.surface.take() {
            surface.destroy();
        }
        let _ = conn.flush();
    }

    pub(super) fn show_menu(window: &Window, items: &[PinMenuAction]) -> Option<PinMenuResult> {
        let scale = window.scale_factor().ceil().clamp(1.0, 4.0) as u32;
        let fallback = window
            .current_monitor()
            .map(|monitor| {
                let factor = monitor.scale_factor().max(0.5);
                let size = monitor.size();
                (
                    (f64::from(size.width) / factor).round().max(1.0) as u32,
                    (f64::from(size.height) / factor).round().max(1.0) as u32,
                )
            })
            .unwrap_or((1920, 1080));
        let layout = MenuLayout::new(items, scale);
        let conn = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=6, ()).ok()?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).ok()?;
        let layer_shell: ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ()).ok()?;
        let seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=7, ()).ok();
        let mut state = State {
            layout,
            scale,
            logical_size: fallback,
            configured: false,
            _compositor: Some(compositor.clone()),
            _shm: Some(shm.clone()),
            _layer_shell: Some(layer_shell.clone()),
            _seat: seat.clone(),
            pointer: None,
            keyboard: None,
            outputs: Vec::new(),
            surface: None,
            layer_surface: None,
            pool: None,
            buffer: None,
            mapping: None,
            pointer_pos: None,
            origin: None,
            hover: None,
            pressed: None,
            selected: None,
            cancelled: false,
        };
        globals.contents().with_list(|list| {
            for global in list {
                if global.interface == "wl_output" {
                    let version = global.version.min(4);
                    let output: wl_output::WlOutput =
                        globals
                            .registry()
                            .bind(global.name, version, &qh, global.name);
                    state.outputs.push((global.name, output, None));
                }
            }
        });
        // First roundtrip delivers seat capabilities, pointer/keyboard objects
        // and output names before the menu surface maps.
        if queue.roundtrip(&mut state).is_err() {
            return None;
        }
        state.pointer.as_ref()?;
        let monitor_name = window
            .current_monitor()
            .and_then(|monitor| monitor.name())
            .or_else(|| crate::display::monitor_at_pointer().map(|monitor| monitor.device_name));
        let target_output = state
            .outputs
            .iter()
            .find(|(_, _, name)| name.is_some() && name == &monitor_name)
            .or_else(|| state.outputs.first())
            .map(|(_, output, _)| output.clone());
        let surface = compositor.create_surface(&qh, ());
        let layer_surface = layer_shell.get_layer_surface(
            &surface,
            target_output.as_ref(),
            Layer::Overlay,
            "irispick-pin-menu".to_string(),
            &qh,
            (),
        );
        layer_surface.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
        layer_surface.set_exclusive_zone(-1);
        layer_surface.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        state.surface = Some(surface.clone());
        state.layer_surface = Some(layer_surface);
        surface.commit();

        let deadline = Instant::now() + Duration::from_millis(2500);
        while !state.configured && !state.cancelled && Instant::now() < deadline {
            if !wait_events(&mut queue, &mut state, deadline).ok()? {
                break;
            }
        }
        if !state.configured || state.cancelled {
            cleanup(&mut state, &conn);
            return None;
        }
        let buf_w = state.logical_size.0 * state.scale;
        let buf_h = state.logical_size.1 * state.scale;
        let Ok((pool, buffer, mapping)) = create_shm_buffer(&shm, &qh, buf_w, buf_h) else {
            cleanup(&mut state, &conn);
            return Some(PinMenuResult::Cancelled);
        };
        state.pool = Some(pool);
        state.buffer = Some(buffer.clone());
        state.mapping = Some(mapping);
        surface.set_buffer_scale(state.scale as i32);
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();

        let pointer_deadline = Instant::now() + Duration::from_millis(500);
        while state.pointer_pos.is_none() && !state.cancelled && Instant::now() < pointer_deadline {
            if !wait_events(&mut queue, &mut state, pointer_deadline).ok()? {
                break;
            }
        }
        let pointer = state.pointer_pos.unwrap_or((
            state.logical_size.0 as f32 * 0.5,
            state.logical_size.1 as f32 * 0.5,
        ));
        let menu_w = state.layout.width;
        let menu_h = state.layout.height;
        let mut x = pointer.0;
        let mut y = pointer.1;
        if x + menu_w > state.logical_size.0 as f32 {
            x -= menu_w;
        }
        if y + menu_h > state.logical_size.1 as f32 {
            y -= menu_h;
        }
        x = x.clamp(0.0, (state.logical_size.0 as f32 - menu_w).max(0.0));
        y = y.clamp(0.0, (state.logical_size.1 as f32 - menu_h).max(0.0));
        state.origin = Some((x, y));
        state.update_hover();
        state.draw(&qh);

        let menu_deadline = Instant::now() + Duration::from_secs(120);
        while state.selected.is_none() && !state.cancelled && Instant::now() < menu_deadline {
            let before_hover = state.hover;
            let before_pressed = state.pressed;
            if !wait_events(&mut queue, &mut state, menu_deadline).ok()? {
                break;
            }
            if state.hover != before_hover || state.pressed != before_pressed {
                state.draw(&qh);
            }
        }
        let result = state.selected.and_then(|index| items.get(index).copied());
        cleanup(&mut state, &conn);
        Some(match result {
            Some(action) => PinMenuResult::Selected(action),
            None => PinMenuResult::Cancelled,
        })
    }
}

mod x11 {
    use std::time::{Duration, Instant};

    use iris_platform::{PinMenuAction, PinMenuResult};
    use winit::dpi::PhysicalPosition;
    use winit::window::Window;
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{
        self, ConnectionExt, CreateGCAux, CreateWindowAux, EventMask, GrabMode, ImageFormat,
        InputFocus, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;

    use super::MenuLayout;

    const XK_ESCAPE: u32 = 0xff1b;
    const XK_RETURN: u32 = 0xff0d;
    const XK_KP_ENTER: u32 = 0xff8d;
    const XK_UP: u32 = 0xff52;
    const XK_DOWN: u32 = 0xff54;

    fn place(pointer: (i32, i32), size: (u32, u32), screen: (i32, i32)) -> (i16, i16) {
        let mut x = pointer.0;
        let mut y = pointer.1;
        if x + size.0 as i32 > screen.0 {
            x -= size.0 as i32;
        }
        if y + size.1 as i32 > screen.1 {
            y -= size.1 as i32;
        }
        let x = x.clamp(0, (screen.0 - size.0 as i32).max(0));
        let y = y.clamp(0, (screen.1 - size.1 as i32).max(0));
        (x as i16, y as i16)
    }

    struct GrabGuard<'a> {
        conn: &'a RustConnection,
        pointer: bool,
        keyboard: bool,
    }

    impl Drop for GrabGuard<'_> {
        fn drop(&mut self) {
            if self.keyboard {
                let _ = self.conn.ungrab_keyboard(x11rb::CURRENT_TIME);
            }
            if self.pointer {
                let _ = self.conn.ungrab_pointer(x11rb::CURRENT_TIME);
            }
            let _ = self.conn.flush();
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "X11 draw helper mirrors put_image parameters"
    )]
    fn put_menu(
        conn: &RustConnection,
        window: u32,
        gc: u32,
        layout: &MenuLayout,
        scale: u32,
        depth: u8,
        hover: Option<usize>,
        pressed: Option<usize>,
    ) {
        let image = layout.render(hover, pressed, true);
        let width = (layout.width * scale as f32).ceil().max(1.0) as u16;
        let height = (layout.height * scale as f32).ceil().max(1.0) as u16;
        if image.len() != usize::from(width) * usize::from(height) * 4 {
            return;
        }
        let _ = conn.put_image(
            ImageFormat::Z_PIXMAP,
            window,
            gc,
            width,
            height,
            0,
            0,
            0,
            depth,
            &image,
        );
        let _ = conn.flush();
    }

    pub(super) fn show_menu(
        window: &Window,
        position: PhysicalPosition<i32>,
        items: &[PinMenuAction],
    ) -> Option<PinMenuResult> {
        let (conn, screen_num) = x11rb::connect(None).ok()?;
        let setup = conn.setup();
        let screen = setup.roots.get(screen_num)?;
        let root = screen.root;
        let scale = window.scale_factor().round().clamp(1.0, 4.0) as u32;
        let layout = MenuLayout::new(items, scale);
        let width = (layout.width * scale as f32).ceil().max(1.0) as u16;
        let height = (layout.height * scale as f32).ceil().max(1.0) as u16;
        let screen_size = (
            i32::from(screen.width_in_pixels),
            i32::from(screen.height_in_pixels),
        );
        if screen.root_depth != 24 && screen.root_depth != 32 {
            return None;
        }
        let depth = screen.root_depth;
        let pointer = conn
            .query_pointer(root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| (i32::from(reply.root_x), i32::from(reply.root_y)))
            .unwrap_or((position.x, position.y));
        let (x, y) = place(pointer, (u32::from(width), u32::from(height)), screen_size);
        let win = conn.generate_id().ok()?;
        let aux = CreateWindowAux::new()
            .background_pixel(screen.black_pixel)
            .override_redirect(1)
            .event_mask(
                EventMask::EXPOSURE
                    | EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION
                    | EventMask::KEY_PRESS,
            );
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            win,
            root,
            x,
            y,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &aux,
        )
        .ok()?;
        let gc = conn.generate_id().ok()?;
        conn.create_gc(gc, win, &CreateGCAux::new().foreground(screen.black_pixel))
            .ok()?;

        let pointer_grab = conn
            .grab_pointer(
                false,
                win,
                EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                x11rb::NONE,
                x11rb::NONE,
                x11rb::CURRENT_TIME,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| reply.status == xproto::GrabStatus::SUCCESS);
        if !pointer_grab {
            let _ = conn.free_gc(gc);
            let _ = conn.destroy_window(win);
            let _ = conn.flush();
            return None;
        }
        let keyboard_grab = conn
            .grab_keyboard(
                false,
                win,
                x11rb::CURRENT_TIME,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| reply.status == xproto::GrabStatus::SUCCESS);
        let _grab = GrabGuard {
            conn: &conn,
            pointer: true,
            keyboard: keyboard_grab,
        };
        let _ = conn.map_window(win);
        let _ = conn.set_input_focus(InputFocus::POINTER_ROOT, win, x11rb::CURRENT_TIME);
        put_menu(&conn, win, gc, &layout, scale, depth, None, None);

        let setup = conn.setup();
        let min_key = setup.min_keycode;
        let max_key = setup.max_keycode;
        let key_count = usize::from(max_key - min_key) + 1;
        let keymap = conn
            .get_keyboard_mapping(min_key, key_count as u8)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        let keysym = |keycode: u8| -> Option<u32> {
            let map = keymap.as_ref()?;
            let per = usize::from(map.keysyms_per_keycode);
            if per == 0 || keycode < min_key || keycode > max_key {
                return None;
            }
            let index = (usize::from(keycode - min_key)) * per;
            map.keysyms.get(index).copied()
        };

        let mut hover = None;
        let mut pressed = None;
        let mut selected = None;
        let mut cancelled = false;
        let mut dirty = false;
        let deadline = Instant::now() + Duration::from_secs(120);
        while selected.is_none() && !cancelled && Instant::now() < deadline {
            loop {
                let event = match conn.poll_for_event() {
                    Ok(Some(event)) => event,
                    Ok(None) => break,
                    Err(_) => {
                        cancelled = true;
                        break;
                    }
                };
                match event {
                    Event::MotionNotify(ev) => {
                        let next = layout.item_at(
                            f32::from(ev.event_x) / scale as f32,
                            f32::from(ev.event_y) / scale as f32,
                        );
                        if next != hover {
                            hover = next;
                            dirty = true;
                        }
                    }
                    Event::ButtonPress(ev) => {
                        if ev.detail == 3 {
                            cancelled = true;
                        } else if ev.detail == 1 {
                            let next = layout.item_at(
                                f32::from(ev.event_x) / scale as f32,
                                f32::from(ev.event_y) / scale as f32,
                            );
                            hover = next;
                            if let Some(index) = next {
                                pressed = Some(index);
                            } else {
                                cancelled = true;
                            }
                            dirty = true;
                        }
                    }
                    Event::ButtonRelease(ev) if ev.detail == 1 => {
                        if let Some(index) = pressed.take() {
                            let inside = layout.item_at(
                                f32::from(ev.event_x) / scale as f32,
                                f32::from(ev.event_y) / scale as f32,
                            );
                            hover = inside;
                            if inside == Some(index) {
                                selected = Some(index);
                            } else {
                                cancelled = true;
                            }
                            dirty = true;
                        }
                    }
                    Event::KeyPress(ev) => match keysym(ev.detail) {
                        Some(XK_ESCAPE) => cancelled = true,
                        Some(XK_RETURN) | Some(XK_KP_ENTER) => {
                            if let Some(index) = hover.or(pressed) {
                                selected = Some(index);
                            }
                        }
                        Some(XK_UP) => {
                            let count = layout.item_count();
                            if count > 0 {
                                hover = Some(match hover {
                                    Some(0) | None => count - 1,
                                    Some(index) => index - 1,
                                });
                                dirty = true;
                            }
                        }
                        Some(XK_DOWN) => {
                            let count = layout.item_count();
                            if count > 0 {
                                hover = Some(match hover {
                                    Some(index) if index + 1 < count => index + 1,
                                    _ => 0,
                                });
                                dirty = true;
                            }
                        }
                        _ => {}
                    },
                    Event::Expose(_) => dirty = true,
                    _ => {}
                }
            }
            if dirty && selected.is_none() && !cancelled {
                put_menu(&conn, win, gc, &layout, scale, depth, hover, pressed);
                dirty = false;
            }
            if selected.is_none() && !cancelled {
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        drop(_grab);
        let _ = conn.free_gc(gc);
        let _ = conn.destroy_window(win);
        let _ = conn.flush();
        Some(match selected.and_then(|index| items.get(index).copied()) {
            Some(action) => PinMenuResult::Selected(action),
            None => PinMenuResult::Cancelled,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_layout_maps_rows_to_items() {
        let layout = MenuLayout::new(
            &[
                PinMenuAction::CopyImage,
                PinMenuAction::Lock,
                PinMenuAction::Close,
            ],
            1,
        );
        assert_eq!(layout.item_count(), 3);
        assert_eq!(layout.item_at(10.0, PAD_Y + 1.0), Some(0));
        assert_eq!(layout.item_at(10.0, PAD_Y + ITEM_HEIGHT + 1.0), Some(1));
        assert_eq!(
            layout.item_at(10.0, PAD_Y + ITEM_HEIGHT * 2.0 + 1.0),
            Some(2)
        );
        assert_eq!(layout.item_at(-1.0, PAD_Y + 1.0), None);
        assert_eq!(layout.item_at(10.0, 0.0), None);
        assert_eq!(layout.item_at(10.0, layout.height), None);
    }
}
