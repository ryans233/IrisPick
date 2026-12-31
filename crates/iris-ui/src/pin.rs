//! Pinned windows: a floating image or a selectable text snippet.
//!
//! The content is egui-only. Native window gestures (drag, resize, opacity,
//! passthrough, window level) go through [`WindowOps`] from the platform seam,
//! so this module never touches an OS or GPU crate.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use egui::{
    Button, Color32, ColorImage, Context, FontId, Frame, FullOutput, Margin, Pos2, Rect, RichText,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, pos2, vec2,
};
use iris_config::save::{SaveAfter, SaveContext, SaveSettings, expand};
use iris_core::export::{SaveFormat, encode_image};
use iris_core::geometry::{RectF, RectI};
use iris_core::pin::{
    PinImage, brightness, encode_png, flip, grayscale, invert, pin_image_padding_px, rotate_90,
};
use iris_platform::{PinMenuAction, PinMenuResult, Platform};
use iris_render_api::SimpleUi;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key, NamedKey};
use winit::window::{ResizeDirection, Window};

/// What the pin shows. The image variant is the *original* pixels; processing
/// only mutates the working copy held inside [`PinUi`].
#[derive(Clone)]
pub enum PinSource {
    Image(PinImage),
    Text(String),
}

#[derive(Clone, Copy)]
enum ImageOp {
    RotateRight,
    RotateLeft,
    FlipHorizontal,
    FlipVertical,
    Grayscale,
    Invert,
    Brighten,
    Darken,
    Reset,
}

const DOUBLE_CLICK_MS: u64 = 400;

/// `0` means unlimited (wrap with the window instead of an explicit width).
fn text_max_width(width: f32) -> f32 {
    if width > 0.0 { width.max(64.0) } else { 0.0 }
}

const DOUBLE_CLICK_PT: f32 = 6.0;
const EDGE_PT: f32 = 8.0;
const DRAG_THRESHOLD_PT: f32 = 4.0;
const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 8.0;
static NEXT_PIN_ID: AtomicU64 = AtomicU64::new(1);

fn full_uv() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}

// A compositor may round the requested window size to whole logical units.
// Absorb the rounding in the trailing border so the first image pixel stays
// at the selection origin and the texture keeps its original sampling grid.
fn native_image_fits(window_px: Vec2, image_px: Vec2, scale: f32) -> bool {
    let delta = window_px - image_px - Vec2::splat(pin_image_padding_px(scale));
    delta.abs().max_elem() <= (scale * 0.5).round()
}

fn image_fit(size: PhysicalSize<u32>, image: &PinImage, scale: f32) -> f32 {
    let window = vec2(size.width as f32, size.height as f32);
    let pixels = vec2(image.width.max(1) as f32, image.height.max(1) as f32);
    if native_image_fits(window, pixels, scale) {
        return 1.0;
    }
    let inner = window - Vec2::splat(pin_image_padding_px(scale));
    (inner.max(Vec2::splat(1.0)) / pixels).min_elem()
}

fn image_rect(bounds: Rect, pixels: Vec2, scale: f32, fit: f32, pan: Vec2) -> Rect {
    let size = pixels * (fit / scale);
    if fit == 1.0 && native_image_fits((bounds.size() * scale).round(), pixels, scale) {
        let inset = Vec2::splat(pin_image_padding_px(scale) * 0.5 / scale);
        Rect::from_min_size(bounds.min + inset + pan, size)
    } else {
        Rect::from_center_size(bounds.center() + pan, size)
    }
}

/// Keep the buffer exactly `width * height * 4` bytes so texture upload can
/// never panic on a malformed or empty source image.
fn normalize_rgba(image: &mut PinImage) {
    let needed = (image.width as usize)
        .saturating_mul(image.height as usize)
        .saturating_mul(4);
    image.rgba.resize(needed, 0);
}

fn clone_image(image: &PinImage) -> PinImage {
    PinImage {
        width: image.width,
        height: image.height,
        rgba: image.rgba.clone(),
    }
}

fn apply_image_op(image: &PinImage, op: ImageOp) -> PinImage {
    match op {
        ImageOp::RotateRight => rotate_90(image, true),
        ImageOp::RotateLeft => rotate_90(image, false),
        ImageOp::FlipHorizontal => flip(image, true),
        ImageOp::FlipVertical => flip(image, false),
        ImageOp::Grayscale => grayscale(image),
        ImageOp::Invert => invert(image),
        ImageOp::Brighten => brightness(image, 10),
        ImageOp::Darken => brightness(image, -10),
        ImageOp::Reset => image.clone(),
    }
}

fn clamp_uv(rect: Rect) -> Rect {
    let w = rect.width().clamp(0.01, 1.0);
    let h = rect.height().clamp(0.01, 1.0);
    Rect::from_min_size(
        pos2(
            rect.min.x.clamp(0.0, 1.0 - w),
            rect.min.y.clamp(0.0, 1.0 - h),
        ),
        vec2(w, h),
    )
}

/// One floating pin. Construct it from the original bytes; all edits stay in
/// this instance so a second pin from the same source is unaffected.
pub struct PinUi {
    source: PinSource,
    id_salt: u64,
    platform: Platform,
    /// Save policy shared with the overlay and updated by the settings page.
    save: SaveSettings,
    /// Local UTC offset from the platform seam, for save time templates.
    local_offset_secs: i32,
    is_image: bool,
    image: Option<PinImage>,
    texture: Option<TextureHandle>,
    opacity: f32,
    passthrough_opacity: f32,
    opacity_dirty: bool,
    max_text_width: f32,
    zoom: f32,
    pan: Vec2,
    thumbnail: bool,
    region: Rect,
    plain_text: bool,
    locked: bool,
    topmost: bool,
    passthrough: bool,
    close_requested: bool,
    ignore_next_escape: bool,
    menu_open: bool,
    /// `Some(original)` while the in-window fallback menu lists formats.
    save_format_menu: Option<bool>,
    menu_pos: Pos2,
    menu_rect: Option<Rect>,
    bar_grip: Option<Rect>,
    bar_region: Option<RectI>,
    applied_region: Option<RectI>,
    view_rect: Option<Rect>,
    text_rect: Option<Rect>,
    native_handle: Option<isize>,
    pending_topmost: Option<bool>,
    pending_passthrough: Option<bool>,
    pending_zoom_reset: bool,
    cursor: Pos2,
    ctrl_down: bool,
    super_down: bool,
    shift_down: bool,
    alt_down: bool,
    last_left_click: Option<(Instant, Pos2)>,
    right_start: Option<Pos2>,
    select_rect: Option<(Pos2, Pos2)>,
    region_drag: Option<(Pos2, Rect)>,
    status: Option<(String, Instant)>,
    /// Fit factor of the window at first paint. Zoom resizes the native
    /// window around it so the image is really scaled, not just overdrawn.
    base_fit: f32,
    base_ready: bool,
    native_cursor: Option<PhysicalPosition<i32>>,
}

impl PinUi {
    pub fn new(
        source: PinSource,
        platform: Platform,
        save: SaveSettings,
        local_offset_secs: i32,
        opacity: f32,
        max_text_width: f32,
        passthrough_opacity: f32,
    ) -> Self {
        let source = match source {
            PinSource::Image(mut image) => {
                normalize_rgba(&mut image);
                PinSource::Image(image)
            }
            other => other,
        };
        let is_image = matches!(source, PinSource::Image(_));
        let image = match &source {
            PinSource::Image(image) => Some(clone_image(image)),
            PinSource::Text(_) => None,
        };
        Self {
            source,
            id_salt: NEXT_PIN_ID.fetch_add(1, Ordering::Relaxed),
            platform,
            save,
            local_offset_secs,
            is_image,
            image,
            texture: None,
            opacity: opacity.clamp(0.1, 1.0),
            opacity_dirty: true,
            passthrough_opacity: passthrough_opacity.clamp(0.1, 1.0),
            max_text_width: text_max_width(max_text_width),
            zoom: 1.0,
            pan: Vec2::ZERO,
            thumbnail: false,
            region: full_uv(),
            plain_text: false,
            locked: false,
            // The app creates pin windows with WindowLevel::AlwaysOnTop.
            topmost: true,
            passthrough: false,
            close_requested: false,
            ignore_next_escape: false,
            menu_open: false,
            save_format_menu: None,
            menu_pos: pos2(12.0, 12.0),
            menu_rect: None,
            bar_grip: None,
            bar_region: None,
            applied_region: None,
            view_rect: None,
            text_rect: None,
            native_handle: None,
            base_fit: 1.0,
            base_ready: false,
            native_cursor: None,
            pending_topmost: None,
            pending_passthrough: None,
            pending_zoom_reset: false,
            cursor: Pos2::ZERO,
            ctrl_down: false,
            super_down: false,
            shift_down: false,
            alt_down: false,
            last_left_click: None,
            right_start: None,
            select_rect: None,
            region_drag: None,
            status: None,
        }
    }

    /// The original source, used by the app to restore the last pin.
    pub fn source(&self) -> &PinSource {
        &self.source
    }

    /// Refresh the save policy after the settings window applies changes.
    pub fn set_save_settings(&mut self, save: SaveSettings) {
        self.save = save;
    }

    fn original_image(&self) -> Option<&PinImage> {
        match &self.source {
            PinSource::Image(image) => Some(image),
            PinSource::Text(_) => None,
        }
    }

    fn text(&self) -> &str {
        match &self.source {
            PinSource::Text(text) => text.as_str(),
            PinSource::Image(_) => "",
        }
    }

    /// `window` is only available in the native event hook; the handle is
    /// cached so menu actions in `show` can still own clipboard data.
    fn cache_native_state(&mut self, window: &Window) {
        self.native_handle = self.platform.window.native_handle(window);
        if !self.base_ready
            && let PinSource::Image(image) = &self.source
        {
            self.base_fit =
                image_fit(window.inner_size(), image, window.scale_factor() as f32).min(4.0);
            self.base_ready = true;
        }
    }

    fn apply_pending(&mut self, window: &Window) {
        if let Some(top) = self.pending_topmost.take() {
            self.set_topmost(window, top);
        }
        if let Some(passthrough) = self.pending_passthrough.take() {
            self.set_passthrough(window, passthrough);
        }
        if self.applied_region != self.bar_region {
            if self
                .platform
                .window
                .set_pin_input_region(window, self.bar_region)
            {
                self.applied_region = self.bar_region;
            } else {
                self.set_passthrough(window, false);
                self.flash_unavailable("Mouse passthrough");
            }
        }
        if self.opacity_dirty {
            self.apply_opacity(window);
        }
    }

    fn flash_unavailable(&mut self, feature: &'static str) {
        self.flash(format!(
            "{} · {}",
            iris_i18n::t(feature),
            iris_i18n::t("Unavailable")
        ));
    }

    fn set_topmost(&mut self, window: &Window, enabled: bool) {
        if self.platform.window.set_pin_topmost(window, enabled) {
            self.topmost = enabled;
            self.flash(if enabled {
                iris_i18n::t("Pinned on top")
            } else {
                iris_i18n::t("Unpinned")
            });
        } else {
            self.flash(iris_i18n::t("Pin on top is unavailable on this desktop."));
        }
        window.request_redraw();
    }

    fn apply_opacity(&mut self, window: &Window) {
        let desired = self.opacity.clamp(0.1, 1.0);
        let effective = if self.passthrough {
            self.passthrough_opacity
        } else {
            desired
        };
        self.platform.window.set_window_opacity(window, effective);
        self.opacity_dirty = false;
    }

    fn set_passthrough(&mut self, window: &Window, enabled: bool) {
        self.passthrough = enabled;
        // Wait for egui to lay out the exit control before restricting input.
        self.bar_region = None;
        self.bar_grip = None;
        self.opacity_dirty = true;
        self.apply_opacity(window);
        if !enabled {
            self.menu_open = false;
        }
        window.request_redraw();
    }

    fn flash(&mut self, message: impl Into<String>) {
        self.status = Some((message.into(), Instant::now()));
    }

    fn adjust_opacity(&mut self, delta: f32) {
        self.opacity = (self.opacity + delta).clamp(0.1, 1.0);
        self.opacity_dirty = true;
        self.flash(iris_i18n::tf(
            "Opacity {percent}%",
            &[("percent", &((self.opacity * 100.0) as u32).to_string())],
        ));
    }

    fn zoom_by(&mut self, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
    }

    /// Resize the native window with the image so zoom is real scaling with a
    /// fixed top-left anchor, not an overdraw inside an unchanged window.
    fn sync_zoom_size(&mut self, window: &Window) {
        let PinSource::Image(image) = &self.source else {
            return;
        };
        let pad = pin_image_padding_px(window.scale_factor() as f32);
        let width =
            (image.width as f32 * self.base_fit * self.zoom + pad).clamp(1.0, 8192.0) as u32;
        let height =
            (image.height as f32 * self.base_fit * self.zoom + pad).clamp(1.0, 8192.0) as u32;
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(width, height));
    }

    /// Restore 1 image pixel = 1 physical screen pixel and drop any manual
    /// window fit, pan or thumbnail region.
    fn reset_zoom_100(&mut self, window: &Window) {
        self.base_fit = 1.0;
        self.reset_view();
        self.sync_zoom_size(window);
        self.flash(iris_i18n::t("Zoom reset to 100%"));
    }

    fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.region = full_uv();
    }

    fn over_interactive_ui(&self, p: Pos2) -> bool {
        self.text_rect.is_some_and(|r| r.contains(p))
            || self.menu_rect.is_some_and(|r| r.contains(p))
    }

    fn uv_at(&self, p: Pos2, view: Rect) -> Pos2 {
        let t = (p - view.min) / view.size();
        pos2(
            self.region.min.x + t.x * self.region.width(),
            self.region.min.y + t.y * self.region.height(),
        )
    }

    fn copy_image(&self, original: bool) -> Result<(), String> {
        let image = if original {
            self.original_image()
        } else {
            self.image.as_ref()
        }
        .ok_or_else(|| iris_i18n::t("No image to copy").to_string())?;
        if image.width == 0 || image.height == 0 {
            return Err(iris_i18n::t("Image has zero size").into());
        }
        let png = encode_png(image)?;
        self.platform.clipboard.copy_image(
            self.native_handle,
            image.width,
            image.height,
            &image.rgba,
            &png,
        )
    }

    fn save_image(&self, original: bool) -> Result<bool, String> {
        self.save_image_as(original, self.save.format)
    }

    fn save_image_as(&self, original: bool, format: SaveFormat) -> Result<bool, String> {
        let image = if original {
            self.original_image()
        } else {
            self.image.as_ref()
        }
        .ok_or_else(|| iris_i18n::t("No image to save").to_string())?;
        if image.width == 0 || image.height == 0 {
            return Err(iris_i18n::t("Image has zero size").into());
        }
        let ctx = SaveContext {
            width: image.width,
            height: image.height,
            local_offset_secs: self.local_offset_secs,
            pictures_dir: self.platform.window.pictures_dir(),
            ..SaveContext::default()
        };
        let name = expand(&self.save.manual_template, &ctx)?;
        let name = crate::save_dialog::with_format_extension(&name, format);
        let dir = self
            .platform
            .window
            .pictures_dir()
            .or_else(iris_config::paths::pictures_dir);
        let dialog = crate::save_dialog::dialog_for(&name, format, dir);
        let Some(path) = dialog.save_file() else {
            return Ok(false);
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let (path, format) = crate::save_dialog::resolve_path(path, format);
        let encoded = encode_image(
            format,
            self.save.quality,
            image.width,
            image.height,
            &image.rgba,
        )?;
        std::fs::write(&path, &encoded.bytes)
            .map_err(|e| iris_i18n::tf("Write image: {err}", &[("err", &e.to_string())]))?;
        match self.save.after {
            SaveAfter::CopyFile => {
                if let Err(err) = self.platform.clipboard.copy_file(&path) {
                    log::warn!("copy saved pin file: {err}");
                }
            }
            SaveAfter::CopyPath => {
                if let Err(err) = self.platform.clipboard.copy_text(&path.to_string_lossy()) {
                    log::warn!("copy saved pin path: {err}");
                }
            }
            SaveAfter::None => {}
        }
        Ok(true)
    }

    fn copy_full_text(&self) -> Result<(), String> {
        self.platform.clipboard.copy_text(self.text())
    }

    fn toggle_lock(&mut self) {
        self.locked = !self.locked;
        self.flash(if self.locked {
            iris_i18n::t("Locked")
        } else {
            iris_i18n::t("Unlocked")
        });
    }

    fn toggle_thumbnail(&mut self) {
        if !self.is_image {
            return;
        }
        self.thumbnail = !self.thumbnail;
        if !self.thumbnail {
            self.region = full_uv();
        }
        self.flash(if self.thumbnail {
            iris_i18n::t("Thumbnail mode: right-drag to select a region, Shift+drag to pan")
        } else {
            iris_i18n::t("Exited thumbnail mode")
        });
    }

    fn process(&mut self, op: ImageOp, message: &'static str) {
        let Some(previous) = self.image.take() else {
            return;
        };
        let original = match op {
            ImageOp::Reset => self.original_image().map(clone_image),
            _ => None,
        };
        self.image = Some(original.unwrap_or_else(|| apply_image_op(&previous, op)));
        self.texture = None;
        self.region = full_uv();
        self.flash(message);
    }

    // -- native event path --------------------------------------------------

    fn primary_down(&self) -> bool {
        if self.platform.window.primary_modifier_is_command() {
            self.super_down
        } else {
            self.ctrl_down
        }
    }

    fn primary_modifier_label(&self) -> &'static str {
        if self.platform.window.primary_modifier_is_command() {
            "⌘"
        } else {
            "Ctrl"
        }
    }

    fn handle_native_key(&mut self, window: &Window, key: &Key) {
        if matches!(key, Key::Named(NamedKey::Escape)) && self.ignore_next_escape {
            self.ignore_next_escape = false;
            return;
        }
        if self.locked {
            return;
        }
        if matches!(key, Key::Named(NamedKey::Escape)) {
            self.close_requested = true;
            window.request_redraw();
            return;
        }

        let character = match key {
            Key::Character(text) => Some(text.as_str()),
            _ => None,
        };

        if self.primary_down()
            && self.shift_down
            && matches!(character, Some(c) if c.eq_ignore_ascii_case("c"))
            && !self.is_image
        {
            match self.copy_full_text() {
                Ok(()) => self.flash(iris_i18n::t("Copied all text")),
                Err(err) => self.flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)])),
            }
            window.request_redraw();
            return;
        }

        if self.primary_down() {
            match character {
                Some(c) if c.eq_ignore_ascii_case("c") && self.is_image => {
                    match self.copy_image(false) {
                        Ok(()) => self.flash(iris_i18n::t("Copied image")),
                        Err(err) => {
                            self.flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)]))
                        }
                    }
                }
                Some(c) if c.eq_ignore_ascii_case("s") && self.is_image => {
                    match self.save_image(false) {
                        Ok(true) => self.flash(iris_i18n::t("Saved image")),
                        Ok(false) => {}
                        Err(err) => {
                            self.flash(iris_i18n::tf("Save failed: {err}", &[("err", &err)]))
                        }
                    }
                }
                _ => return,
            }
            window.request_redraw();
            return;
        }

        if !self.is_image
            && self.shift_down
            && matches!(character, Some(c) if c.eq_ignore_ascii_case("c"))
        {
            match self.copy_full_text() {
                Ok(()) => self.flash(iris_i18n::t("Copied all text")),
                Err(err) => self.flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)])),
            }
            window.request_redraw();
            return;
        }

        // A window focused mid-chord has stale modifier state: winit only
        // sees keys delivered to this process, so a pin created by a global
        // chord (Ctrl+2 pins the clipboard, Ctrl+3 restores) can take focus
        // before its `ctrl_down` learns that Ctrl is held, and the chord's
        // trailing digit would run as a bare shortcut ("2" = rotate left,
        // "3" = flip). Ask the platform for the live keyboard state before
        // treating a key as bare.
        if self.platform.window.chord_modifiers_down() {
            return;
        }

        let Some(lower) = character.map(str::to_ascii_lowercase) else {
            return;
        };
        match lower.as_str() {
            "l" => self.toggle_lock(),
            "t" => self.set_topmost(window, !self.topmost),
            "p" => {
                let next = !self.passthrough;
                self.set_passthrough(window, next);
                self.flash(if next {
                    iris_i18n::t("Mouse passthrough (press P to exit)")
                } else {
                    iris_i18n::t("Mouse passthrough off")
                });
            }
            "r" if self.is_image => self.toggle_thumbnail(),
            "f" if !self.is_image => {
                self.plain_text = !self.plain_text;
                self.flash(if self.plain_text {
                    iris_i18n::t("Ignore formatting")
                } else {
                    iris_i18n::t("Restore font")
                });
            }
            "1" if self.is_image => {
                self.process(ImageOp::RotateRight, iris_i18n::t("Rotate right"))
            }
            "2" if self.is_image => self.process(ImageOp::RotateLeft, iris_i18n::t("Rotate left")),
            "3" if self.is_image => {
                self.process(ImageOp::FlipHorizontal, iris_i18n::t("Flip horizontal"))
            }
            "4" if self.is_image => {
                self.process(ImageOp::FlipVertical, iris_i18n::t("Flip vertical"))
            }
            "5" if self.is_image => self.process(ImageOp::Grayscale, iris_i18n::t("Grayscale")),
            "6" if self.is_image => self.process(ImageOp::Invert, iris_i18n::t("Invert")),
            "7" if self.is_image => {
                self.process(ImageOp::Brighten, iris_i18n::t("Brightness +10%"))
            }
            "8" if self.is_image => self.process(ImageOp::Darken, iris_i18n::t("Brightness -10%")),
            "0" if self.is_image => {
                self.process(ImageOp::Reset, iris_i18n::t("Restored original image"))
            }
            _ => return,
        }
        window.request_redraw();
    }

    fn on_native_wheel(&mut self, window: &Window, delta: MouseScrollDelta) {
        if self.locked {
            return;
        }
        let steps = match delta {
            MouseScrollDelta::LineDelta(_, y) => y,
            MouseScrollDelta::PixelDelta(p) => (p.y as f32 / 12.0).clamp(-8.0, 8.0),
        };
        if steps == 0.0 {
            return;
        }
        if self.ctrl_down {
            self.adjust_opacity(steps.signum() * 0.05);
        } else {
            let step = if self.alt_down { 1.01 } else { 1.1 };
            let factor = if steps > 0.0 { step } else { 1.0 / step };
            if self.thumbnail {
                let center = self.region.center();
                let size = self.region.size() * factor;
                self.region = clamp_uv(Rect::from_center_size(center, size));
            } else {
                self.zoom_by(factor);
                self.sync_zoom_size(window);
            }
        }
        window.request_redraw();
    }

    fn on_left_press(&mut self, window: &Window) {
        let p = self.cursor;
        if self.passthrough {
            if self.bar_grip.is_some_and(|grip| grip.contains(p)) {
                let _ = window.drag_window();
            }
            return;
        }
        let now = Instant::now();
        let double_click = self.last_left_click.is_some_and(|(when, at)| {
            now.duration_since(when) < Duration::from_millis(DOUBLE_CLICK_MS)
                && at.distance(p) < DOUBLE_CLICK_PT
        });
        self.last_left_click = Some((now, p));

        if double_click && !self.locked && !self.over_interactive_ui(p) {
            self.close_requested = true;
            window.request_redraw();
            return;
        }
        if self.locked {
            return;
        }
        if self.menu_open {
            if self.menu_rect.is_some_and(|r| r.contains(p)) {
                return;
            }
            self.menu_open = false;
            self.save_format_menu = None;
            window.request_redraw();
            return;
        }
        if self.over_interactive_ui(p) {
            return;
        }
        if self.shift_down && self.thumbnail && self.view_rect.is_some_and(|r| r.contains(p)) {
            self.region_drag = Some((p, self.region));
            return;
        }

        let scale = window.scale_factor();
        let size: LogicalSize<f64> = window.inner_size().to_logical(scale);
        let left = p.x < EDGE_PT;
        let right = p.x > size.width as f32 - EDGE_PT;
        let top = p.y < EDGE_PT;
        let bottom = p.y > size.height as f32 - EDGE_PT;
        let direction = match (top, bottom, left, right) {
            (true, _, true, _) => Some(ResizeDirection::NorthWest),
            (true, _, _, true) => Some(ResizeDirection::NorthEast),
            (_, true, true, _) => Some(ResizeDirection::SouthWest),
            (_, true, _, true) => Some(ResizeDirection::SouthEast),
            (true, _, _, _) => Some(ResizeDirection::North),
            (_, true, _, _) => Some(ResizeDirection::South),
            (_, _, true, _) => Some(ResizeDirection::West),
            (_, _, _, true) => Some(ResizeDirection::East),
            _ => None,
        };
        if let Some(direction) = direction {
            let _ = window.drag_resize_window(direction);
        } else {
            let _ = window.drag_window();
        }
    }

    fn on_right_release(&mut self, window: &Window) {
        let Some(start) = self.right_start.take() else {
            return;
        };
        let end = self.cursor;
        let dragged = start.distance(end) > DRAG_THRESHOLD_PT;
        if self.is_image && self.thumbnail && dragged {
            if let Some(view) = self.view_rect {
                let uv = Rect::from_two_pos(self.uv_at(start, view), self.uv_at(end, view));
                self.region = clamp_uv(uv);
                self.flash(iris_i18n::t("Thumbnail region selected"));
                self.menu_open = false;
            }
        } else if !self.locked {
            let items = self.menu_actions();
            let cursor = self
                .native_cursor
                .unwrap_or_else(|| PhysicalPosition::new(end.x as i32, end.y as i32));
            let origin = window
                .outer_position()
                .unwrap_or_else(|_| PhysicalPosition::new(0, 0));
            let position = PhysicalPosition::new(origin.x + cursor.x, origin.y + cursor.y);
            match self.platform.window.show_pin_menu(window, position, &items) {
                PinMenuResult::Selected(action) => {
                    self.apply_menu_action(window, action, position);
                    window.request_redraw();
                }
                PinMenuResult::Unsupported => {
                    // macOS / other backends keep the in-window egui menu.
                    self.menu_open = !self.menu_open;
                    self.save_format_menu = None;
                    self.menu_pos = end;
                }
                PinMenuResult::Cancelled => {}
                PinMenuResult::CancelledByEscape => {
                    self.ignore_next_escape = true;
                }
            }
        }
        self.select_rect = None;
        window.request_redraw();
    }

    // -- egui drawing -------------------------------------------------------

    fn draw_content(&mut self, ctx: &Context, ui: &mut egui::Ui) {
        let panel = egui::CentralPanel::default().frame(Frame::NONE);
        panel.show(ui, |ui| {
            if self.is_image {
                self.draw_image(ctx, ui);
            } else {
                self.draw_text(ui);
            }
        });
        if self.menu_open {
            self.draw_menu(ctx);
        }
        if self.passthrough {
            self.draw_bar(ctx);
        }
        self.draw_status(ctx);
    }

    fn draw_image(&mut self, ctx: &Context, ui: &mut egui::Ui) {
        let Some(image) = self.image.as_ref() else {
            return;
        };
        if image.width == 0 || image.height == 0 {
            return;
        }
        let (iw, ih) = (image.width as f32, image.height as f32);
        if self.texture.is_none() {
            let color = ColorImage::from_rgba_unmultiplied(
                [image.width as usize, image.height as usize],
                &image.rgba,
            );
            self.texture = Some(ctx.load_texture("pin-image", color, TextureOptions::LINEAR));
        }
        let Some(texture) = self.texture.as_ref() else {
            return;
        };

        let available = ui.available_size() - vec2(6.0, 6.0);
        let rect = if self.thumbnail {
            let region_w = (self.region.width() * iw).max(1.0);
            let region_h = (self.region.height() * ih).max(1.0);
            let aspect = (region_w / region_h).max(0.001);
            let available_aspect = (available.x / available.y.max(1.0)).max(0.001);
            let size = if aspect > available_aspect {
                vec2(available.x, available.x / aspect)
            } else {
                vec2(available.y * aspect, available.y)
            };
            Rect::from_center_size(ui.max_rect().center() + self.pan, size)
        } else {
            // `base_fit` is physical pixels per image pixel; egui sizes are
            // logical points. Convert so the image keeps the same on-screen
            // size when the window moves between displays with different
            // backing scales.
            image_rect(
                ui.max_rect(),
                vec2(iw, ih),
                ctx.pixels_per_point(),
                self.base_fit * self.zoom,
                self.pan,
            )
        };
        let uv = if self.thumbnail {
            self.region
        } else {
            full_uv()
        };
        ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
        ui.painter().rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, Color32::from_gray(54)),
            StrokeKind::Outside,
        );
        self.view_rect = Some(rect);

        if let Some((start, current)) = self.select_rect {
            let box_rect = Rect::from_two_pos(start, current);
            ui.painter().rect_filled(
                box_rect,
                0.0,
                Color32::from_rgba_unmultiplied(90, 160, 255, 48),
            );
            ui.painter().rect_stroke(
                box_rect,
                0.0,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 190, 255, 220)),
                StrokeKind::Inside,
            );
        }
    }

    fn draw_text(&mut self, ui: &mut egui::Ui) {
        let font_size = (16.0 * self.zoom).clamp(8.0, 96.0);
        let font = if self.plain_text {
            FontId::monospace(font_size)
        } else {
            FontId::proportional(font_size)
        };
        // Read-only: no TextEdit, so the whole window is a drag handle. Copy
        // is available from the native right-click menu ("Copy all text").
        if self.max_text_width > 0.0 {
            ui.set_max_width(self.max_text_width);
        }
        ui.add(
            egui::Label::new(RichText::new(self.text()).font(font))
                .wrap()
                .selectable(false),
        );
        self.text_rect = None;
    }

    fn menu_actions(&self) -> Vec<PinMenuAction> {
        use PinMenuAction as A;
        let mut items = Vec::new();
        if self.is_image {
            items.extend([
                A::CopyImage,
                A::SaveImage,
                A::SaveImageAs,
                A::CopyOriginal,
                A::SaveOriginal,
                A::Thumbnail,
                A::Brighten,
                A::Darken,
                A::RestoreImage,
                A::ResetZoom,
            ]);
        } else {
            items.extend([A::CopyText, A::PlainText]);
        }
        items.extend([
            A::Topmost,
            A::Lock,
            A::Passthrough,
            A::OpacityDown,
            A::OpacityUp,
            A::Close,
        ]);
        items
    }

    fn finish_save_format(&mut self, original: bool, format: SaveFormat) {
        match self.save_image_as(original, format) {
            Ok(true) => self.flash(if original {
                iris_i18n::t("Saved original image")
            } else {
                iris_i18n::t("Saved image")
            }),
            Ok(false) => {}
            Err(err) => self.flash(iris_i18n::tf("Save failed: {err}", &[("err", &err)])),
        }
    }

    fn choose_save_format_native(
        &mut self,
        window: &Window,
        position: PhysicalPosition<i32>,
        original: bool,
    ) {
        let items: Vec<PinMenuAction> = SaveFormat::ALL
            .into_iter()
            .map(PinMenuAction::SaveImageFormat)
            .collect();
        match self.platform.window.show_pin_menu(window, position, &items) {
            PinMenuResult::Selected(PinMenuAction::SaveImageFormat(format)) => {
                self.finish_save_format(original, format);
            }
            PinMenuResult::Unsupported => {
                self.menu_open = true;
                self.menu_pos = self.cursor;
                self.save_format_menu = Some(original);
            }
            PinMenuResult::Cancelled => {}
            PinMenuResult::CancelledByEscape => {
                self.ignore_next_escape = true;
            }
            PinMenuResult::Selected(_) => {}
        }
    }

    /// Shared by the native popup (Windows/macOS) and the in-window fallback.
    fn apply_menu_action(
        &mut self,
        window: &Window,
        action: PinMenuAction,
        position: PhysicalPosition<i32>,
    ) {
        use PinMenuAction as A;
        match action {
            A::CopyImage => match self.copy_image(false) {
                Ok(()) => self.flash(iris_i18n::t("Copied image")),
                Err(err) => self.flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)])),
            },
            A::SaveImage => self.finish_save_format(false, self.save.format),
            A::SaveImageAs => self.choose_save_format_native(window, position, false),
            A::CopyOriginal => match self.copy_image(true) {
                Ok(()) => self.flash(iris_i18n::t("Copied original image")),
                Err(err) => self.flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)])),
            },
            A::SaveOriginal => self.choose_save_format_native(window, position, true),
            A::SaveImageFormat(format) => self.finish_save_format(false, format),
            A::Thumbnail => self.toggle_thumbnail(),
            A::Brighten => self.process(ImageOp::Brighten, iris_i18n::t("Brightness +10%")),
            A::Darken => self.process(ImageOp::Darken, iris_i18n::t("Brightness -10%")),
            A::RestoreImage => {
                self.process(ImageOp::Reset, iris_i18n::t("Restored original image"))
            }
            A::ResetZoom => self.reset_zoom_100(window),
            A::CopyText => match self.copy_full_text() {
                Ok(()) => self.flash(iris_i18n::t("Copied all text")),
                Err(err) => self.flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)])),
            },
            A::PlainText => {
                self.plain_text = !self.plain_text;
                self.flash(if self.plain_text {
                    iris_i18n::t("Ignore formatting")
                } else {
                    iris_i18n::t("Restore font")
                });
            }
            A::Topmost => self.set_topmost(window, !self.topmost),
            A::Lock => self.toggle_lock(),
            A::Passthrough => self.pending_passthrough = Some(!self.passthrough),
            A::OpacityDown => self.adjust_opacity(-0.05),
            A::OpacityUp => self.adjust_opacity(0.05),
            A::Close => self.close_requested = true,
        }
    }

    fn draw_format_menu(&mut self, ctx: &Context, original: bool) {
        let mut rect = None;
        let screen = ctx.content_rect();
        let menu_pos = pos2(
            self.menu_pos
                .x
                .clamp(screen.left(), (screen.right() - 190.0).max(screen.left())),
            self.menu_pos
                .y
                .clamp(screen.top(), (screen.bottom() - 240.0).max(screen.top())),
        );
        let menu = egui::Area::new(egui::Id::unique(("pin-save-format-menu", self.id_salt)))
            .fixed_pos(menu_pos)
            .order(egui::Order::Foreground);
        menu.show(ctx, |ui| {
            egui::Frame::NONE
                .fill(Color32::from_rgba_premultiplied(28, 28, 30, 245))
                .stroke(Stroke::new(1.0, Color32::from_gray(70)))
                .corner_radius(6.0)
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
                    ui.label(
                        RichText::new(iris_i18n::t("Save as"))
                            .size(11.0)
                            .color(Color32::from_gray(150)),
                    );
                    for format in SaveFormat::ALL {
                        let label = crate::save_dialog::format_menu_label(format);
                        if ui.button(label).clicked() {
                            self.save_format_menu = None;
                            self.menu_open = false;
                            self.finish_save_format(original, format);
                            ctx.request_repaint();
                        }
                    }
                    ui.separator();
                    if ui.button(iris_i18n::t("Cancel")).clicked() {
                        self.save_format_menu = None;
                        self.menu_open = false;
                        ctx.request_repaint();
                    }
                });
            rect = Some(ui.min_rect());
        });
        self.menu_rect = rect;
    }

    fn draw_menu(&mut self, ctx: &Context) {
        if let Some(original) = self.save_format_menu {
            self.draw_format_menu(ctx, original);
            return;
        }
        let mut rect = None;
        let screen = ctx.content_rect();
        let menu_pos = pos2(
            self.menu_pos
                .x
                .clamp(screen.left(), (screen.right() - 190.0).max(screen.left())),
            self.menu_pos
                .y
                .clamp(screen.top(), (screen.bottom() - 340.0).max(screen.top())),
        );
        let menu = egui::Area::new(egui::Id::unique(("pin-context-menu", self.id_salt)))
            .fixed_pos(menu_pos)
            .order(egui::Order::Foreground);
        menu.show(ctx, |ui| {
            egui::Frame::NONE
                .fill(Color32::from_rgba_premultiplied(28, 28, 30, 245))
                .stroke(Stroke::new(1.0, Color32::from_gray(70)))
                .corner_radius(6.0)
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
                    if self.is_image {
                        let modifier = self.primary_modifier_label();
                        if ui
                            .button(iris_i18n::tf("Copy image ({mod}+C)", &[("mod", modifier)]))
                            .clicked()
                        {
                            match self.copy_image(false) {
                                Ok(()) => self.flash(iris_i18n::t("Copied image")),
                                Err(err) => self
                                    .flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)])),
                            }
                            self.menu_open = false;
                        }
                        if ui
                            .button(iris_i18n::tf("Save image ({mod}+S)", &[("mod", modifier)]))
                            .clicked()
                        {
                            self.menu_open = false;
                            self.finish_save_format(false, self.save.format);
                        }
                        if ui.button(iris_i18n::t("Save image as…")).clicked() {
                            self.save_format_menu = Some(false);
                            ctx.request_repaint();
                        }
                        if ui.button(iris_i18n::t("Copy original image")).clicked() {
                            match self.copy_image(true) {
                                Ok(()) => self.flash(iris_i18n::t("Copied original image")),
                                Err(err) => self
                                    .flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)])),
                            }
                            self.menu_open = false;
                        }
                        if ui.button(iris_i18n::t("Save original image as")).clicked() {
                            self.save_format_menu = Some(true);
                            ctx.request_repaint();
                        }
                        ui.separator();
                        let label = if self.thumbnail {
                            iris_i18n::t("Exit thumbnail mode (R)")
                        } else {
                            iris_i18n::t("Thumbnail mode (R)")
                        };
                        if ui.button(label).clicked() {
                            self.toggle_thumbnail();
                            self.menu_open = false;
                        }
                        ui.separator();
                        if ui.button(iris_i18n::t("Brightness +10% (7)")).clicked() {
                            self.process(ImageOp::Brighten, iris_i18n::t("Brightness +10%"));
                            self.menu_open = false;
                        }
                        if ui.button(iris_i18n::t("Brightness -10% (8)")).clicked() {
                            self.process(ImageOp::Darken, iris_i18n::t("Brightness -10%"));
                            self.menu_open = false;
                        }
                        if ui
                            .button(iris_i18n::t("Restore original image (0)"))
                            .clicked()
                        {
                            self.process(ImageOp::Reset, iris_i18n::t("Restored original image"));
                            self.menu_open = false;
                        }
                        if ui.button(iris_i18n::t("Reset zoom to 100%")).clicked() {
                            self.pending_zoom_reset = true;
                            self.menu_open = false;
                            ctx.request_repaint();
                        }
                        ui.separator();
                    } else {
                        if ui
                            .button(iris_i18n::tf(
                                "Copy all text ({mod}+Shift+C)",
                                &[("mod", self.primary_modifier_label())],
                            ))
                            .clicked()
                        {
                            match self.copy_full_text() {
                                Ok(()) => self.flash(iris_i18n::t("Copied all text")),
                                Err(err) => self
                                    .flash(iris_i18n::tf("Copy failed: {err}", &[("err", &err)])),
                            }
                            self.menu_open = false;
                        }
                        let label = if self.plain_text {
                            iris_i18n::t("Restore font (F)")
                        } else {
                            iris_i18n::t("Ignore formatting (F)")
                        };
                        if ui.button(label).clicked() {
                            self.plain_text = !self.plain_text;
                            self.menu_open = false;
                        }
                        ui.separator();
                    }
                    let top_label = if self.topmost {
                        iris_i18n::t("Unpin from top (T)")
                    } else {
                        iris_i18n::t("Pin on top (T)")
                    };
                    if ui.button(top_label).clicked() {
                        self.pending_topmost = Some(!self.topmost);
                        ctx.request_repaint();
                        self.menu_open = false;
                    }
                    let lock_label = if self.locked {
                        iris_i18n::t("Unlock (L)")
                    } else {
                        iris_i18n::t("Lock (L)")
                    };
                    if ui.button(lock_label).clicked() {
                        self.toggle_lock();
                        self.menu_open = false;
                    }
                    let pass_label = if self.passthrough {
                        iris_i18n::t("Exit mouse passthrough (P)")
                    } else {
                        iris_i18n::t("Mouse passthrough (P)")
                    };
                    if ui.button(pass_label).clicked() {
                        self.pending_passthrough = Some(!self.passthrough);
                        ctx.request_repaint();
                        self.menu_open = false;
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button(iris_i18n::t("Opacity −")).clicked() {
                            self.adjust_opacity(-0.05);
                        }
                        if ui.button(iris_i18n::t("Opacity +")).clicked() {
                            self.adjust_opacity(0.05);
                        }
                    });
                    ui.label(
                        RichText::new(iris_i18n::tf(
                            "Current {percent}%",
                            &[("percent", &((self.opacity * 100.0) as u32).to_string())],
                        ))
                        .size(11.0)
                        .color(Color32::from_gray(150)),
                    );
                    ui.separator();
                    if ui
                        .add_enabled(
                            !self.locked,
                            Button::new(if self.locked {
                                iris_i18n::t("Close (unlock first)")
                            } else {
                                iris_i18n::t("Close")
                            }),
                        )
                        .clicked()
                    {
                        self.close_requested = true;
                        ctx.request_repaint();
                    }
                });
            rect = Some(ui.min_rect());
        });
        self.menu_rect = rect;
    }

    fn draw_bar(&mut self, ctx: &Context) {
        let screen = ctx.content_rect();
        let compact = screen.width() < 300.0 || screen.height() < 48.0;
        self.bar_grip = None;
        let area = egui::Area::new(egui::Id::unique(("pin-passthrough-bar", self.id_salt)))
            .fixed_pos(if compact { screen.min } else { pos2(8.0, 8.0) })
            .movable(false)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(Color32::from_rgba_premultiplied(24, 24, 26, 230))
                    .stroke(Stroke::new(1.0, Color32::from_gray(80)))
                    .corner_radius(6.0)
                    .inner_margin(if compact {
                        Margin::ZERO
                    } else {
                        Margin::symmetric(8, 4)
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let exit = iris_i18n::t("Exit mouse passthrough");
                            let button = if compact {
                                ui.button("×").on_hover_text(exit)
                            } else {
                                let grip = ui.label(
                                    RichText::new(iris_i18n::t("Mouse passthrough"))
                                        .size(12.0)
                                        .color(Color32::from_gray(190)),
                                );
                                self.bar_grip = Some(grip.rect);
                                ui.button(exit)
                            };
                            if button.clicked() {
                                self.pending_passthrough = Some(false);
                                ctx.request_repaint();
                            }
                        });
                    });
            });
        let rect = area.response.rect.intersect(screen);
        if rect.is_positive() {
            let scale = ctx.pixels_per_point();
            self.bar_region = Some(
                RectF::new(
                    rect.min.x * scale,
                    rect.min.y * scale,
                    rect.width() * scale,
                    rect.height() * scale,
                )
                .to_rect_i(),
            );
            if self.bar_region != self.applied_region {
                ctx.request_repaint();
            }
        }
    }

    fn draw_status(&mut self, ctx: &Context) {
        let Some((message, when)) = self
            .status
            .as_ref()
            .map(|(message, when)| (message.clone(), *when))
        else {
            return;
        };
        if when.elapsed() > Duration::from_millis(1800) {
            self.status = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::Area::new(egui::Id::unique(("pin-status", self.id_salt)))
            .interactable(false)
            .fixed_pos(pos2(12.0, ctx.content_rect().bottom() - 34.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(Color32::from_rgba_premultiplied(20, 20, 22, 220))
                    .corner_radius(5.0)
                    .inner_margin(Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(message)
                                .size(12.0)
                                .color(Color32::from_gray(220)),
                        );
                    });
            });
    }
}

impl SimpleUi for PinUi {
    fn pin_topmost(&self) -> bool {
        self.topmost
    }

    fn on_window_recreated(&mut self) {
        // Textures belong to the old egui context. Retain the working image,
        // transforms and user settings while dropping stale native gestures.
        self.texture = None;
        self.native_handle = None;
        self.native_cursor = None;
        self.base_ready = false;
        self.opacity_dirty = true;
        self.menu_open = false;
        self.ignore_next_escape = false;
        self.save_format_menu = None;
        self.menu_rect = None;
        self.bar_grip = None;
        self.bar_region = None;
        self.applied_region = None;
        self.last_left_click = None;
        self.right_start = None;
        self.select_rect = None;
        self.region_drag = None;
        self.ctrl_down = false;
        self.super_down = false;
        self.shift_down = false;
        self.alt_down = false;
    }

    fn show(&mut self, ctx: &Context, raw: egui::RawInput) -> (FullOutput, bool) {
        let output = ctx.run_ui(raw, |ui| {
            self.draw_content(ctx, ui);
        });
        let close = self.close_requested;
        (output, close)
    }

    fn surface_opacity(&self) -> f32 {
        if self.platform.window.supports_window_opacity() {
            return 1.0;
        }
        if self.passthrough {
            self.passthrough_opacity
        } else {
            self.opacity
        }
        .clamp(0.1, 1.0)
    }

    fn on_window_event(&mut self, window: &Window, event: &WindowEvent) {
        self.cache_native_state(window);
        self.apply_pending(window);
        if self.pending_zoom_reset {
            self.pending_zoom_reset = false;
            self.reset_zoom_100(window);
        }

        match event {
            WindowEvent::CloseRequested => {
                self.close_requested = true;
            }
            WindowEvent::Resized(size) => {
                if let PinSource::Image(image) = &self.source
                    && size.width > 16
                    && size.height > 16
                {
                    let fit = image_fit(*size, image, window.scale_factor() as f32);
                    self.base_fit = fit / self.zoom.max(0.01);
                    self.base_ready = true;
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.ctrl_down = state.control_key();
                self.super_down = state.super_key();
                self.shift_down = state.shift_key();
                self.alt_down = state.alt_key();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.native_cursor =
                    Some(PhysicalPosition::new(position.x as i32, position.y as i32));
                let logical: LogicalPosition<f64> = position.to_logical(window.scale_factor());
                self.cursor = pos2(logical.x as f32, logical.y as f32);
                if let Some((start, original)) = self.region_drag
                    && let Some(view) = self.view_rect
                {
                    let delta = (self.cursor - start) / view.size();
                    self.region = clamp_uv(original.translate(vec2(
                        -delta.x * original.width(),
                        -delta.y * original.height(),
                    )));
                }
                if let Some(start) = self.right_start {
                    self.select_rect = Some((start, self.cursor));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => self.on_native_wheel(window, *delta),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => self.on_left_press(window),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                self.region_drag = None;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                if !self.locked {
                    self.right_start = Some(self.cursor);
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            } => self.on_right_release(window),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Middle,
                ..
            } => {
                if !self.locked {
                    self.reset_zoom_100(window);
                    window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    self.handle_native_key(window, &event.logical_key);
                }
            }
            WindowEvent::Focused(false) => {
                self.menu_open = false;
                self.save_format_menu = None;
                self.region_drag = None;
                self.right_start = None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_text_width_stays_unlimited() {
        assert_eq!(text_max_width(0.0), 0.0);
        assert_eq!(text_max_width(32.0), 64.0);
        assert_eq!(text_max_width(800.0), 800.0);
    }

    #[test]
    fn rounded_window_edges_do_not_resample_or_shift_the_pin() {
        let image = PinImage {
            width: 505,
            height: 247,
            rgba: Vec::new(),
        };
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let pad = pin_image_padding_px(scale);
            for (dx, dy) in [(0., 0.), (1., -1.), (-1., 1.)] {
                let pixels = vec2(image.width as f32, image.height as f32);
                let size = pixels + vec2(pad + dx, pad + dy);
                let fit = image_fit(
                    PhysicalSize::new(size.x as u32, size.y as u32),
                    &image,
                    scale,
                );
                assert_eq!(fit, 1.);
                let bounds = Rect::from_min_size(Pos2::ZERO, size / scale);
                let rect = image_rect(bounds, pixels, scale, fit, Vec2::ZERO);
                assert_eq!((rect.min.to_vec2() * scale).round(), Vec2::splat(pad * 0.5));
                assert_eq!((rect.size() * scale).round(), pixels);
            }
        }
        assert_eq!(image_fit(PhysicalSize::new(1014, 498), &image, 1.5), 2.0);
    }
}
