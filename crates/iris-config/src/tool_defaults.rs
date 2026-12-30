//! Per-tool starting styles, edited by the settings panel.
//!
//! Values mirror `UiState::default()` in `iris-ui`; keeping them as pure data
//! here lets the settings page edit/persist them without depending on egui.

use iris_core::annotation::{
    ArrowKind, EndMarker, HighlighterBlend, HighlighterMode, LineStyle, MosaicMode, NumberForm,
    NumberStyle, TextWrap,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolDefaults {
    pub color_index: usize,
    pub custom_color: [u8; 3],
    pub custom_active: bool,
    pub stroke_px: f32,
    /// Highlighter starts wider than the other tools.
    pub highlighter_stroke_px: f32,
    pub font_px: f32,
    pub opacity: f32,
    pub line_style: LineStyle,
    pub fill: bool,
    pub corner: f32,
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
}

impl Default for ToolDefaults {
    fn default() -> Self {
        Self {
            color_index: 0,
            custom_color: [0xFF, 0x3B, 0x30],
            custom_active: false,
            stroke_px: 3.0,
            highlighter_stroke_px: 18.0,
            font_px: 28.0,
            opacity: 1.0,
            line_style: LineStyle::Solid,
            fill: false,
            corner: 0.0,
            arrow_kind: ArrowKind::Straight,
            arrow_double: false,
            polyline_curve: false,
            polyline_fill: false,
            start_marker: EndMarker::None,
            end_marker: EndMarker::Arrow,
            text_bold: false,
            text_italic: false,
            text_outline: false,
            text_outline_px: 2.0,
            text_background: false,
            text_bg_opacity: 0.8,
            text_bg_corner: 4.0,
            text_bg_padding: 4.0,
            text_family: None,
            text_wrap: TextWrap::Word,
            number_form: NumberForm::Arabic,
            number_style: NumberStyle::FilledCircle,
            number_size: 48.0,
            number_arrow: false,
            number_arrow_width: 3.0,
            mosaic_mode: MosaicMode::Mosaic,
            mosaic_strength: 12.0,
            mosaic_brush: false,
            mosaic_brush_px: 24.0,
            highlight_mode: HighlighterMode::Line,
            highlight_blend: HighlighterBlend::Multiply,
            highlight_snap: false,
            eraser_rect: false,
            eraser_px: 12.0,
            spotlight_ellipse: false,
            spotlight_corner: 0.0,
            spotlight_opacity: 0.7,
            spotlight_stroke: false,
            smooth_pen: true,
        }
    }
}

impl ToolDefaults {
    /// Clamp numeric fields to the same ranges the toolbar sliders expose.
    /// Called after JSON import so a hand-edited file cannot produce absurd
    /// font sizes or invisible strokes.
    pub fn sanitized(mut self) -> Self {
        let clamp = |v: f32, lo: f32, hi: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        let defaults = Self::default();
        self.color_index = self.color_index.min(7);
        self.stroke_px = clamp(self.stroke_px, 1.0, 64.0, defaults.stroke_px);
        self.highlighter_stroke_px = clamp(
            self.highlighter_stroke_px,
            1.0,
            64.0,
            defaults.highlighter_stroke_px,
        );
        self.font_px = clamp(self.font_px, 8.0, 200.0, defaults.font_px);
        self.opacity = clamp(self.opacity, 0.05, 1.0, defaults.opacity);
        self.corner = clamp(self.corner, 0.0, 120.0, defaults.corner);
        self.text_outline_px = clamp(self.text_outline_px, 0.0, 24.0, defaults.text_outline_px);
        self.text_bg_opacity = clamp(self.text_bg_opacity, 0.05, 1.0, defaults.text_bg_opacity);
        self.text_bg_corner = clamp(self.text_bg_corner, 0.0, 120.0, defaults.text_bg_corner);
        self.text_bg_padding = clamp(self.text_bg_padding, 0.0, 64.0, defaults.text_bg_padding);
        self.number_size = clamp(self.number_size, 8.0, 200.0, defaults.number_size);
        self.number_arrow_width = clamp(
            self.number_arrow_width,
            1.0,
            12.0,
            defaults.number_arrow_width,
        );
        self.mosaic_strength = clamp(self.mosaic_strength, 1.0, 64.0, defaults.mosaic_strength);
        self.mosaic_brush_px = clamp(self.mosaic_brush_px, 4.0, 128.0, defaults.mosaic_brush_px);
        self.eraser_px = clamp(self.eraser_px, 2.0, 96.0, defaults.eraser_px);
        self.spotlight_corner = clamp(self.spotlight_corner, 0.0, 120.0, defaults.spotlight_corner);
        self.spotlight_opacity = clamp(
            self.spotlight_opacity,
            0.05,
            1.0,
            defaults.spotlight_opacity,
        );
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_toolbar() {
        let tools = ToolDefaults::default();
        assert_eq!(tools.stroke_px, 3.0);
        assert_eq!(tools.highlighter_stroke_px, 18.0);
        assert_eq!(tools.font_px, 28.0);
        assert_eq!(tools.number_size, 48.0);
        assert_eq!(tools.mosaic_strength, 12.0);
    }

    #[test]
    fn import_clamps_out_of_range_values() {
        let tools = ToolDefaults {
            stroke_px: -5.0,
            font_px: f32::NAN,
            opacity: 9.0,
            text_bg_corner: -2.0,
            text_bg_padding: 100.0,
            ..ToolDefaults::default()
        }
        .sanitized();
        assert_eq!(tools.stroke_px, 1.0);
        assert_eq!(tools.font_px, 28.0);
        assert_eq!(tools.opacity, 1.0);
        assert_eq!(tools.text_bg_corner, 0.0);
        assert_eq!(tools.text_bg_padding, 64.0);
    }
}
