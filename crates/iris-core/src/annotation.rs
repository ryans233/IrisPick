//! Annotation model. All coordinates are physical image pixels.
//!
//! Annotation tools include geometry (rounded rect,
//! ellipse sector/ring), arrows (seven head styles, curvature, inline comment),
//! polylines (curve, wave, end markers, fill), pencil, highlighter (line/rect),
//! text (stroke, background, pointer, wrap), serial numbers (five forms, five
//! skins), mosaic/blur/solid effects (rect or brush), spotlight and eraser.

use crate::color::LinearRgba;
use crate::geometry::{PointF, RectF};
use serde::{Deserialize, Serialize};

/// Line dash pattern. `Wave` is a synthesized sinusoid, not a dash pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineStyle {
    Solid,
    Dashed,
    Dotted,
    DashDot,
    DashDotDot,
    Wave,
}

impl LineStyle {
    pub const ALL: [LineStyle; 6] = [
        LineStyle::Solid,
        LineStyle::Dashed,
        LineStyle::Dotted,
        LineStyle::DashDot,
        LineStyle::DashDotDot,
        LineStyle::Wave,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LineStyle::Solid => iris_i18n::t("Solid"),
            LineStyle::Dashed => iris_i18n::t("Dashed"),
            LineStyle::Dotted => iris_i18n::t("Dotted"),
            LineStyle::DashDot => iris_i18n::t("Dash-dot"),
            LineStyle::DashDotDot => iris_i18n::t("Dash-dot-dot"),
            LineStyle::Wave => iris_i18n::t("Wavy"),
        }
    }
}

/// A stroked outline plus its opacity.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub color: LinearRgba,
    pub width: f32,
    pub style: LineStyle,
    /// Multiplies the colour alpha (0..=1).
    pub opacity: f32,
}

impl Stroke {
    pub fn new(color: LinearRgba, width: f32) -> Self {
        Self {
            color,
            width,
            style: LineStyle::Solid,
            opacity: 1.0,
        }
    }

    pub fn color_with_opacity(&self) -> LinearRgba {
        LinearRgba {
            a: self.color.a * self.opacity.clamp(0.0, 1.0),
            ..self.color
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryShape {
    Rect,
    Ellipse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArrowKind {
    Straight,
    Line,
    Solid,
    Outline,
    Filled,
    DimensionLine,
    DimensionArrow,
}

impl ArrowKind {
    pub const ALL: [ArrowKind; 7] = [
        ArrowKind::Straight,
        ArrowKind::Line,
        ArrowKind::Solid,
        ArrowKind::Outline,
        ArrowKind::Filled,
        ArrowKind::DimensionLine,
        ArrowKind::DimensionArrow,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ArrowKind::Straight => iris_i18n::t("Straight arrow"),
            ArrowKind::Line => iris_i18n::t("Line arrow"),
            ArrowKind::Solid => iris_i18n::t("Solid arrow"),
            ArrowKind::Outline => iris_i18n::t("Arrow outline"),
            ArrowKind::Filled => iris_i18n::t("Arrow fill"),
            ArrowKind::DimensionLine => iris_i18n::t("Dimension line"),
            ArrowKind::DimensionArrow => iris_i18n::t("Dimension arrow"),
        }
    }

    /// Only the three head styles document a single/double variant.
    pub fn supports_double(self) -> bool {
        matches!(
            self,
            ArrowKind::Straight | ArrowKind::Line | ArrowKind::Solid
        )
    }

    pub fn label_pair(self, double: bool) -> &'static str {
        match (self, double) {
            (ArrowKind::Straight, false) => iris_i18n::t("Straight arrow"),
            (ArrowKind::Straight, true) => iris_i18n::t("Straight double arrow"),
            (ArrowKind::Line, false) => iris_i18n::t("Line arrow"),
            (ArrowKind::Line, true) => iris_i18n::t("Line double arrow"),
            (ArrowKind::Solid, false) => iris_i18n::t("Solid arrow"),
            (ArrowKind::Solid, true) => iris_i18n::t("Solid double arrow"),
            (kind, _) => kind.label(),
        }
    }
}

/// End decoration for polylines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndMarker {
    None,
    Arrow,
    Dot,
    Diamond,
    Slash,
    Cross,
}

impl EndMarker {
    pub const ALL: [EndMarker; 6] = [
        EndMarker::None,
        EndMarker::Arrow,
        EndMarker::Dot,
        EndMarker::Diamond,
        EndMarker::Slash,
        EndMarker::Cross,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EndMarker::None => iris_i18n::t("None"),
            EndMarker::Arrow => iris_i18n::t("Arrow"),
            EndMarker::Dot => iris_i18n::t("Dot"),
            EndMarker::Diamond => iris_i18n::t("Diamond"),
            EndMarker::Slash => iris_i18n::t("Slash"),
            EndMarker::Cross => iris_i18n::t("Cross"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArrowText {
    pub text: String,
    pub follow: bool,
    pub font_px: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: Option<LinearRgba>,
    pub background: Option<LinearRgba>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighlighterMode {
    Line,
    Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighlighterBlend {
    Multiply,
    Translucent,
}

impl HighlighterBlend {
    pub fn label(self) -> &'static str {
        match self {
            HighlighterBlend::Multiply => iris_i18n::t("Multiply"),
            HighlighterBlend::Translucent => iris_i18n::t("Translucent"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextWrap {
    None,
    Anywhere,
    Word,
}

impl TextWrap {
    pub fn label(self) -> &'static str {
        match self {
            TextWrap::None => iris_i18n::t("No wrap"),
            TextWrap::Anywhere => iris_i18n::t("Wrap anywhere"),
            TextWrap::Word => iris_i18n::t("Wrap at words or anywhere"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextStroke {
    pub color: LinearRgba,
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextBackground {
    pub color: LinearRgba,
    pub opacity: f32,
    pub corner: f32,
    pub padding: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub color: LinearRgba,
    pub font_px: f32,
    /// `None` uses the platform sans family.
    pub family: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub stroke: Option<TextStroke>,
    pub background: Option<TextBackground>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberForm {
    Arabic,
    Roman,
    LowerLetter,
    UpperLetter,
    Chinese,
}

impl NumberForm {
    pub const ALL: [NumberForm; 5] = [
        NumberForm::Arabic,
        NumberForm::Roman,
        NumberForm::LowerLetter,
        NumberForm::UpperLetter,
        NumberForm::Chinese,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NumberForm::Arabic => iris_i18n::t("Arabic numerals"),
            NumberForm::Roman => iris_i18n::t("Roman numerals"),
            NumberForm::LowerLetter => iris_i18n::t("Lowercase letters"),
            NumberForm::UpperLetter => iris_i18n::t("Uppercase letters"),
            NumberForm::Chinese => iris_i18n::t("Chinese numerals"),
        }
    }

    /// Render `n` (1-based) in this form.
    pub fn format(self, n: u32) -> String {
        match self {
            NumberForm::Arabic => n.to_string(),
            NumberForm::Roman => roman(n),
            NumberForm::LowerLetter => letter(n).to_ascii_lowercase(),
            NumberForm::UpperLetter => letter(n),
            NumberForm::Chinese => chinese(n),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberStyle {
    FilledCircle,
    StrokedCircle,
    HollowCircle,
    TextOnly,
    RoundedSquare,
}

impl NumberStyle {
    pub const ALL: [NumberStyle; 5] = [
        NumberStyle::FilledCircle,
        NumberStyle::StrokedCircle,
        NumberStyle::HollowCircle,
        NumberStyle::TextOnly,
        NumberStyle::RoundedSquare,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NumberStyle::FilledCircle => iris_i18n::t("Filled circle"),
            NumberStyle::StrokedCircle => iris_i18n::t("Stroked circle"),
            NumberStyle::HollowCircle => iris_i18n::t("Hollow circle"),
            NumberStyle::TextOnly => iris_i18n::t("Text only"),
            NumberStyle::RoundedSquare => iris_i18n::t("Rounded square"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumberLabel {
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MosaicMode {
    Mosaic,
    Blur,
    Solid,
}

impl MosaicMode {
    pub fn label(self) -> &'static str {
        match self {
            MosaicMode::Mosaic => iris_i18n::t("Mosaic"),
            MosaicMode::Blur => iris_i18n::t("Blur"),
            MosaicMode::Solid => iris_i18n::t("Solid fill"),
        }
    }
}

/// Shape covered by mosaic/blur/eraser.
#[derive(Clone, Debug, PartialEq)]
pub enum EffectArea {
    Rect(RectF),
    Brush { points: Vec<PointF>, width: f32 },
}

impl EffectArea {
    pub fn bounds(&self) -> RectF {
        match self {
            EffectArea::Rect(rect) => *rect,
            EffectArea::Brush { points, width } => pad(points_bounds(points), width * 0.5),
        }
    }

    pub fn is_brush(&self) -> bool {
        matches!(self, EffectArea::Brush { .. })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Annotation {
    Geometry {
        rect: RectF,
        shape: GeometryShape,
        /// Rectangle corner radius in pixels (ignored for ellipses).
        corner: f32,
        /// Ellipse gap start in degrees (0 = 3 o'clock, clockwise).
        start_deg: f32,
        /// Ellipse sweep in degrees; 360 draws a full ellipse.
        sweep_deg: f32,
        /// Ellipse inner radius ratio (0 = sector, >0 = ring).
        inner: f32,
        stroke: Stroke,
        fill: Option<LinearRgba>,
        /// Radians around `rect` centre.
        rotation: f32,
    },
    Arrow {
        from: PointF,
        to: PointF,
        /// Midpoint offset perpendicular to the chord, in pixels.
        curve: f32,
        kind: ArrowKind,
        double: bool,
        stroke: Stroke,
        text: Option<ArrowText>,
    },
    Polyline {
        points: Vec<PointF>,
        curve: bool,
        fill: Option<LinearRgba>,
        start: EndMarker,
        end: EndMarker,
        stroke: Stroke,
    },
    Pen {
        points: Vec<PointF>,
        stroke: Stroke,
        /// Catmull-Rom smoothing ("smooth stroke", default on).
        smooth: bool,
    },
    Highlighter {
        mode: HighlighterMode,
        points: Vec<PointF>,
        color: LinearRgba,
        width: f32,
        blend: HighlighterBlend,
        opacity: f32,
    },
    Text {
        origin: PointF,
        text: String,
        style: TextStyle,
        rotation: f32,
        pointer: Option<PointF>,
        wrap: TextWrap,
    },
    Number {
        center: PointF,
        n: u32,
        color: LinearRgba,
        form: NumberForm,
        style: NumberStyle,
        size: f32,
        arrow: Option<PointF>,
        arrow_width: f32,
        label: Option<NumberLabel>,
    },
    Spotlight {
        rect: RectF,
        ellipse: bool,
        corner: f32,
        /// Darkness of the mask outside the region (0..=1).
        opacity: f32,
        stroke: Option<Stroke>,
    },
    Effect {
        area: EffectArea,
        mode: MosaicMode,
        /// Mosaic block scale / blur radius / unused for solid.
        strength: f32,
        color: LinearRgba,
        /// Rounded-corner radius for rectangle effects (brush ignores it).
        corner: f32,
        /// Radians around the rectangle centre; brush strokes ignore it.
        rotation: f32,
    },
    Eraser {
        area: EffectArea,
    },
}

impl Annotation {
    /// True for annotations that are composited as image effects rather than
    /// tinted masks.
    pub fn is_effect(&self) -> bool {
        matches!(
            self,
            Annotation::Effect { .. } | Annotation::Spotlight { .. } | Annotation::Eraser { .. }
        )
    }

    /// Primary colour used by the overlay preview.
    pub fn color(&self) -> Option<LinearRgba> {
        match self {
            Annotation::Geometry { stroke, fill, .. } => {
                Some(fill.unwrap_or_else(|| stroke.color_with_opacity()))
            }
            Annotation::Arrow { stroke, .. } => Some(stroke.color_with_opacity()),
            Annotation::Polyline { stroke, fill, .. } => {
                Some(fill.unwrap_or_else(|| stroke.color_with_opacity()))
            }
            Annotation::Pen { stroke, .. } => Some(stroke.color_with_opacity()),
            Annotation::Highlighter { color, opacity, .. } => Some(LinearRgba {
                a: color.a * opacity,
                ..*color
            }),
            Annotation::Text { style, .. } => Some(style.color),
            Annotation::Number { color, .. } => Some(*color),
            Annotation::Spotlight { stroke, .. } => stroke.as_ref().map(|s| s.color_with_opacity()),
            Annotation::Effect { mode, color, .. } => {
                matches!(mode, MosaicMode::Solid).then_some(*color)
            }
            Annotation::Eraser { .. } => None,
        }
    }

    pub fn stroke(&self) -> Option<&Stroke> {
        match self {
            Annotation::Geometry { stroke, .. }
            | Annotation::Arrow { stroke, .. }
            | Annotation::Polyline { stroke, .. }
            | Annotation::Pen { stroke, .. } => Some(stroke),
            Annotation::Spotlight { stroke, .. } => stroke.as_ref(),
            _ => None,
        }
    }

    pub fn set_stroke_color(&mut self, color: LinearRgba) {
        match self {
            Annotation::Geometry { stroke, .. }
            | Annotation::Arrow { stroke, .. }
            | Annotation::Polyline { stroke, .. }
            | Annotation::Pen { stroke, .. } => stroke.color = color,
            Annotation::Highlighter { color: c, .. } => *c = color,
            Annotation::Text { style, .. } => style.color = color,
            Annotation::Number { color: c, .. } => *c = color,
            Annotation::Spotlight {
                stroke: Some(stroke),
                ..
            } => stroke.color = color,
            Annotation::Effect { color: c, .. } => *c = color,
            _ => {}
        }
    }

    pub fn set_line_style(&mut self, style: LineStyle) {
        if let Some(stroke) = self.stroke_mut() {
            stroke.style = style;
        }
    }

    fn stroke_mut(&mut self) -> Option<&mut Stroke> {
        match self {
            Annotation::Geometry { stroke, .. }
            | Annotation::Arrow { stroke, .. }
            | Annotation::Polyline { stroke, .. }
            | Annotation::Pen { stroke, .. } => Some(stroke),
            Annotation::Spotlight { stroke, .. } => stroke.as_mut(),
            _ => None,
        }
    }

    pub fn set_width(&mut self, width: f32) {
        match self {
            Annotation::Geometry { stroke, .. }
            | Annotation::Arrow { stroke, .. }
            | Annotation::Polyline { stroke, .. }
            | Annotation::Pen { stroke, .. } => stroke.width = width,
            Annotation::Highlighter { width: w, .. } => *w = width,
            Annotation::Spotlight {
                stroke: Some(stroke),
                ..
            } => stroke.width = width,
            _ => {}
        }
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        let opacity = opacity.clamp(0.0, 1.0);
        match self {
            Annotation::Geometry { stroke, fill, .. } => {
                stroke.opacity = opacity;
                if let Some(fill) = fill {
                    fill.a = opacity;
                }
            }
            Annotation::Arrow { stroke, .. }
            | Annotation::Polyline { stroke, .. }
            | Annotation::Pen { stroke, .. } => stroke.opacity = opacity,
            Annotation::Highlighter { opacity: o, .. } => *o = opacity,
            Annotation::Text { style, .. } => style.color.a = opacity,
            Annotation::Number { color, .. } => color.a = opacity,
            Annotation::Spotlight { opacity: o, .. } => *o = opacity,
            Annotation::Effect { color, .. } => color.a = opacity,
            Annotation::Eraser { .. } => {}
        }
    }

    pub fn rotation(&self) -> f32 {
        match self {
            Annotation::Geometry { rotation, .. }
            | Annotation::Text { rotation, .. }
            | Annotation::Effect { rotation, .. } => *rotation,
            _ => 0.0,
        }
    }

    pub fn set_rotation(&mut self, radians: f32) {
        match self {
            Annotation::Geometry { rotation, .. }
            | Annotation::Text { rotation, .. }
            | Annotation::Effect { rotation, .. } => {
                *rotation = radians;
            }
            _ => {}
        }
    }

    /// Editable rectangle, when the annotation has one.
    pub fn rect(&self) -> Option<RectF> {
        match self {
            Annotation::Geometry { rect, .. } => Some(*rect),
            Annotation::Spotlight { rect, .. } => Some(*rect),
            Annotation::Effect {
                area: EffectArea::Rect(rect),
                ..
            }
            | Annotation::Eraser {
                area: EffectArea::Rect(rect),
            } => Some(*rect),
            Annotation::Text {
                origin,
                text,
                style,
                ..
            } => {
                let (w, h) = rough_text_size(text, style.font_px);
                let pad = text_box_padding(style);
                Some(RectF::new(
                    origin.x - pad,
                    origin.y - pad,
                    w + pad * 2.0,
                    h + pad * 2.0,
                ))
            }
            Annotation::Highlighter {
                mode: HighlighterMode::Rect,
                points,
                ..
            } => Some(points_bounds(points)),
            Annotation::Number {
                center,
                size,
                arrow,
                label,
                ..
            } => {
                let r = *size * 0.5;
                let mut rect = RectF::new(center.x - r, center.y - r, *size, *size);
                if let Some(arrow) = arrow {
                    rect = rect.united_point(*arrow);
                }
                if let Some(label) = label {
                    let (w, h) = rough_text_size(&label.text, *size * 0.6);
                    rect = rect.united_point(PointF {
                        x: center.x + r + 8.0 + w,
                        y: center.y + h * 0.5,
                    });
                }
                Some(rect)
            }
            _ => None,
        }
    }

    pub fn set_rect(&mut self, rect: RectF) {
        match self {
            Annotation::Geometry { rect: r, .. } => *r = rect,
            Annotation::Spotlight { rect: r, .. } => *r = rect,
            Annotation::Effect {
                area: EffectArea::Rect(r),
                ..
            }
            | Annotation::Eraser {
                area: EffectArea::Rect(r),
            } => *r = rect,
            Annotation::Text {
                origin,
                text,
                style,
                rotation,
                pointer,
                wrap,
            } => {
                let pad = text_box_padding(style);
                let inner_w = (rect.w - pad * 2.0).max(1.0);
                let inner_h = (rect.h - pad * 2.0).max(1.0);
                let old = rough_text_size(text, style.font_px);
                let old_origin = *origin;
                *origin = PointF {
                    x: rect.x + pad,
                    y: rect.y + pad,
                };
                // Corner scaling changes the font, not the wrap box.
                let scale = (inner_h / old.1.max(1.0)).clamp(0.1, 16.0);
                style.font_px = (style.font_px * scale).clamp(6.0, 512.0);
                // Keep the pointer relative to the text box when resizing.
                if let Some(p) = pointer {
                    let sx = inner_w / old.0.max(1.0);
                    let sy = inner_h / old.1.max(1.0);
                    *p = PointF {
                        x: origin.x + (p.x - old_origin.x) * sx,
                        y: origin.y + (p.y - old_origin.y) * sy,
                    };
                    let _ = (rotation, wrap);
                }
            }
            Annotation::Highlighter {
                mode: HighlighterMode::Rect,
                points,
                ..
            } => {
                points.clear();
                points.push(PointF {
                    x: rect.x,
                    y: rect.y,
                });
                points.push(PointF {
                    x: rect.right(),
                    y: rect.bottom(),
                });
            }
            Annotation::Number {
                center,
                size,
                arrow,
                ..
            } => {
                *center = PointF {
                    x: rect.x + rect.w * 0.5,
                    y: rect.y + rect.h * 0.5,
                };
                *size = rect.w.max(rect.h);
                if let Some(arrow) = arrow {
                    *arrow = PointF {
                        x: rect.right(),
                        y: rect.bottom(),
                    };
                }
            }
            _ => {}
        }
    }

    /// Translate the whole annotation by `(dx, dy)`, clamped inside `bounds`.
    pub fn translate(&mut self, dx: f32, dy: f32, bounds: (f32, f32)) {
        let before = self.bounds();
        let nx = (before.x + dx).clamp(0.0, (bounds.0 - before.w).max(0.0));
        let ny = (before.y + dy).clamp(0.0, (bounds.1 - before.h).max(0.0));
        let dx = nx - before.x;
        let dy = ny - before.y;
        match self {
            Annotation::Geometry { rect, .. } => {
                rect.x += dx;
                rect.y += dy;
            }
            Annotation::Arrow { from, to, text, .. } => {
                from.x += dx;
                from.y += dy;
                to.x += dx;
                to.y += dy;
                if let Some(text) = text {
                    let _ = text;
                }
            }
            Annotation::Polyline { points, .. } | Annotation::Pen { points, .. } => {
                for p in points {
                    p.x += dx;
                    p.y += dy;
                }
            }
            Annotation::Highlighter { points, .. } => {
                for p in points {
                    p.x += dx;
                    p.y += dy;
                }
            }
            Annotation::Text {
                origin, pointer, ..
            } => {
                origin.x += dx;
                origin.y += dy;
                if let Some(p) = pointer {
                    p.x += dx;
                    p.y += dy;
                }
            }
            Annotation::Number {
                center,
                arrow,
                label,
                ..
            } => {
                center.x += dx;
                center.y += dy;
                if let Some(p) = arrow {
                    p.x += dx;
                    p.y += dy;
                }
                if let Some(label) = label {
                    let _ = label;
                }
            }
            Annotation::Spotlight { rect, .. } => {
                rect.x += dx;
                rect.y += dy;
            }
            Annotation::Effect { area, .. } | Annotation::Eraser { area } => match area {
                EffectArea::Rect(rect) => {
                    rect.x += dx;
                    rect.y += dy;
                }
                EffectArea::Brush { points, .. } => {
                    for p in points {
                        p.x += dx;
                        p.y += dy;
                    }
                }
            },
        }
    }

    /// Approximate bounds in image pixels, including stroke halo and arrowheads.
    pub fn bounds(&self) -> RectF {
        match self {
            Annotation::Geometry {
                rect,
                stroke,
                fill,
                rotation,
                shape,
                corner,
                ..
            } => {
                let mut r = rotate_rect(*rect, *rotation);
                let halo = if fill.is_some() {
                    0.0
                } else {
                    stroke.width * 0.5 + 2.0
                };
                r = pad(r, halo);
                let _ = (shape, corner);
                r
            }
            Annotation::Arrow {
                from,
                to,
                curve,
                kind,
                double,
                stroke,
                text,
                ..
            } => {
                let points = arrow_samples(*from, *to, *curve);
                let mut r = points_bounds(&points);
                let head = arrow_head_len(*kind, stroke.width);
                let tail = if *double
                    || matches!(kind, ArrowKind::DimensionLine | ArrowKind::DimensionArrow)
                {
                    head
                } else {
                    0.0
                };
                r = pad(r, stroke.width * 0.5 + head.max(tail) + 2.0);
                if let Some(text) = text {
                    let (w, h) = rough_text_size(&text.text, text.font_px);
                    let mid = arrow_midpoint(*from, *to, *curve);
                    r = unite(r, RectF::new(mid.x - w * 0.5, mid.y - h * 0.5, w, h));
                }
                r
            }
            Annotation::Polyline {
                points,
                stroke,
                fill,
                curve,
                start,
                end,
            } => {
                let mut r = points_bounds(points);
                if *curve {
                    r = pad(r, stroke.width * 2.0);
                }
                r = pad(r, stroke.width * 0.5 + 2.0);
                if fill.is_none() {
                    let head = stroke.width * 3.0;
                    let tail = if *start != EndMarker::None || *end != EndMarker::None {
                        head
                    } else {
                        0.0
                    };
                    r = pad(r, tail);
                }
                r
            }
            Annotation::Pen { points, stroke, .. } => {
                pad(points_bounds(points), stroke.width * 0.5 + 2.0)
            }
            Annotation::Highlighter { points, width, .. } => {
                pad(points_bounds(points), width * 0.5 + 2.0)
            }
            Annotation::Text {
                origin,
                text,
                style,
                rotation,
                pointer,
                ..
            } => {
                let (w, h) = rough_text_size(text, style.font_px);
                let pad_px = style
                    .background
                    .as_ref()
                    .map(|bg| bg.padding)
                    .unwrap_or(0.0)
                    + style.stroke.as_ref().map(|s| s.width).unwrap_or(0.0)
                    + 4.0;
                let mut r = RectF::new(origin.x, origin.y, w, h);
                if let Some(pointer) = pointer {
                    r = unite(r, points_bounds(&[PointF { ..*origin }, *pointer]));
                }
                r = pad(r, pad_px);
                if *rotation != 0.0 {
                    let center = PointF {
                        x: origin.x + w * 0.5,
                        y: origin.y + h * 0.5,
                    };
                    r = rotate_rect_about(r, center, *rotation);
                }
                r
            }
            Annotation::Number {
                center,
                size,
                arrow,
                label,
                form,
                n,
                ..
            } => {
                let r = *size * 0.5;
                let mut rect = RectF::new(center.x - r, center.y - r, *size, *size);
                if let Some(arrow) = arrow {
                    rect = unite(rect, points_bounds(&[*center, *arrow]));
                }
                if let Some(label) = label {
                    let (w, h) = rough_text_size(&label.text, *size * 0.6);
                    rect = unite(
                        rect,
                        RectF::new(center.x + r + 6.0, center.y - h * 0.5, w, h),
                    );
                }
                let text = form.format(*n);
                let (tw, th) = rough_text_size(&text, *size * 0.55);
                unite(
                    rect,
                    RectF::new(center.x - tw * 0.5, center.y - th * 0.5, tw, th),
                )
            }
            Annotation::Spotlight {
                rect,
                opacity: _,
                stroke,
                ..
            } => pad(
                *rect,
                stroke.as_ref().map(|s| s.width * 0.5 + 2.0).unwrap_or(0.0),
            ),
            Annotation::Effect { area, rotation, .. } => match area {
                EffectArea::Rect(rect) => rotate_rect(*rect, *rotation),
                EffectArea::Brush { .. } => area.bounds(),
            },
            Annotation::Eraser { area } => area.bounds(),
        }
    }

    /// Hit test for overlay selection. `tolerance` is in physical pixels.
    pub fn hit(&self, p: PointF, tolerance: f32) -> bool {
        match self {
            Annotation::Geometry {
                rect,
                rotation,
                shape,
                fill,
                stroke,
                ..
            } => {
                let local = unrotate_point(p, rect_center(*rect), *rotation);
                match shape {
                    GeometryShape::Rect => {
                        let hit = pad(*rect, tolerance + stroke.width * 0.5);
                        let _ = fill;
                        hit.contains_point(local)
                    }
                    GeometryShape::Ellipse => {
                        let cx = rect.x + rect.w * 0.5;
                        let cy = rect.y + rect.h * 0.5;
                        let rx = (rect.w * 0.5).max(1.0);
                        let ry = (rect.h * 0.5).max(1.0);
                        let dx = (local.x - cx) / rx;
                        let dy = (local.y - cy) / ry;
                        let outer = dx * dx + dy * dy;
                        let pad_ratio = (tolerance + stroke.width) / rx.min(ry);
                        if fill.is_some() {
                            outer <= 1.0 + pad_ratio
                        } else {
                            outer <= (1.0 + pad_ratio).powi(2)
                                && outer >= (1.0 - pad_ratio).max(0.0).powi(2)
                        }
                    }
                }
            }
            Annotation::Arrow {
                from,
                to,
                curve,
                stroke,
                ..
            } => {
                let points = arrow_samples(*from, *to, *curve);
                polyline_hit(&points, p, stroke.width * 0.5 + tolerance)
            }
            Annotation::Polyline { points, stroke, .. }
            | Annotation::Pen { points, stroke, .. } => {
                polyline_hit(points, p, stroke.width * 0.5 + tolerance)
            }
            Annotation::Highlighter { points, width, .. } => {
                polyline_hit(points, p, width * 0.5 + tolerance)
            }
            Annotation::Text { .. } => self.bounds().contains_point(p),
            Annotation::Number { center, size, .. } => {
                let r = *size * 0.5 + tolerance;
                let dx = p.x - center.x;
                let dy = p.y - center.y;
                dx * dx + dy * dy <= r * r || self.bounds().contains_point(p)
            }
            Annotation::Spotlight { rect, .. } => pad(*rect, tolerance).contains_point(p),
            Annotation::Effect { area, rotation, .. } => match area {
                EffectArea::Rect(rect) => {
                    let local = unrotate_point(p, rect_center(*rect), *rotation);
                    pad(*rect, tolerance).contains_point(local)
                }
                EffectArea::Brush { points, width } => {
                    polyline_hit(points, p, width * 0.5 + tolerance)
                }
            },
            Annotation::Eraser { area } => match area {
                EffectArea::Rect(rect) => pad(*rect, tolerance).contains_point(p),
                EffectArea::Brush { points, width } => {
                    polyline_hit(points, p, width * 0.5 + tolerance)
                }
            },
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Annotation::Geometry {
                shape: GeometryShape::Rect,
                ..
            } => iris_i18n::t("Rectangle"),
            Annotation::Geometry { .. } => iris_i18n::t("Ellipse"),
            Annotation::Arrow { .. } => iris_i18n::t("Arrow"),
            Annotation::Polyline { .. } => iris_i18n::t("Polyline"),
            Annotation::Pen { .. } => iris_i18n::t("Pen"),
            Annotation::Highlighter { .. } => iris_i18n::t("Highlighter"),
            Annotation::Text { .. } => iris_i18n::t("Text"),
            Annotation::Number { .. } => iris_i18n::t("Number"),
            Annotation::Spotlight { .. } => iris_i18n::t("Spotlight"),
            Annotation::Effect { .. } => iris_i18n::t("Mosaic"),
            Annotation::Eraser { .. } => iris_i18n::t("Eraser"),
        }
    }
}

fn pad(rect: RectF, by: f32) -> RectF {
    RectF::new(
        rect.x - by,
        rect.y - by,
        rect.w + by * 2.0,
        rect.h + by * 2.0,
    )
}

fn unite(a: RectF, b: RectF) -> RectF {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.right().max(b.right());
    let y1 = a.bottom().max(b.bottom());
    RectF::new(x0, y0, x1 - x0, y1 - y0)
}

pub fn points_bounds(points: &[PointF]) -> RectF {
    if points.is_empty() {
        return RectF::default();
    }
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for p in points {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    RectF::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

pub fn rect_center(rect: RectF) -> PointF {
    PointF {
        x: rect.x + rect.w * 0.5,
        y: rect.y + rect.h * 0.5,
    }
}

pub fn rotate_point(p: PointF, center: PointF, radians: f32) -> PointF {
    let (sin, cos) = radians.sin_cos();
    let dx = p.x - center.x;
    let dy = p.y - center.y;
    PointF {
        x: center.x + dx * cos - dy * sin,
        y: center.y + dx * sin + dy * cos,
    }
}

pub fn unrotate_point(p: PointF, center: PointF, radians: f32) -> PointF {
    rotate_point(p, center, -radians)
}

pub fn rotate_rect(rect: RectF, radians: f32) -> RectF {
    rotate_rect_about(rect, rect_center(rect), radians)
}

pub fn rotate_rect_about(rect: RectF, center: PointF, radians: f32) -> RectF {
    if radians == 0.0 {
        return rect;
    }
    let corners = [
        PointF {
            x: rect.x,
            y: rect.y,
        },
        PointF {
            x: rect.right(),
            y: rect.y,
        },
        PointF {
            x: rect.right(),
            y: rect.bottom(),
        },
        PointF {
            x: rect.x,
            y: rect.bottom(),
        },
    ];
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for corner in corners {
        let p = rotate_point(corner, center, radians);
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    RectF::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

/// Sample a quadratic arrow centreline.
pub fn arrow_samples(from: PointF, to: PointF, curve: f32) -> Vec<PointF> {
    let mid = arrow_midpoint(from, to, curve);
    // `mid` is the point at t=0.5, so recover the quadratic control point.
    let cx = mid.x * 2.0 - (from.x + to.x) * 0.5;
    let cy = mid.y * 2.0 - (from.y + to.y) * 0.5;
    let mut points = Vec::with_capacity(25);
    for i in 0..=24 {
        let t = i as f32 / 24.0;
        let mt = 1.0 - t;
        points.push(PointF {
            x: mt * mt * from.x + 2.0 * mt * t * cx + t * t * to.x,
            y: mt * mt * from.y + 2.0 * mt * t * cy + t * t * to.y,
        });
    }
    points
}

pub fn arrow_midpoint(from: PointF, to: PointF, curve: f32) -> PointF {
    let cx = (from.x + to.x) * 0.5;
    let cy = (from.y + to.y) * 0.5;
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    PointF {
        x: cx - dy / len * curve,
        y: cy + dx / len * curve,
    }
}

pub fn arrow_head_len(kind: ArrowKind, width: f32) -> f32 {
    match kind {
        ArrowKind::DimensionLine => width * 1.5 + 4.0,
        ArrowKind::Outline | ArrowKind::Filled => width * 1.8,
        _ => (width * 5.5).max(14.0),
    }
}

fn polyline_hit(points: &[PointF], p: PointF, tolerance: f32) -> bool {
    if points.len() == 1 {
        let dx = points[0].x - p.x;
        let dy = points[0].y - p.y;
        return dx * dx + dy * dy <= tolerance * tolerance;
    }
    points
        .windows(2)
        .any(|pair| distance_to_segment(p, pair[0], pair[1]) <= tolerance)
}

pub fn distance_to_segment(p: PointF, a: PointF, b: PointF) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx * dx + dy * dy;
    if len <= 1e-6 {
        return ((p.x - a.x).powi(2) + (p.y - a.y).powi(2)).sqrt();
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len).clamp(0.0, 1.0);
    let qx = a.x + dx * t;
    let qy = a.y + dy * t;
    ((p.x - qx).powi(2) + (p.y - qy).powi(2)).sqrt()
}

/// Rough text extents for hit-testing, handles and the egui preview. The real
/// mask uses shaped cosmic-text metrics; character-class advances keep CJK and
/// Latin boxes close to the rendered glyphs.
pub fn rough_text_size(text: &str, font_px: f32) -> (f32, f32) {
    let lines = text.lines().count().max(1) as f32;
    let widest = text
        .lines()
        .map(|line| line.chars().map(char_advance).sum::<f32>().max(0.35))
        .fold(1.0_f32, f32::max);
    (widest * font_px, lines * font_px * 1.28)
}

fn char_advance(c: char) -> f32 {
    if c == '\t' {
        return 1.8;
    }
    if c.is_whitespace() {
        return 0.34;
    }
    let cp = c as u32;
    let wide = matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
    );
    if wide {
        1.0
    } else if c.is_ascii() {
        if matches!(c, 'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!') {
            0.30
        } else if matches!(c, 'm' | 'w' | 'M' | 'W') {
            0.86
        } else {
            0.56
        }
    } else {
        0.72
    }
}

/// Background padding and outline halo that the selection box must include.
fn text_box_padding(style: &TextStyle) -> f32 {
    style
        .background
        .as_ref()
        .map(|bg| bg.padding)
        .unwrap_or(0.0)
        + style.stroke.as_ref().map(|s| s.width).unwrap_or(0.0)
        + 2.0
}

/// Roman numerals, clamped to a readable maximum.
pub fn roman(n: u32) -> String {
    const TABLE: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    if n == 0 || n > 3999 {
        return n.to_string();
    }
    let mut rest = n;
    let mut out = String::new();
    for (value, glyph) in TABLE {
        while rest >= value {
            out.push_str(glyph);
            rest -= value;
        }
    }
    out
}

/// Spreadsheet-style letters: 1 -> A, 26 -> Z, 27 -> AA.
pub fn letter(n: u32) -> String {
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    let mut rest = n;
    while rest > 0 {
        let rem = ((rest - 1) % 26) as u8;
        out.push((b'A' + rem) as char);
        rest = (rest - 1) / 26;
    }
    out.iter().rev().collect()
}

/// Chinese numerals for serial numbers (1..9999).
pub fn chinese(n: u32) -> String {
    const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    const UNITS: [&str; 4] = ["", "十", "百", "千"];
    if n == 0 {
        return DIGITS[0].into();
    }
    if n > 9999 {
        return n.to_string();
    }
    let chars: Vec<u32> = n
        .to_string()
        .chars()
        .map(|c| c.to_digit(10).unwrap_or(0))
        .collect();
    let mut out = String::new();
    let mut zero = false;
    for (i, digit) in chars.iter().enumerate() {
        let unit = chars.len() - 1 - i;
        if *digit == 0 {
            zero = !out.is_empty();
            continue;
        }
        if zero {
            out.push('零');
            zero = false;
        }
        // 10..19 read as 十X, not 一十X.
        if !(n < 20 && unit == 1 && *digit == 1 && out.is_empty()) {
            out.push_str(DIGITS[*digit as usize]);
        }
        out.push_str(UNITS[unit]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> Annotation {
        Annotation::Pen {
            points: vec![PointF { x: 10.0, y: 10.0 }, PointF { x: 20.0, y: 20.0 }],
            stroke: Stroke::new(LinearRgba::opaque(1.0, 0.0, 0.0), 4.0),
            smooth: true,
        }
    }

    #[test]
    fn bounds_cover_stroke() {
        let ann = line();
        let b = ann.bounds();
        assert!(b.x < 10.0 && b.right() > 20.0);
        assert!(!ann.is_effect());
        assert!(ann.hit(PointF { x: 15.0, y: 15.0 }, 2.0));
        assert!(!ann.hit(PointF { x: 40.0, y: 15.0 }, 2.0));
    }

    #[test]
    fn rotated_rect_bounds_grow() {
        let ann = Annotation::Geometry {
            rect: RectF::new(0.0, 0.0, 100.0, 50.0),
            shape: GeometryShape::Rect,
            corner: 0.0,
            start_deg: 0.0,
            sweep_deg: 360.0,
            inner: 0.0,
            stroke: Stroke::new(LinearRgba::opaque(1.0, 0.0, 0.0), 2.0),
            fill: None,
            rotation: std::f32::consts::FRAC_PI_2,
        };
        let b = ann.bounds();
        assert!(b.h > 98.0 && b.h < 112.0);
        assert!(b.w > 48.0 && b.w < 62.0);
    }

    #[test]
    fn text_extents_cover_cjk_and_padding() {
        let (cjk, h) = rough_text_size("文字", 32.0);
        assert!(cjk >= 62.0, "CJK width {cjk}");
        assert!(h >= 40.0);
        let style = TextStyle {
            color: LinearRgba::opaque(1.0, 1.0, 1.0),
            font_px: 32.0,
            family: None,
            bold: false,
            italic: false,
            stroke: Some(TextStroke {
                color: LinearRgba::opaque(0.0, 0.0, 0.0),
                width: 2.0,
            }),
            background: Some(TextBackground {
                color: LinearRgba::opaque(0.0, 0.0, 0.0),
                opacity: 0.8,
                corner: 4.0,
                padding: 6.0,
            }),
        };
        let ann = Annotation::Text {
            origin: PointF { x: 10.0, y: 10.0 },
            text: "文字".into(),
            style,
            rotation: 0.0,
            pointer: None,
            wrap: TextWrap::None,
        };
        let rect = ann.rect().unwrap();
        assert!(rect.w >= cjk + 16.0, "box {} text {cjk}", rect.w);
        assert!(rect.h >= h + 16.0);
    }

    #[test]
    fn number_forms() {
        assert_eq!(NumberForm::Roman.format(4), "IV");
        assert_eq!(NumberForm::Roman.format(9), "IX");
        assert_eq!(NumberForm::LowerLetter.format(1), "a");
        assert_eq!(NumberForm::LowerLetter.format(27), "aa");
        assert_eq!(NumberForm::UpperLetter.format(52), "AZ");
        assert_eq!(NumberForm::Chinese.format(1), "一");
        assert_eq!(NumberForm::Chinese.format(11), "十一");
        assert_eq!(NumberForm::Chinese.format(21), "二十一");
        assert_eq!(NumberForm::Chinese.format(105), "一百零五");
        assert_eq!(NumberForm::Arabic.format(7), "7");
    }

    #[test]
    fn arrow_midpoint_follows_curve_normal() {
        let from = PointF { x: 0.0, y: 0.0 };
        let to = PointF { x: 100.0, y: 0.0 };
        let mid = arrow_midpoint(from, to, 20.0);
        assert!((mid.x - 50.0).abs() < 0.001);
        assert!((mid.y - 20.0).abs() < 0.001);
        let samples = arrow_samples(from, to, 20.0);
        assert_eq!(samples.len(), 25);
        // The curve handle is the point at t=0.5.
        assert!((samples[12].x - mid.x).abs() < 0.01);
        assert!((samples[12].y - mid.y).abs() < 0.01);
    }
}
