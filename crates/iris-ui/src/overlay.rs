//! Borderless always-on-top overlay: frozen frame 1:1, selection dim, toolbar,
//! annotation drafts and committed masks.
//!
//! Annotation tools provide a grouped toolbar,
//! style bar per tool, re-selectable vector annotations, drag duplication,
//! inline text/number editors and a snapshot undo history.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, FontId, RichText, Stroke as EguiStroke, StrokeKind};
use iris_core::annotation::{
    Annotation, ArrowKind, ArrowText, EffectArea, EndMarker, GeometryShape, HighlighterBlend,
    HighlighterMode, LineStyle, MosaicMode, NumberForm, NumberLabel, NumberStyle, Stroke,
    TextBackground, TextStroke, TextStyle, TextWrap, arrow_midpoint, points_bounds, rect_center,
    rotate_point, unrotate_point,
};
use iris_core::color::{
    ANNOTATION_PALETTE as COLORS, ColorState, LinearRgba, ToneMapSettings, srgb_eotf, srgb_oetf,
};
use iris_core::export::{Crop, encode_sdr_png};
use iris_core::frame::{CapturedFrame, MonitorInfo};
use iris_core::geometry::{PointF, RectEdge, RectF, RectI};
use iris_core::mask::{MaskDraw, MaskRasterizer};
use iris_core::render::{CompositeOp, MaskBlend};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Window, WindowId, WindowLevel};

use crate::recognition::{self, AsyncResult, QrCode, ResultPopup};
use iris_config::{Hotkey, Modifier, ShotShortcutId, ShotShortcuts};
use iris_element::{
    DetectorConfig, ElementDetection, ElementPreferences, ElementQuery, PointI, is_stale,
};
use iris_ocr::{OcrDocument, OcrResultHandle, OcrService};
use iris_platform::Platform;
use iris_render_api::{OverlayRenderer, RendererHost, RendererInit};

mod annotations;
mod export;
mod handles;
mod input;
mod lifecycle;
mod ocr_text;
mod panels;
mod picker;
mod render;
mod ui_state;

use panels::{
    PromptAction, PromptEditor, TextEditor, ToolbarResponse, draw_preview, prompt_editor,
    tone_panel, toolbar,
};
pub use ui_state::UiState;

/// Minimum selection size in physical pixels (matches drag-confirm threshold).
const MIN_SELECTION: f32 = 2.0;
/// Half-extent of a resize handle's hit area in logical points.
const HANDLE_HIT_PT: f32 = 10.0;
/// Double-click window for "copy selection".
const DOUBLE_CLICK_MS: u64 = 400;
/// Double-click distance tolerance in physical pixels.
const DOUBLE_CLICK_PX: f32 = 6.0;
/// Snapshot history depth.
const HISTORY_LIMIT: usize = 120;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Rect,
    Ellipse,
    Spotlight,
    Arrow,
    Polyline,
    Pen,
    Highlighter,
    Text,
    Number,
    Mosaic,
    Blur,
    Eraser,
    /// OCR text mode: selectable text boxes instead of annotation tools.
    Ocr,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolFamily {
    Select,
    Geometry,
    Spotlight,
    Arrow,
    Polyline,
    Pen,
    Highlighter,
    Text,
    Number,
    Effect,
    Eraser,
    Ocr,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolGroup {
    Select,
    Geometry,
    Arrow,
    Pencil,
    Text,
    Number,
    Privacy,
    Eraser,
    Ocr,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => iris_i18n::t("S"),
            Tool::Rect => iris_i18n::t("R"),
            Tool::Ellipse => iris_i18n::t("O"),
            Tool::Spotlight => iris_i18n::t("L"),
            Tool::Arrow => iris_i18n::t("A"),
            Tool::Polyline => iris_i18n::t("P"),
            Tool::Pen => iris_i18n::t("B"),
            Tool::Highlighter => iris_i18n::t("H"),
            Tool::Text => "T",
            Tool::Number => "1",
            Tool::Mosaic => iris_i18n::t("M"),
            Tool::Blur => iris_i18n::t("U"),
            Tool::Eraser => iris_i18n::t("E"),
            Tool::Ocr => "OCR",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::Select => iris_i18n::t("Select"),
            Tool::Rect => iris_i18n::t("Rectangle"),
            Tool::Ellipse => iris_i18n::t("Ellipse"),
            Tool::Spotlight => iris_i18n::t("Spotlight"),
            Tool::Arrow => iris_i18n::t("Arrow"),
            Tool::Polyline => iris_i18n::t("Polyline"),
            Tool::Pen => iris_i18n::t("Pen"),
            Tool::Highlighter => iris_i18n::t("Highlighter"),
            Tool::Text => iris_i18n::t("Text"),
            Tool::Number => iris_i18n::t("Number"),
            Tool::Mosaic => iris_i18n::t("Mosaic"),
            Tool::Blur => iris_i18n::t("Blur"),
            Tool::Eraser => iris_i18n::t("Eraser"),
            Tool::Ocr => iris_i18n::t("OCR text recognition"),
        }
    }

    /// Shortcut that selects this tool directly, if it has its own binding.
    pub fn direct_shortcut(self) -> ShotShortcutId {
        match self {
            Tool::Select => ShotShortcutId::Select,
            Tool::Rect => ShotShortcutId::Rect,
            Tool::Ellipse => ShotShortcutId::Ellipse,
            Tool::Spotlight => ShotShortcutId::Spotlight,
            Tool::Arrow => ShotShortcutId::Arrow,
            Tool::Polyline => ShotShortcutId::Polyline,
            Tool::Pen => ShotShortcutId::Pen,
            Tool::Highlighter => ShotShortcutId::Highlighter,
            Tool::Text => ShotShortcutId::Text,
            Tool::Number => ShotShortcutId::Number,
            Tool::Mosaic => ShotShortcutId::Mosaic,
            Tool::Blur => ShotShortcutId::Blur,
            Tool::Eraser => ShotShortcutId::Eraser,
            Tool::Ocr => ShotShortcutId::Ocr,
        }
    }

    /// Cycling shortcut of the multi-mode group this tool belongs to.
    pub fn cycle_shortcut(self) -> Option<ShotShortcutId> {
        match self {
            Tool::Rect | Tool::Ellipse | Tool::Spotlight => Some(ShotShortcutId::GeometryCycle),
            Tool::Arrow | Tool::Polyline => Some(ShotShortcutId::ArrowCycle),
            Tool::Pen | Tool::Highlighter => Some(ShotShortcutId::PencilCycle),
            Tool::Mosaic | Tool::Blur => Some(ShotShortcutId::PrivacyCycle),
            _ => None,
        }
    }

    /// Tooltip text with the currently configured shortcut.
    pub fn tip(self, shortcuts: &ShotShortcuts) -> String {
        let direct = shortcuts.get(self.direct_shortcut());
        if direct.is_bound() {
            return format!("{} ({})", self.name(), direct.label());
        }
        if let Some(cycle) = self.cycle_shortcut() {
            let binding = shortcuts.get(cycle);
            if binding.is_bound() {
                return iris_i18n::tf(
                    "{name} ({binding} cycles)",
                    &[("name", self.name()), ("binding", &binding.label())],
                );
            }
        }
        self.name().to_string()
    }

    pub fn family(self) -> ToolFamily {
        match self {
            Tool::Select => ToolFamily::Select,
            Tool::Rect | Tool::Ellipse => ToolFamily::Geometry,
            Tool::Spotlight => ToolFamily::Spotlight,
            Tool::Arrow => ToolFamily::Arrow,
            Tool::Polyline => ToolFamily::Polyline,
            Tool::Pen => ToolFamily::Pen,
            Tool::Highlighter => ToolFamily::Highlighter,
            Tool::Text => ToolFamily::Text,
            Tool::Number => ToolFamily::Number,
            Tool::Mosaic | Tool::Blur => ToolFamily::Effect,
            Tool::Eraser => ToolFamily::Eraser,
            Tool::Ocr => ToolFamily::Ocr,
        }
    }

    pub fn group(self) -> ToolGroup {
        match self {
            Tool::Select => ToolGroup::Select,
            Tool::Rect | Tool::Ellipse | Tool::Spotlight => ToolGroup::Geometry,
            Tool::Arrow | Tool::Polyline => ToolGroup::Arrow,
            Tool::Pen | Tool::Highlighter => ToolGroup::Pencil,
            Tool::Text => ToolGroup::Text,
            Tool::Number => ToolGroup::Number,
            Tool::Mosaic | Tool::Blur => ToolGroup::Privacy,
            Tool::Eraser => ToolGroup::Eraser,
            Tool::Ocr => ToolGroup::Ocr,
        }
    }

    pub const ALL: [Tool; 13] = [
        Tool::Select,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Spotlight,
        Tool::Arrow,
        Tool::Polyline,
        Tool::Pen,
        Tool::Highlighter,
        Tool::Text,
        Tool::Number,
        Tool::Mosaic,
        Tool::Blur,
        Tool::Eraser,
    ];
}

const GEOMETRY_MEMBERS: [Tool; 3] = [Tool::Rect, Tool::Ellipse, Tool::Spotlight];
const ARROW_MEMBERS: [Tool; 2] = [Tool::Arrow, Tool::Polyline];
const PENCIL_MEMBERS: [Tool; 2] = [Tool::Pen, Tool::Highlighter];
const PRIVACY_MEMBERS: [Tool; 2] = [Tool::Mosaic, Tool::Blur];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    Move,
    Corner(u8),
    Edge(u8),
    Rotate,
    CornerRadius,
    EllipseStart,
    EllipseSweep,
    EllipseInner,
    ArrowFrom,
    ArrowTo,
    ArrowCurve,
    Point(usize),
    Pointer,
    NumberArrow,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct HandleMark {
    pub pos: PointF,
    pub circle: bool,
    pub active: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum OverlayAction {
    Continue,
    Close,
    Pin,
    /// The user answered the hint card's first-close prompt; the app updates
    /// the persisted settings and applies them.
    ShortcutHintsClosed {
        hide_forever: bool,
    },
}

/// State of the curve-profile row in the tone panel.
#[derive(Default)]
struct ToneMapUi {
    name: String,
    input_open: bool,
    focus: bool,
    list_open: bool,
    entries: Vec<std::path::PathBuf>,
    status: String,
}

/// Which side of each modifier key is currently held. Used to match
/// side-specific shortcut modifiers (left/right Shift/Ctrl/Alt/Super).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct HeldModifierSides {
    pub(super) shift_left: bool,
    pub(super) shift_right: bool,
    pub(super) control_left: bool,
    pub(super) control_right: bool,
    pub(super) alt_left: bool,
    pub(super) alt_right: bool,
    pub(super) super_left: bool,
    pub(super) super_right: bool,
}

impl HeldModifierSides {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn update(&mut self, code: KeyCode, pressed: bool) {
        match code {
            KeyCode::ShiftLeft => self.shift_left = pressed,
            KeyCode::ShiftRight => self.shift_right = pressed,
            KeyCode::ControlLeft => self.control_left = pressed,
            KeyCode::ControlRight => self.control_right = pressed,
            KeyCode::AltLeft => self.alt_left = pressed,
            KeyCode::AltRight => self.alt_right = pressed,
            KeyCode::SuperLeft => self.super_left = pressed,
            KeyCode::SuperRight => self.super_right = pressed,
            _ => {}
        }
    }

    pub(super) fn clear_released(&mut self, modifiers: ModifiersState) {
        if !modifiers.shift_key() {
            self.shift_left = false;
            self.shift_right = false;
        }
        if !modifiers.control_key() {
            self.control_left = false;
            self.control_right = false;
        }
        if !modifiers.alt_key() {
            self.alt_left = false;
            self.alt_right = false;
        }
        if !modifiers.super_key() {
            self.super_left = false;
            self.super_right = false;
        }
    }

    fn resolve(held: bool, left: bool, right: bool) -> iris_config::ModifierSide {
        if !held {
            return iris_config::ModifierSide::Any;
        }
        match (left, right) {
            (true, false) => iris_config::ModifierSide::Left,
            (false, true) => iris_config::ModifierSide::Right,
            _ => iris_config::ModifierSide::Any,
        }
    }

    pub(super) fn shift_side(&self, held: bool) -> iris_config::ModifierSide {
        Self::resolve(held, self.shift_left, self.shift_right)
    }

    pub(super) fn control_side(&self, held: bool) -> iris_config::ModifierSide {
        Self::resolve(held, self.control_left, self.control_right)
    }

    pub(super) fn alt_side(&self, held: bool) -> iris_config::ModifierSide {
        Self::resolve(held, self.alt_left, self.alt_right)
    }

    pub(super) fn super_side(&self, held: bool) -> iris_config::ModifierSide {
        Self::resolve(held, self.super_left, self.super_right)
    }
}

/// A cached annotation-free pixel patch around the pointer. GPU readback is
/// blocking, so the loupe reuses this patch until the pointer leaves it.
struct PickerPatch {
    rect: RectI,
    rgba: Vec<u8>,
}

/// Magnifier / eyedropper state.
struct ColorPicker {
    settings: iris_config::RuntimeSettings,
    format_index: usize,

    /// True while there is no selection, or forced by a caller; synced from
    /// the selection at the start of each event and render.
    always_show: bool,
    patch: Option<PickerPatch>,
    /// Short transient confirmation ("颜色已应用" / "坐标已复制").
    status: Option<(String, Instant)>,
}

impl ColorPicker {
    fn new(settings: iris_config::RuntimeSettings) -> Self {
        Self {
            settings,
            format_index: 0,

            always_show: true,
            patch: None,
            status: None,
        }
    }

    fn active(&self, alt: bool) -> bool {
        self.always_show || (self.settings.color_picker_on_alt && alt)
    }

    fn formats(&self) -> impl Iterator<Item = iris_core::ColorFormat> + '_ {
        self.settings.color_formats.into_iter().flatten()
    }

    fn format(&self) -> iris_core::ColorFormat {
        let formats: Vec<_> = self.formats().collect();
        formats
            .get(self.format_index.min(formats.len().saturating_sub(1)))
            .copied()
            .unwrap_or(iris_core::ColorFormat::HashHex)
    }

    fn cycle_format(&mut self) {
        let count = self.formats().count().max(1);
        self.format_index = (self.format_index + 1) % count;
    }

    fn rgb(&self, local: PointF) -> Option<[u8; 3]> {
        let patch = self.patch.as_ref()?;
        let x = local.x.floor() as i32 - patch.rect.x;
        let y = local.y.floor() as i32 - patch.rect.y;
        if x < 0 || y < 0 {
            return None;
        }
        let (w, h) = (
            patch.rect.width_u32() as usize,
            patch.rect.height_u32() as usize,
        );
        if x as usize >= w || y as usize >= h {
            return None;
        }
        let offset = (y as usize * w + x as usize) * 4;
        let bytes = patch.rgba.get(offset..offset + 3)?;
        Some([bytes[0], bytes[1], bytes[2]])
    }
}

/// Compact detected-element summary shown in the magnifier readout card.
pub(super) struct PickerElement {
    pub title: String,
    pub kind_label: String,
    pub size_label: String,
    pub process: String,
    pub timing: String,
}

struct PickerView {
    rgb: Option<[u8; 3]>,
    patch: Option<(RectI, Vec<u8>)>,
    coordinate: PointI,
    coordinates: bool,
    format: iris_core::ColorFormat,
    zoom: u32,
    grid: bool,
    crosshair: bool,
    center_box: bool,
    selection_outline: Option<RectF>,
    guide_color: [u8; 3],
    smooth: bool,
    hint: Option<String>,
    status: Option<String>,
    element: Option<PickerElement>,
}
#[derive(Clone)]
enum DragState {
    Move {
        start: PointF,
        original: Annotation,
        dirty: bool,
    },
    Handle {
        handle: Handle,
        start: PointF,
        original: Annotation,
        dirty: bool,
    },
}

/// Runtime settings and resolved element preferences for [`run`].
pub struct RunOptions {
    pub settings: iris_config::RuntimeSettings,
    pub element_prefs: ElementPreferences,
}

/// Standalone runner used by `--overlay` (development / diagnostics).
pub fn run(
    event_loop: EventLoop<()>,
    frame: CapturedFrame,
    demo: bool,
    platform: Platform,
    ocr: Arc<OcrService>,
    host: &mut dyn RendererHost,
    options: RunOptions,
) -> Result<(), String> {
    struct Dev<'a> {
        frame: Option<CapturedFrame>,
        demo: bool,

        settings: iris_config::RuntimeSettings,
        element_prefs: ElementPreferences,
        platform: Platform,
        ocr: Arc<OcrService>,
        host: &'a mut dyn RendererHost,
        session: Option<OverlaySession>,
        error: Option<String>,
    }
    impl ApplicationHandler for Dev<'_> {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.session.is_some() {
                return;
            }
            let Some(frame) = self.frame.take() else {
                return;
            };
            let mut session = OverlaySession::new(
                event_loop,
                frame,
                self.demo,
                None,
                self.platform.clone(),
                self.ocr.clone(),
                self.host,
            );
            if let Ok(session) = &mut session {
                session.set_runtime_settings(self.settings.clone(), self.element_prefs);
            }
            match session {
                Ok(session) => {
                    session.window().request_redraw();
                    self.session = Some(session);
                }
                Err(err) => {
                    self.error = Some(format!("overlay init failed: {err}"));
                    event_loop.exit();
                }
            }
        }

        fn window_event(
            &mut self,
            event_loop: &ActiveEventLoop,
            _id: WindowId,
            event: WindowEvent,
        ) {
            if let Some(session) = self.session.as_mut()
                && matches!(
                    session.handle_event(event_loop, &event),
                    OverlayAction::Close
                )
            {
                if session.render_failed() {
                    self.error = Some("overlay rendering failed".into());
                }
                event_loop.exit();
            }
        }

        fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
            if let Some(session) = &self.session
                && let Some(deadline) = session.deadline()
            {
                if Instant::now() >= deadline {
                    session.window().request_redraw();
                } else {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
                }
            }
        }
    }

    let mut app = Dev {
        frame: Some(frame),
        demo,
        settings: options.settings,
        element_prefs: options.element_prefs,

        platform,
        ocr,
        host,
        session: None,
        error: None,
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    app.error.map_or(Ok(()), Err)
}

pub struct RasterCacheEntry {
    annotation: Annotation,
    draws: Vec<MaskDraw>,
}

pub struct OverlaySession {
    window: Arc<Window>,
    renderer: Box<dyn OverlayRenderer>,
    platform: Platform,
    ocr: Arc<OcrService>,
    ui: UiState,
    raster: MaskRasterizer,
    /// Per-index CPU mask cache; masks share `Arc<[u8]>` so unchanged
    /// annotations skip tiny-skia rasterization during drags/rebuilds.
    raster_cache: Vec<Option<RasterCacheEntry>>,
    annotations: Vec<Annotation>,
    history: Vec<(Vec<Annotation>, u32)>,
    redo: Vec<(Vec<Annotation>, u32)>,
    draft: Option<Annotation>,
    draft_start: Option<PointF>,
    /// Last brush point appended while Shift was held (for straight segments).
    shift_anchor: Option<PointF>,
    /// Polyline in-progress nodes (click sequence); empty when idle.
    polyline_points: Vec<PointF>,
    polyline_press: Option<PointF>,
    selected: Option<usize>,
    drag: Option<DragState>,
    /// Effect annotation with an active GPU preview while dragged/resized.
    editing_effect: Option<usize>,
    /// Last time a live drag rebuilt the GPU stack (throttles expensive effects).
    last_drag_rebuild: Option<Instant>,
    /// Last time a live effect preview was submitted (throttles draft/edit preview).
    last_effect_preview: Option<Instant>,
    /// One selected-annotation style gesture already pushed an undo snapshot.
    style_edit_active: bool,
    /// Deferred style rebuild while a style slider is held.
    style_dirty: bool,
    left_down: bool,
    /// A Text press that becomes inline editing when released without a drag.
    pending_text_edit: Option<usize>,
    handle_marks: Vec<HandleMark>,
    hot_handle: Option<Handle>,
    number_next: u32,
    text_editor: Option<TextEditor>,
    prompt: Option<PromptEditor>,
    confirm_clear: bool,
    tone: ToneMapSettings,
    /// Display-derived defaults for the reset button.
    tone_default: ToneMapSettings,
    tone_map: ToneMapUi,
    show_tone_panel: bool,
    tone_dirty: bool,
    /// Last drawn curve-panel rect (points); clicks inside must not start a selection.
    tone_panel_rect: Option<egui::Rect>,
    /// Last drawn text editor rect (points).
    text_editor_rect: Option<egui::Rect>,
    /// Last drawn prompt rect (points).
    prompt_rect: Option<egui::Rect>,
    /// Native monitor handle this window was created on; reuse must match.
    monitor: isize,
    /// Physical screen bounds of the monitor this overlay covers.
    monitor_bounds: RectI,
    /// Platform-resolved element-detection preferences (set with settings).
    element_prefs: ElementPreferences,
    /// Window/UI element detection (`Tab` toggles, `Shift+Tab` window-only).
    element_mode: bool,
    /// Snapshot has been rebuilt for this session.
    element_configured: bool,
    element_only_window: bool,
    /// Highlight-only rectangle from the detector; a click confirms it.
    element_preview: Option<RectF>,
    element_result: Option<ElementDetection>,
    element_sequence: u64,
    element_point: PointI,
    /// Hold-Alt magnifier and eyedropper state.
    picker: ColorPicker,
    /// Save policy shared with the pin UI and the settings page.
    save: iris_config::SaveSettings,
    /// Overlay-only shortcuts, refreshed whenever settings are applied.
    shortcuts: ShotShortcuts,
    /// Auto-save has already produced a backup for this screenshot.
    auto_saved: bool,
    /// Bottom-left shortcut help card; reset to the env default each shot.
    show_shortcut_hints: bool,
    /// Skip the blocking base readback on the first frame so the window can
    /// present immediately; sampling happens on the next repaint.
    picker_defer_sample: bool,
    /// Close-button rect of the hint card (points), for hit-testing.
    hint_close_rect: Option<egui::Rect>,
    /// First-close confirmation for the hint card is open.
    hint_close_prompt: bool,
    /// Action produced inside the egui pass, returned on the next event.
    pending_action: Option<OverlayAction>,
    active: bool,
    /// The first frame of this show has been presented; the platform may now
    /// make the window visible.
    revealed: bool,
    /// Request timestamp for the current shot, consumed on first presentation.
    shot_requested_at: Option<Instant>,
    /// Number of consecutive occluded surface acquisitions since show.
    occluded_retries: u32,
    /// Set when the canvas render failed (device/surface lost); do not reuse
    /// this overlay's GPU for the next shot.
    render_failed: bool,
    /// Park stage 2: swapchain and egui target were trimmed to 1×1.
    trimmed: bool,
    cursor: PointF,
    modifiers: ModifiersState,
    modifier_sides: HeldModifierSides,
    drag_start: Option<PointF>,
    selection: Option<RectF>,
    /// Edge handle currently being dragged.
    resize_drag: Option<RectEdge>,
    /// `(anchor, selection at press)` while dragging inside the selection.
    move_drag: Option<(PointF, RectF)>,
    /// `(press point, selection before press)` while resizing from outside.
    extend_drag: Option<(PointF, RectF)>,
    /// Edge handle under the cursor (highlighted in the overlay).
    hover_edge: Option<RectEdge>,
    /// Last left press inside the selection, for double-click copy.
    last_click: Option<(Instant, PointF)>,
    /// Last left press anywhere, for annotation double-click actions.
    last_press: Option<(Instant, PointF)>,
    /// Annotation placed by a click-only press `(release time, index)`, so a
    /// double-click copy can undo the stray dot / number its first click left.
    click_commit: Option<(Instant, usize)>,
    /// QR codes found in the current selection, in frame pixel coordinates.
    qr_codes: Vec<QrCode>,
    qr_task: AsyncResult<Vec<QrCode>>,
    qr_selection: Option<RectI>,
    ocr_task: Option<OcrResultHandle>,
    /// Selection rect belonging to the in-flight OCR request. A result is only
    /// shown if the active selection still matches it.
    ocr_selection: Option<RectI>,
    /// Last structured OCR result for this shot, rendered as selectable line
    /// boxes on the screenshot while it matches the active selection.
    ocr_document: Option<OcrDocument>,
    /// Physical frame position of the OCR crop origin (document pixel offset).
    ocr_offset: PointI,
    /// Text selection over the OCR line boxes.
    ocr_text: ocr_text::OcrTextSelection,
    /// Last OCR text press `(time, cursor, count)` for double/triple clicks.
    ocr_last_press: Option<(Instant, PointF, u8)>,
    /// Open right-click menu anchor in physical frame pixels.
    ocr_menu: Option<PointF>,
    /// Last drawn right-click menu rect in logical points.
    ocr_menu_rect: Option<egui::Rect>,
    popup: ResultPopup,
    popup_rect: Option<egui::Rect>,
    deadline: Option<Instant>,
}

impl OverlaySession {
    /// An HDR display can supply an SDR screenshot through a fallback path.
    fn frame_is_hdr(&self) -> bool {
        self.renderer.frame().is_some_and(|frame| frame.hdr)
    }

    /// True while the OCR tool is active.
    pub(super) fn ocr_mode(&self) -> bool {
        self.ui.tool == Tool::Ocr
    }

    /// Active OCR document drawn as selectable text boxes for the current
    /// selection, with the frame-space offset of its crop origin.
    pub(super) fn active_ocr_text(&self) -> Option<(&OcrDocument, PointI)> {
        let selection = self.selection?;
        self.ocr_selection
            .filter(|rect| *rect == selection.to_rect_i())?;
        self.ocr_document.as_ref().map(|doc| (doc, self.ocr_offset))
    }

    /// Last structured OCR result for this shot. The v1.0 UI still renders the
    /// plain text popup; v1.1 can build its text layer from this document.
    pub fn ocr_document(&self) -> Option<&OcrDocument> {
        self.ocr_document.as_ref()
    }
}

fn frame_allows_shortcut(id: ShotShortcutId, hdr: bool) -> bool {
    hdr || !matches!(
        id,
        ShotShortcutId::HdrCurve | ShotShortcutId::ExposureDown | ShotShortcutId::ExposureUp
    )
}

fn rect_between(a: PointF, b: PointF) -> RectF {
    RectF {
        x: a.x.min(b.x),
        y: a.y.min(b.y),
        w: (a.x - b.x).abs(),
        h: (a.y - b.y).abs(),
    }
}

fn to_pos(p: PointF, scale: f32) -> egui::Pos2 {
    egui::pos2(p.x / scale, p.y / scale)
}

fn to_color(c: LinearRgba) -> Color32 {
    let q = |v: f32| (srgb_oetf(v).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(q(c.r), q(c.g), q(c.b), (c.a * 255.0).round() as u8)
}

/// Annotations are stored in linear sRGB (canvas = 8-bit SDR), so the UI
/// preview only needs the OETF.
fn preview_color(c: LinearRgba) -> Color32 {
    to_color(c)
}

#[cfg(test)]
mod tests {
    use super::annotations::{renumber_numbers, snap_angle, snap_square};
    use super::handles::resize_rect;
    use super::input::{
        hotkey_matches, hotkey_matches_with_sides, next_group_tool, outside_resize_icon,
    };
    use super::*;

    #[test]
    fn sdr_shortcuts_skip_only_live_tone_mapping() {
        use ShotShortcutId::{ExposureDown, ExposureUp, HdrCurve};
        for (id, _) in ShotShortcuts::default().entries() {
            assert!(frame_allows_shortcut(id, true));
            assert_eq!(
                frame_allows_shortcut(id, false),
                ![HdrCurve, ExposureDown, ExposureUp].contains(&id)
            );
        }
    }

    #[test]
    fn overlay_shortcuts_match_main_keyboard_digits_and_platform_modifiers() {
        let keys = ShotShortcuts::default();
        let plain = ModifiersState::empty();
        assert!(hotkey_matches(
            &keys.select,
            &Key::Character("1".into()),
            PhysicalKey::Code(KeyCode::Digit1),
            plain
        ));
        assert!(!hotkey_matches(
            &keys.select,
            &Key::Character("1".into()),
            PhysicalKey::Code(KeyCode::Numpad1),
            plain
        ));
        assert!(!hotkey_matches(
            &keys.select,
            &Key::Character("2".into()),
            PhysicalKey::Code(KeyCode::Digit2),
            plain
        ));
        let command_shift = if cfg!(target_os = "macos") {
            ModifiersState::SUPER | ModifiersState::SHIFT
        } else {
            ModifiersState::CONTROL | ModifiersState::SHIFT
        };
        assert!(hotkey_matches(
            &keys.redo,
            &Key::Character("Z".into()),
            PhysicalKey::Code(KeyCode::KeyZ),
            command_shift
        ));
        assert!(!hotkey_matches(
            &keys.undo,
            &Key::Character("Z".into()),
            PhysicalKey::Code(KeyCode::KeyZ),
            command_shift
        ));
        // Option/Alt can change the logical character on macOS; physical
        // letters remain a valid fallback.
        let mut option_binding = keys.select.clone();
        option_binding.modifiers.alt = true;
        option_binding.key = "Q".into();
        assert!(hotkey_matches(
            &option_binding,
            &Key::Character("œ".into()),
            PhysicalKey::Code(KeyCode::KeyQ),
            ModifiersState::ALT
        ));
        assert!(hotkey_matches(
            &keys.cycle_color_format,
            &Key::Named(NamedKey::Shift),
            PhysicalKey::Code(KeyCode::ShiftLeft),
            ModifiersState::SHIFT
        ));
        assert!(hotkey_matches(
            &keys.exposure_up,
            &Key::Character("]".into()),
            PhysicalKey::Code(KeyCode::BracketRight),
            plain
        ));
        assert!(hotkey_matches(
            &keys.toggle_elements,
            &Key::Named(NamedKey::Tab),
            PhysicalKey::Code(KeyCode::Tab),
            plain
        ));
        assert!(hotkey_matches(
            &keys.window_only_elements,
            &Key::Named(NamedKey::Tab),
            PhysicalKey::Code(KeyCode::Tab),
            ModifiersState::SHIFT
        ));
        assert!(!hotkey_matches(
            &keys.toggle_elements,
            &Key::Named(NamedKey::Tab),
            PhysicalKey::Code(KeyCode::Tab),
            ModifiersState::SHIFT
        ));
        assert!(hotkey_matches(
            &keys.cancel,
            &Key::Named(NamedKey::Escape),
            PhysicalKey::Code(KeyCode::Escape),
            plain
        ));
        let mut delete = keys.cancel.clone();
        delete.key = "Delete".into();
        assert!(hotkey_matches(
            &delete,
            &Key::Named(NamedKey::Delete),
            PhysicalKey::Code(KeyCode::Delete),
            plain
        ));
        let mut numpad = keys.select.clone();
        numpad.key = "Numpad1".into();
        assert!(hotkey_matches(
            &numpad,
            &Key::Character("1".into()),
            PhysicalKey::Code(KeyCode::Numpad1),
            plain
        ));
        assert!(!hotkey_matches(
            &keys.select,
            &Key::Character("1".into()),
            PhysicalKey::Code(KeyCode::Numpad1),
            plain
        ));
        let mut right_alt = keys.select.clone();
        right_alt.key = "A".into();
        right_alt.modifiers.alt = true;
        right_alt.modifiers.alt_side = iris_config::ModifierSide::Right;
        let mut sides = HeldModifierSides::default();
        sides.update(KeyCode::AltRight, true);
        assert!(hotkey_matches_with_sides(
            &right_alt,
            &Key::Character("å".into()),
            PhysicalKey::Code(KeyCode::KeyA),
            ModifiersState::ALT,
            &sides
        ));
        let mut wrong_sides = HeldModifierSides::default();
        wrong_sides.update(KeyCode::AltLeft, true);
        assert!(!hotkey_matches_with_sides(
            &right_alt,
            &Key::Character("å".into()),
            PhysicalKey::Code(KeyCode::KeyA),
            ModifiersState::ALT,
            &wrong_sides
        ));
        let mut right_shift_tab = keys.window_only_elements.clone();
        right_shift_tab.modifiers.shift_side = iris_config::ModifierSide::Right;
        let mut shift_sides = HeldModifierSides::default();
        shift_sides.update(KeyCode::ShiftRight, true);
        assert!(hotkey_matches_with_sides(
            &right_shift_tab,
            &Key::Named(NamedKey::Tab),
            PhysicalKey::Code(KeyCode::Tab),
            ModifiersState::SHIFT,
            &shift_sides
        ));
        let mut left_shift_sides = HeldModifierSides::default();
        left_shift_sides.update(KeyCode::ShiftLeft, true);
        assert!(!hotkey_matches_with_sides(
            &right_shift_tab,
            &Key::Named(NamedKey::Tab),
            PhysicalKey::Code(KeyCode::Tab),
            ModifiersState::SHIFT,
            &left_shift_sides
        ));
        let standalone_right_shift = Hotkey {
            modifiers: Modifier::NONE,
            key: "ShiftRight".into(),
        };
        assert!(hotkey_matches(
            &standalone_right_shift,
            &Key::Named(NamedKey::Shift),
            PhysicalKey::Code(KeyCode::ShiftRight),
            ModifiersState::SHIFT
        ));
        assert!(!hotkey_matches(
            &standalone_right_shift,
            &Key::Named(NamedKey::Shift),
            PhysicalKey::Code(KeyCode::ShiftLeft),
            ModifiersState::SHIFT
        ));
    }

    #[test]
    fn multi_mode_groups_cycle_in_order() {
        let geometry = [Tool::Rect, Tool::Ellipse, Tool::Spotlight];
        assert_eq!(next_group_tool(Tool::Select, &geometry), Tool::Rect);
        assert_eq!(next_group_tool(Tool::Rect, &geometry), Tool::Ellipse);
        assert_eq!(next_group_tool(Tool::Ellipse, &geometry), Tool::Spotlight);
        assert_eq!(next_group_tool(Tool::Spotlight, &geometry), Tool::Rect);
        let privacy = [Tool::Mosaic, Tool::Blur];
        assert_eq!(next_group_tool(Tool::Mosaic, &privacy), Tool::Blur);
        assert_eq!(next_group_tool(Tool::Blur, &privacy), Tool::Mosaic);
    }

    #[test]
    fn tool_tooltips_reflect_custom_shortcuts() {
        let keys = ShotShortcuts::default();
        assert_eq!(Tool::Rect.tip(&keys), "Rectangle (2 cycles)");
        let keys = ShotShortcuts {
            rect: Hotkey {
                modifiers: Modifier::NONE,
                key: "R".into(),
            },
            ..ShotShortcuts::default()
        };
        assert_eq!(Tool::Rect.tip(&keys), "Rectangle (R)");
        assert_eq!(Tool::Ellipse.tip(&keys), "Ellipse (2 cycles)");
    }

    #[test]
    fn outside_cursor_matches_the_eight_regions() {
        let rect = RectF::new(100.0, 100.0, 200.0, 100.0);
        let at = |x, y| PointF { x, y };
        // Directly above / below, anywhere along the box width.
        assert_eq!(
            outside_resize_icon(rect, at(120.0, 50.0)),
            CursorIcon::NsResize
        );
        assert_eq!(
            outside_resize_icon(rect, at(280.0, 250.0)),
            CursorIcon::NsResize
        );
        // Directly left / right, anywhere along the box height.
        assert_eq!(
            outside_resize_icon(rect, at(50.0, 120.0)),
            CursorIcon::EwResize
        );
        assert_eq!(
            outside_resize_icon(rect, at(350.0, 180.0)),
            CursorIcon::EwResize
        );
        // Diagonal corners.
        assert_eq!(
            outside_resize_icon(rect, at(50.0, 50.0)),
            CursorIcon::NwseResize
        );
        assert_eq!(
            outside_resize_icon(rect, at(350.0, 50.0)),
            CursorIcon::NeswResize
        );
        assert_eq!(
            outside_resize_icon(rect, at(50.0, 250.0)),
            CursorIcon::NeswResize
        );
        assert_eq!(
            outside_resize_icon(rect, at(350.0, 250.0)),
            CursorIcon::NwseResize
        );
    }

    #[test]
    fn tool_paint_settings_are_independent() {
        let mut ui = UiState::default();
        ui.select_tool(Tool::Rect);
        ui.stroke_px = 9.0;
        ui.color_index = 2;
        ui.line_style = LineStyle::Dashed;
        ui.opacity = 0.4;
        ui.select_tool(Tool::Arrow);
        assert_eq!(ui.stroke_px, 3.0);
        assert_eq!(ui.color_index, 0);
        assert_eq!(ui.line_style, LineStyle::Solid);
        assert_eq!(ui.opacity, 1.0);
        ui.select_tool(Tool::Highlighter);
        assert_eq!(ui.stroke_px, 18.0);
        ui.select_tool(Tool::Rect);
        assert_eq!(ui.stroke_px, 9.0);
        assert_eq!(ui.color_index, 2);
        assert_eq!(ui.line_style, LineStyle::Dashed);
        assert_eq!(ui.opacity, 0.4);
        ui.select_tool(Tool::Ocr);
        assert_eq!(ui.tool, Tool::Ocr);
        assert_eq!(ui.stroke_px, 9.0);
        ui.select_tool(Tool::Arrow);
        assert_eq!(ui.tool, Tool::Arrow);
        assert_eq!(ui.stroke_px, 3.0);
        // The toolbar's privacy button restores the last privacy tool.
        ui.select_tool(Tool::Blur);
        ui.select_tool(Tool::Text);
        assert_eq!(ui.last_privacy, Tool::Blur);
    }

    #[test]
    fn resize_handles_keep_opposite_edges() {
        let rect = RectF::new(10.0, 10.0, 100.0, 50.0);
        assert_eq!(
            resize_rect(rect, Handle::Corner(0), PointF { x: 0.0, y: 0.0 }, false),
            RectF::new(0.0, 0.0, 110.0, 60.0)
        );
        assert_eq!(
            resize_rect(rect, Handle::Edge(1), PointF { x: 200.0, y: 99.0 }, false),
            RectF::new(10.0, 10.0, 190.0, 50.0)
        );
    }

    #[test]
    fn picker_visibility_follows_alt_and_selection_override() {
        let mut picker = ColorPicker::new(iris_config::RuntimeSettings::default());
        picker.always_show = false;
        assert!(!picker.active(false));
        assert!(picker.active(true));
        picker.settings.color_picker_on_alt = false;
        assert!(!picker.active(true));
        picker.always_show = true;
        assert!(picker.active(false));
    }

    #[test]
    fn picker_format_cycles_only_enabled_entries() {
        let mut settings = iris_config::RuntimeSettings::default();
        settings.color_formats[2] = Some(iris_core::ColorFormat::Hsv);
        let mut picker = ColorPicker::new(settings);
        assert_eq!(picker.format(), iris_core::ColorFormat::Rgb);
        picker.cycle_format();
        assert_eq!(picker.format(), iris_core::ColorFormat::HashHex);
        picker.cycle_format();
        assert_eq!(picker.format(), iris_core::ColorFormat::Hsv);
        picker.cycle_format();
        assert_eq!(picker.format(), iris_core::ColorFormat::Rgb);
    }

    #[test]
    fn picker_reads_centre_pixel_from_cached_patch() {
        let mut picker = ColorPicker::new(iris_config::RuntimeSettings::default());
        let mut rgba = vec![0u8; 4 * 4 * 4];
        rgba[20..23].copy_from_slice(&[25, 26, 27]);
        picker.patch = Some(PickerPatch {
            rect: RectI::new(100, 200, 4, 4),
            rgba,
        });
        assert_eq!(
            picker.rgb(PointF { x: 101.4, y: 201.9 }),
            Some([25, 26, 27])
        );
        assert_eq!(picker.rgb(PointF { x: 99.0, y: 201.0 }), None);
    }

    fn number(n: u32, form: NumberForm) -> Annotation {
        Annotation::Number {
            center: PointF { x: 0.0, y: 0.0 },
            n,
            color: LinearRgba::opaque(1.0, 1.0, 1.0),
            form,
            style: NumberStyle::FilledCircle,
            size: 24.0,
            arrow: None,
            arrow_width: 0.0,
            label: None,
        }
    }

    fn numbers(annotations: &[Annotation]) -> Vec<u32> {
        annotations
            .iter()
            .map(|ann| match ann {
                Annotation::Number { n, .. } => *n,
                _ => panic!("test only builds numbers"),
            })
            .collect()
    }

    #[test]
    fn number_delete_closes_the_contiguous_gap() {
        let mut annotations = vec![number(3, NumberForm::Arabic), number(4, NumberForm::Arabic)];
        renumber_numbers(&mut annotations, 2, NumberForm::Arabic);
        assert_eq!(numbers(&annotations), vec![2, 3]);
    }

    #[test]
    fn number_delete_keeps_sparse_numbering() {
        let mut annotations = vec![number(3, NumberForm::Arabic), number(5, NumberForm::Arabic)];
        renumber_numbers(&mut annotations, 2, NumberForm::Arabic);
        assert_eq!(numbers(&annotations), vec![3, 5]);
    }

    #[test]
    fn number_delete_only_renumbers_the_same_form() {
        let mut annotations = vec![number(3, NumberForm::Arabic), number(3, NumberForm::Roman)];
        renumber_numbers(&mut annotations, 2, NumberForm::Arabic);
        assert_eq!(numbers(&annotations), vec![2, 3]);
    }

    #[test]
    fn shift_snaps_arrows_to_45_degree_steps() {
        let from = PointF { x: 10.0, y: 10.0 };
        // Without shift the endpoint is untouched.
        assert_eq!(
            snap_angle(false, from, PointF { x: 33.0, y: 12.0 }),
            PointF { x: 33.0, y: 12.0 }
        );
        // A drag shorter than one pixel cannot be snapped.
        assert_eq!(
            snap_angle(true, from, PointF { x: 10.4, y: 10.2 }),
            PointF { x: 10.4, y: 10.2 }
        );
        // An exact 45-degree drag stays on the diagonal.
        let p = snap_angle(true, from, PointF { x: 20.0, y: 20.0 });
        assert!((p.x - 20.0).abs() < 1e-3 && (p.y - 20.0).abs() < 1e-3);
        // A shallower drag (atan2(12, 20) ~ 31 degrees) quantizes up to 45.
        let p = snap_angle(true, from, PointF { x: 30.0, y: 22.0 });
        assert!((p.x - p.y).abs() < 1e-3);
    }

    #[test]
    fn shift_constrains_rectangles_to_squares() {
        let a = PointF { x: 10.0, y: 10.0 };
        // Without shift: the plain bounding rect.
        assert_eq!(
            snap_square(false, a, PointF { x: 30.0, y: 25.0 }),
            RectF::new(10.0, 10.0, 20.0, 15.0)
        );
        // With shift: square with the larger side, keeping the drag direction.
        assert_eq!(
            snap_square(true, a, PointF { x: 30.0, y: 25.0 }),
            RectF::new(10.0, 10.0, 20.0, 20.0)
        );
        // Dragging up-left keeps the square on that side.
        assert_eq!(
            snap_square(true, a, PointF { x: 0.0, y: 25.0 }),
            RectF::new(-5.0, 10.0, 15.0, 15.0)
        );
    }
}
