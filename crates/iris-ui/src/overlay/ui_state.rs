//! Per-tool paint styles and the shared toolbar UI state.

use super::*;
use iris_config::ToolDefaults;

const TOOL_COUNT: usize = 13;

/// Colours/stroke settings remembered independently for every tool.
#[derive(Clone, Copy)]
struct PaintStyle {
    color_index: usize,
    custom_color: [u8; 3],
    custom_active: bool,
    stroke_px: f32,
    opacity: f32,
    line_style: LineStyle,
    fill: bool,
    corner: f32,
}

impl Default for PaintStyle {
    fn default() -> Self {
        Self {
            color_index: 0,
            custom_color: [0xFF, 0x3B, 0x30],
            custom_active: false,
            stroke_px: 3.0,
            opacity: 1.0,
            line_style: LineStyle::Solid,
            fill: false,
            corner: 0.0,
        }
    }
}

impl PaintStyle {
    fn for_defaults(defaults: &ToolDefaults, tool: Tool) -> Self {
        Self {
            color_index: defaults.color_index,
            custom_color: defaults.custom_color,
            custom_active: defaults.custom_active,
            stroke_px: if tool == Tool::Highlighter {
                defaults.highlighter_stroke_px
            } else {
                defaults.stroke_px
            },
            opacity: defaults.opacity,
            line_style: defaults.line_style,
            fill: defaults.fill,
            corner: defaults.corner,
        }
    }
}

pub struct UiState {
    pub tool: Tool,
    pub last_geometry: Tool,
    pub last_arrow: Tool,
    pub last_pencil: Tool,
    pub last_privacy: Tool,
    pub color_index: usize,
    pub custom_color: [u8; 3],
    pub custom_active: bool,
    pub stroke_px: f32,
    pub font_px: f32,
    pub opacity: f32,
    pub line_style: LineStyle,
    pub fill: bool,
    pub corner: f32,
    styles: [PaintStyle; TOOL_COUNT],
    pub arrow_kind: ArrowKind,
    pub arrow_double: bool,
    pub polyline_curve: bool,
    pub polyline_fill: bool,
    pub start_marker: EndMarker,
    pub end_marker: EndMarker,
    pub text_bold: bool,
    pub text_italic: bool,
    pub text_outline: bool,
    pub text_outline_px: f32,
    pub text_background: bool,
    pub text_bg_opacity: f32,
    pub text_bg_corner: f32,
    pub text_bg_padding: f32,
    pub text_family: Option<String>,
    pub text_wrap: TextWrap,
    pub font_families: Vec<String>,
    pub number_form: NumberForm,
    pub number_style: NumberStyle,
    pub number_size: f32,
    pub number_arrow: bool,
    pub number_arrow_width: f32,
    pub mosaic_mode: MosaicMode,
    pub mosaic_strength: f32,
    pub mosaic_brush: bool,
    pub mosaic_brush_px: f32,
    pub highlight_mode: HighlighterMode,
    pub highlight_blend: HighlighterBlend,
    pub highlight_snap: bool,
    pub eraser_rect: bool,
    pub eraser_px: f32,
    pub spotlight_ellipse: bool,
    pub spotlight_corner: f32,
    pub spotlight_opacity: f32,
    pub spotlight_stroke: bool,
    pub smooth_pen: bool,
    pub close_requested: bool,
    /// Set by Ctrl+T or the toolbar's 贴图 button; consumed by `handle_event`.
    pub pin_requested: bool,

    pub(super) toolbar_id: egui::Id,
    /// Toolbar rect in points, updated while the toolbar is visible.
    pub(super) toolbar_rect: Option<egui::Rect>,
    /// Open secondary-menu rect, so its clicks never reach the canvas.
    pub menu_rect: Option<egui::Rect>,
}

impl Default for UiState {
    fn default() -> Self {
        Self::from_defaults(&ToolDefaults::default())
    }
}

impl UiState {
    /// Construct toolbar state from persisted settings instead of literals.
    pub fn from_defaults(defaults: &ToolDefaults) -> Self {
        let mut state = Self {
            tool: Tool::Select,
            last_geometry: Tool::Rect,
            last_arrow: Tool::Arrow,
            last_pencil: Tool::Pen,
            last_privacy: Tool::Mosaic,
            color_index: defaults.color_index,
            custom_color: defaults.custom_color,
            custom_active: defaults.custom_active,
            stroke_px: defaults.stroke_px,
            font_px: defaults.font_px,
            opacity: defaults.opacity,
            line_style: defaults.line_style,
            fill: defaults.fill,
            corner: defaults.corner,
            arrow_kind: defaults.arrow_kind,
            arrow_double: defaults.arrow_double,
            polyline_curve: defaults.polyline_curve,
            polyline_fill: defaults.polyline_fill,
            start_marker: defaults.start_marker,
            end_marker: defaults.end_marker,
            text_bold: defaults.text_bold,
            text_italic: defaults.text_italic,
            text_outline: defaults.text_outline,
            text_outline_px: defaults.text_outline_px,
            text_background: defaults.text_background,
            text_bg_opacity: defaults.text_bg_opacity,
            text_bg_corner: defaults.text_bg_corner,
            text_bg_padding: defaults.text_bg_padding,
            text_family: defaults.text_family.clone(),
            text_wrap: defaults.text_wrap,
            font_families: Vec::new(),
            number_form: defaults.number_form,
            number_style: defaults.number_style,
            number_size: defaults.number_size,
            number_arrow: defaults.number_arrow,
            number_arrow_width: defaults.number_arrow_width,
            mosaic_mode: defaults.mosaic_mode,
            mosaic_strength: defaults.mosaic_strength,
            mosaic_brush: defaults.mosaic_brush,
            mosaic_brush_px: defaults.mosaic_brush_px,
            highlight_mode: defaults.highlight_mode,
            highlight_blend: defaults.highlight_blend,
            highlight_snap: defaults.highlight_snap,
            eraser_rect: defaults.eraser_rect,
            eraser_px: defaults.eraser_px,
            spotlight_ellipse: defaults.spotlight_ellipse,
            spotlight_corner: defaults.spotlight_corner,
            spotlight_opacity: defaults.spotlight_opacity,
            spotlight_stroke: defaults.spotlight_stroke,
            smooth_pen: defaults.smooth_pen,
            close_requested: false,
            pin_requested: false,
            toolbar_id: egui::Id::unique("toolbar"),
            toolbar_rect: None,
            menu_rect: None,
            styles: [PaintStyle::default(); TOOL_COUNT],
        };
        state.apply_defaults(defaults);
        state
    }

    /// Apply settings without discarding the active tool or current draft.
    pub fn apply_defaults(&mut self, defaults: &ToolDefaults) {
        self.color_index = defaults.color_index;
        self.custom_color = defaults.custom_color;
        self.custom_active = defaults.custom_active;
        self.stroke_px = defaults.stroke_px;
        self.font_px = defaults.font_px;
        self.opacity = defaults.opacity;
        self.line_style = defaults.line_style;
        self.fill = defaults.fill;
        self.corner = defaults.corner;
        self.arrow_kind = defaults.arrow_kind;
        self.arrow_double = defaults.arrow_double;
        self.polyline_curve = defaults.polyline_curve;
        self.polyline_fill = defaults.polyline_fill;
        self.start_marker = defaults.start_marker;
        self.end_marker = defaults.end_marker;
        self.text_bold = defaults.text_bold;
        self.text_italic = defaults.text_italic;
        self.text_outline = defaults.text_outline;
        self.text_outline_px = defaults.text_outline_px;
        self.text_background = defaults.text_background;
        self.text_bg_opacity = defaults.text_bg_opacity;
        self.text_bg_corner = defaults.text_bg_corner;
        self.text_bg_padding = defaults.text_bg_padding;
        self.text_family = defaults.text_family.clone();
        self.text_wrap = defaults.text_wrap;
        self.number_form = defaults.number_form;
        self.number_style = defaults.number_style;
        self.number_size = defaults.number_size;
        self.number_arrow = defaults.number_arrow;
        self.number_arrow_width = defaults.number_arrow_width;
        self.mosaic_mode = defaults.mosaic_mode;
        self.mosaic_strength = defaults.mosaic_strength;
        self.mosaic_brush = defaults.mosaic_brush;
        self.mosaic_brush_px = defaults.mosaic_brush_px;
        self.highlight_mode = defaults.highlight_mode;
        self.highlight_blend = defaults.highlight_blend;
        self.highlight_snap = defaults.highlight_snap;
        self.eraser_rect = defaults.eraser_rect;
        self.eraser_px = defaults.eraser_px;
        self.spotlight_ellipse = defaults.spotlight_ellipse;
        self.spotlight_corner = defaults.spotlight_corner;
        self.spotlight_opacity = defaults.spotlight_opacity;
        self.spotlight_stroke = defaults.spotlight_stroke;
        self.smooth_pen = defaults.smooth_pen;
        for tool in Tool::ALL {
            self.styles[tool as usize] = PaintStyle::for_defaults(defaults, tool);
        }
    }
}

impl UiState {
    pub fn current_color(&self) -> LinearRgba {
        let [r, g, b] = if self.custom_active {
            self.custom_color
        } else {
            COLORS[self.color_index.min(COLORS.len() - 1)]
        };
        LinearRgba::opaque(
            srgb_eotf(r as f32 / 255.0),
            srgb_eotf(g as f32 / 255.0),
            srgb_eotf(b as f32 / 255.0),
        )
    }

    /// Persist the live colour/stroke fields into the active tool's slot.
    pub(super) fn remember_style(&mut self) {
        self.styles[self.tool as usize] = PaintStyle {
            color_index: self.color_index,
            custom_color: self.custom_color,
            custom_active: self.custom_active,
            stroke_px: self.stroke_px,
            opacity: self.opacity,
            line_style: self.line_style,
            fill: self.fill,
            corner: self.corner,
        };
    }

    fn apply_paint_style(&mut self, style: PaintStyle) {
        self.color_index = style.color_index;
        self.custom_color = style.custom_color;
        self.custom_active = style.custom_active;
        self.stroke_px = style.stroke_px;
        self.opacity = style.opacity;
        self.line_style = style.line_style;
        self.fill = style.fill;
        self.corner = style.corner;
    }

    /// Switch tools, keeping each tool's colour, width, opacity and line style.
    pub fn select_tool(&mut self, tool: Tool) {
        if self.tool == tool {
            return;
        }
        if self.tool != Tool::Ocr {
            self.remember_style();
        }
        self.tool = tool;
        if tool == Tool::Ocr {
            return;
        }
        let style = self.styles[tool as usize];
        self.apply_paint_style(style);
        match tool.group() {
            ToolGroup::Geometry => self.last_geometry = tool,
            ToolGroup::Arrow => self.last_arrow = tool,
            ToolGroup::Pencil => self.last_pencil = tool,
            ToolGroup::Privacy => self.last_privacy = tool,
            _ => {}
        }
    }

    pub(super) fn stroke(&self) -> Stroke {
        Stroke {
            color: self.current_color(),
            width: self.stroke_px,
            style: self.line_style,
            opacity: self.opacity,
        }
    }

    pub(super) fn text_style(&self) -> TextStyle {
        TextStyle {
            color: self.current_color(),
            font_px: self.font_px,
            family: self.text_family.clone(),
            bold: self.text_bold,
            italic: self.text_italic,
            stroke: self.text_outline.then(|| TextStroke {
                color: LinearRgba::opaque(0.0, 0.0, 0.0),
                width: self.text_outline_px,
            }),
            background: self.text_background.then(|| TextBackground {
                color: self.current_color(),
                opacity: self.text_bg_opacity,
                corner: self.text_bg_corner,
                padding: self.text_bg_padding,
            }),
        }
    }
}
