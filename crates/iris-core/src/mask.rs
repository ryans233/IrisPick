//! Alpha-mask rasterization: shapes via tiny-skia, text via cosmic-text + swash.
//!
//! Every annotation becomes one or more [`MaskDraw`]s (coverage + colour) that
//! both GPU backends can composite identically. Image effects (mosaic, blur,
//! eraser, spotlight dim) still compute their coverage here and hand the mask
//! to the backend.

use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, Weight};
use tiny_skia::{
    BlendMode, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke,
    StrokeDash, Transform,
};

use crate::annotation::{
    Annotation, ArrowKind, EffectArea, EndMarker, GeometryShape, HighlighterMode, LineStyle,
    NumberStyle, Stroke as StrokeStyle, TextBackground, TextWrap, arrow_head_len, arrow_midpoint,
    arrow_samples, points_bounds, rect_center, rotate_rect,
};
use crate::color::LinearRgba;
use crate::geometry::{PointF, RectF, RectI};

#[derive(Clone, Debug)]
pub struct Mask {
    pub rect: RectI,
    /// `width * height` alpha values. Shared so cached masks clone cheaply.
    pub data: Arc<[u8]>,
}

impl Mask {
    pub fn width(&self) -> u32 {
        self.rect.w.max(0) as u32
    }

    pub fn height(&self) -> u32 {
        self.rect.h.max(0) as u32
    }
}

#[derive(Clone, Debug)]
pub struct MaskDraw {
    pub mask: Mask,
    pub color: LinearRgba,
}

/// Font enumeration is expensive on first use (~400 ms on macOS). Keep one
/// shared database for the process; the overlay must not pay this cost when it
/// opens.
static FONTS: OnceLock<Mutex<FontSystem>> = OnceLock::new();

fn fonts() -> &'static Mutex<FontSystem> {
    FONTS.get_or_init(|| Mutex::new(FontSystem::new()))
}

/// Initialize the shared font database ahead of the first overlay.
pub fn prewarm_fonts() {
    let _ = fonts();
}

/// Installed font family names, sorted and de-duplicated.
pub fn font_families() -> Vec<String> {
    let mut fonts = fonts()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut names: Vec<String> = fonts
        .db_mut()
        .faces()
        .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Rasterize one line of proportional text into an 8-bit coverage mask.
///
/// Used by platform-native popups (the Linux pin context menu) that draw
/// text with tiny-skia instead of egui, sharing the process-wide font
/// database above.
pub fn rasterize_text_line(text: &str, font_px: f32, bold: bool) -> Option<(u32, u32, Vec<u8>)> {
    let px = font_px.max(1.0);
    let metrics = Metrics::new(px, px * 1.25);
    let mut fonts = fonts()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut buffer = Buffer::new(&mut fonts, metrics);
    buffer.set_wrap(cosmic_text::Wrap::None);
    let mut attrs = Attrs::new().family(Family::SansSerif);
    if bold {
        attrs = attrs.weight(Weight::BOLD);
    }
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(&mut fonts, false);

    let mut width: f32 = 0.0;
    let mut height: f32 = metrics.line_height;
    for run in buffer.layout_runs() {
        width = width.max(run.line_w);
        height = height.max(run.line_top + run.line_height);
    }
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let raw_w = width.ceil().max(1.0) as u32;
    let raw_h = height.ceil().max(1.0) as u32;
    let mut data = vec![0u8; raw_w as usize * raw_h as usize];
    let mut swash = SwashCache::new();
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let physical = glyph.physical((0.0, 0.0), 1.0);
            let Some(image) = swash.get_image(&mut fonts, physical.cache_key).clone() else {
                continue;
            };
            let gx = physical.x + image.placement.left;
            let gy = (run.line_y + physical.y as f32) as i32 - image.placement.top;
            let iw = image.placement.width as i32;
            let ih = image.placement.height as i32;
            for yy in 0..ih {
                for xx in 0..iw {
                    let dst_x = gx + xx;
                    let dst_y = gy + yy;
                    if dst_x < 0 || dst_y < 0 || dst_x >= raw_w as i32 || dst_y >= raw_h as i32 {
                        continue;
                    }
                    let src = (yy * iw + xx) as usize;
                    if src >= image.data.len() {
                        continue;
                    }
                    let idx = dst_y as usize * raw_w as usize + dst_x as usize;
                    data[idx] = data[idx].max(image.data[src]);
                }
            }
        }
    }
    Some((raw_w, raw_h, data))
}

pub struct MaskRasterizer {
    swash: SwashCache,
}

impl Default for MaskRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl MaskRasterizer {
    pub fn new() -> Self {
        Self {
            swash: SwashCache::new(),
        }
    }

    /// Rasterize one annotation into coloured draws, in paint order.
    pub fn rasterize(&mut self, ann: &Annotation, frame: (u32, u32)) -> Vec<MaskDraw> {
        match ann {
            Annotation::Effect { .. }
            | Annotation::Eraser { .. }
            | Annotation::Spotlight { .. } => {
                self.spotlight_stroke(ann, frame).into_iter().collect()
            }
            Annotation::Geometry {
                rect,
                shape,
                corner,
                start_deg,
                sweep_deg,
                inner,
                stroke,
                fill,
                rotation,
            } => {
                let mut draws = Vec::new();
                let center = rect_center(*rect);
                if let Some(fill) = fill
                    && let Some(mask) = self.geometry_mask(
                        *rect,
                        *shape,
                        *corner,
                        *start_deg,
                        *sweep_deg,
                        *inner,
                        *rotation,
                        frame,
                        true,
                        stroke.width,
                        LineStyle::Solid,
                    )
                {
                    draws.push(MaskDraw { mask, color: *fill });
                }
                if fill.is_none()
                    && stroke.opacity > 0.0
                    && let Some(mask) = self.geometry_mask(
                        *rect,
                        *shape,
                        *corner,
                        *start_deg,
                        *sweep_deg,
                        *inner,
                        *rotation,
                        frame,
                        false,
                        stroke.width,
                        stroke.style,
                    )
                {
                    draws.push(MaskDraw {
                        mask,
                        color: stroke.color_with_opacity(),
                    });
                }
                let _ = center;
                draws
            }
            Annotation::Arrow {
                from,
                to,
                curve,
                kind,
                double,
                stroke,
                text,
            } => self.arrow_draws(
                *from,
                *to,
                *curve,
                *kind,
                *double,
                stroke,
                text.as_ref(),
                frame,
            ),
            Annotation::Polyline {
                points,
                curve,
                fill,
                start,
                end,
                stroke,
            } => self.polyline_draws(points, *curve, *fill, *start, *end, stroke, frame),
            Annotation::Pen {
                points,
                stroke,
                smooth,
            } => self
                .open_path_mask(points, *smooth, stroke, frame)
                .map(|mask| {
                    vec![MaskDraw {
                        mask,
                        color: stroke.color_with_opacity(),
                    }]
                })
                .unwrap_or_default(),
            Annotation::Highlighter {
                mode,
                points,
                color,
                width,
                blend: _,
                opacity,
            } => {
                let color = LinearRgba {
                    a: color.a * opacity,
                    ..*color
                };
                match mode {
                    HighlighterMode::Rect => {
                        let mut rect = points_bounds(points);
                        rect.w = rect.w.max(*width);
                        rect.h = rect.h.max(*width);
                        self.rect_mask(rect, frame)
                            .map(|mask| vec![MaskDraw { mask, color }])
                            .unwrap_or_default()
                    }
                    HighlighterMode::Line => {
                        let mut stroke = StrokeStyle::new(color, *width);
                        stroke.opacity = *opacity;
                        self.open_path_mask(points, false, &stroke, frame)
                            .map(|mask| {
                                vec![MaskDraw {
                                    mask,
                                    color: stroke.color_with_opacity(),
                                }]
                            })
                            .unwrap_or_default()
                    }
                }
            }
            Annotation::Text {
                origin,
                text,
                style,
                rotation,
                pointer,
                wrap,
            } => self.text_draws(text, *origin, style, *rotation, *pointer, *wrap, frame),
            Annotation::Number {
                center,
                n,
                color,
                form,
                style,
                size,
                arrow,
                arrow_width,
                label,
            } => self.number_draws(
                *center,
                *n,
                *color,
                *form,
                *style,
                *size,
                *arrow,
                *arrow_width,
                label.as_ref().map(|l| l.text.as_str()),
                frame,
            ),
        }
    }

    /// Rounded/rotated coverage for a rectangle effect.
    pub fn rotated_rect_mask(
        &self,
        rect: RectF,
        corner: f32,
        rotation: f32,
        frame: (u32, u32),
    ) -> Option<Mask> {
        self.rotated_round_rect_mask(rect, corner, rotation, frame)
    }

    /// Coverage for mosaic/blur brush strokes.
    pub fn area_mask(&self, area: &EffectArea, frame: (u32, u32)) -> Option<Mask> {
        match area {
            EffectArea::Rect(rect) => self.rect_mask(*rect, frame),
            EffectArea::Brush { points, width } => self.brush_mask(points, *width, frame),
        }
    }

    /// Dim mask for spotlight: opaque everywhere except the union of regions.
    pub fn spotlight_union(
        &self,
        regions: &[(RectF, bool, f32)],
        frame: (u32, u32),
    ) -> Option<Mask> {
        if regions.is_empty() {
            return None;
        }
        let rect = RectI::new(0, 0, frame.0 as i32, frame.1 as i32);
        let mut pixmap = Pixmap::new(rect.width_u32(), rect.height_u32())?;
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 255);
        paint.anti_alias = true;
        let full = tiny_skia::Rect::from_xywh(0.0, 0.0, frame.0 as f32, frame.1 as f32)?;
        let mut pb = PathBuilder::new();
        pb.push_rect(full);
        if let Some(path) = pb.finish() {
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let mut clear = Paint::default();
        clear.set_color_rgba8(0, 0, 0, 0);
        clear.blend_mode = BlendMode::Clear;
        clear.anti_alias = true;
        for (region, ellipse, corner) in regions {
            let mut hole = PathBuilder::new();
            if *ellipse {
                let r = tiny_skia::Rect::from_xywh(
                    region.x,
                    region.y,
                    region.w.max(0.01),
                    region.h.max(0.01),
                )?;
                hole.push_oval(r);
            } else {
                push_round_rect(&mut hole, *region, *corner)?;
            }
            if let Some(path) = hole.finish() {
                pixmap.fill_path(
                    &path,
                    &clear,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        Some(Mask {
            rect,
            data: alpha_of(&pixmap),
        })
    }

    /// Stroke around a spotlight region, when enabled.
    fn spotlight_stroke(&mut self, ann: &Annotation, frame: (u32, u32)) -> Option<MaskDraw> {
        let Annotation::Spotlight {
            rect,
            ellipse,
            corner,
            opacity: _,
            stroke: Some(stroke),
        } = ann
        else {
            return None;
        };
        let bounds = clamp_rect(pad(*rect, stroke.width * 0.5 + 2.0), frame);
        if bounds.is_empty() {
            return None;
        }
        let origin = PointF {
            x: bounds.x as f32,
            y: bounds.y as f32,
        };
        let mut pb = PathBuilder::new();
        if *ellipse {
            let oval = tiny_skia::Rect::from_xywh(
                rect.x - origin.x,
                rect.y - origin.y,
                rect.w.max(0.01),
                rect.h.max(0.01),
            )?;
            pb.push_oval(oval);
        } else {
            push_round_rect_rel(&mut pb, *rect, *corner, origin)?;
        }
        let path = pb.finish()?;
        let mask = stroke_path_mask(bounds, &path, stroke)?;
        Some(MaskDraw {
            mask,
            color: stroke.color_with_opacity(),
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "geometry has independent parameters"
    )]
    fn geometry_mask(
        &self,
        rect: RectF,
        shape: GeometryShape,
        corner: f32,
        start_deg: f32,
        sweep_deg: f32,
        inner: f32,
        rotation: f32,
        frame: (u32, u32),
        filled: bool,
        stroke_width: f32,
        line_style: LineStyle,
    ) -> Option<Mask> {
        let bounds = clamp_rect(
            pad(rotate_rect(rect, rotation), stroke_width * 0.5 + 2.0),
            frame,
        );
        if bounds.is_empty() {
            return None;
        }
        let origin = PointF {
            x: bounds.x as f32,
            y: bounds.y as f32,
        };
        let mut pb = PathBuilder::new();
        match shape {
            GeometryShape::Rect => {
                push_round_rect_rel(&mut pb, rect, corner, origin)?;
            }
            GeometryShape::Ellipse => {
                let local = RectF::new(
                    rect.x - origin.x,
                    rect.y - origin.y,
                    rect.w.max(0.01),
                    rect.h.max(0.01),
                );
                push_ellipse_sector(&mut pb, local, start_deg, sweep_deg, inner);
            }
        }
        let mut path = pb.finish()?;
        if rotation != 0.0 {
            let center = rect_center(rect);
            let t = Transform::from_rotate_at(
                rotation.to_degrees(),
                center.x - origin.x,
                center.y - origin.y,
            );
            path = path.transform(t)?;
        }
        if filled {
            fill_path_mask(bounds, &path)
        } else {
            let stroke = StrokeStyle {
                color: LinearRgba::opaque(1.0, 1.0, 1.0),
                width: stroke_width.max(0.5),
                style: line_style,
                opacity: 1.0,
            };
            stroke_path_mask(bounds, &path, &stroke)
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "arrow style is a tuple of attributes"
    )]
    fn arrow_draws(
        &mut self,
        from: PointF,
        to: PointF,
        curve: f32,
        kind: ArrowKind,
        double: bool,
        stroke: &StrokeStyle,
        text: Option<&crate::annotation::ArrowText>,
        frame: (u32, u32),
    ) -> Vec<MaskDraw> {
        if stroke.opacity <= 0.0 {
            return Vec::new();
        }
        let color = stroke.color_with_opacity();
        let samples = arrow_samples(from, to, curve);
        let bounds = pad(points_bounds(&samples), stroke.width * 4.0 + 8.0);
        let bounds = clamp_rect(bounds, frame);
        if bounds.is_empty() {
            return Vec::new();
        }
        let origin = PointF {
            x: bounds.x as f32,
            y: bounds.y as f32,
        };
        let mut draws = Vec::new();
        let mut shaft = PathBuilder::new();
        let mut heads = PathBuilder::new();
        let mut body_filled = false;
        let mut heads_filled = false;
        let head = arrow_head_len(kind, stroke.width);
        // Exact tangent control point for a quadratic curved arrow.
        let mid = arrow_midpoint(from, to, curve);
        let control = PointF {
            x: mid.x * 2.0 - (from.x + to.x) * 0.5,
            y: mid.y * 2.0 - (from.y + to.y) * 0.5,
        };
        let both_ends =
            double || matches!(kind, ArrowKind::DimensionLine | ArrowKind::DimensionArrow);
        let mut shaft_samples = samples.clone();
        if matches!(
            kind,
            ArrowKind::Line | ArrowKind::Straight | ArrowKind::Solid | ArrowKind::DimensionArrow
        ) {
            let filled = !matches!(kind, ArrowKind::Line);
            let inset = head * if filled { 0.7 } else { 0.5 };
            let span = (from.x - to.x).hypot(from.y - to.y);
            if span > inset * 2.0 {
                if let Some(last) = samples.last() {
                    let dx = last.x - control.x;
                    let dy = last.y - control.y;
                    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
                    if let Some(out) = shaft_samples.last_mut() {
                        out.x -= dx / len * inset;
                        out.y -= dy / len * inset;
                    }
                }
                if both_ends && let Some(first) = samples.first() {
                    let dx = control.x - first.x;
                    let dy = control.y - first.y;
                    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
                    if let Some(out) = shaft_samples.first_mut() {
                        out.x += dx / len * inset;
                        out.y += dy / len * inset;
                    }
                }
            }
        }
        match kind {
            ArrowKind::Outline | ArrowKind::Filled => {
                push_tapered_arrow(&mut shaft, &samples, stroke.width, origin);
                body_filled = matches!(kind, ArrowKind::Filled);
            }
            ArrowKind::DimensionLine => {
                push_centerline(&mut shaft, &samples, stroke.style, stroke.width, origin);
                if let Some(last) = samples.last() {
                    push_end_marker(&mut shaft, *last, control, EndMarker::Slash, head, origin);
                }
                if let Some(first) = samples.first() {
                    push_end_marker(&mut shaft, *first, control, EndMarker::Slash, head, origin);
                }
            }
            ArrowKind::Line => {
                push_centerline(
                    &mut shaft,
                    &shaft_samples,
                    stroke.style,
                    stroke.width,
                    origin,
                );
                if let Some(last) = samples.last() {
                    push_end_marker(&mut heads, *last, control, EndMarker::Arrow, head, origin);
                }
                if both_ends && let Some(first) = samples.first() {
                    push_end_marker(&mut heads, *first, control, EndMarker::Arrow, head, origin);
                }
            }
            ArrowKind::Straight | ArrowKind::Solid | ArrowKind::DimensionArrow => {
                push_centerline(
                    &mut shaft,
                    &shaft_samples,
                    stroke.style,
                    stroke.width,
                    origin,
                );
                heads_filled = true;
                let concave = matches!(kind, ArrowKind::Straight);
                if let Some(last) = samples.last() {
                    push_filled_head(&mut heads, *last, control, head, concave, origin);
                }
                if both_ends && let Some(first) = samples.first() {
                    push_filled_head(&mut heads, *first, control, head, concave, origin);
                }
            }
        }
        if body_filled {
            if let Some(path) = shaft.finish()
                && let Some(mask) = fill_path_mask(bounds, &path)
            {
                draws.push(MaskDraw { mask, color });
            }
        } else if let Some(path) = shaft.finish()
            && let Some(mask) = stroke_path_mask_capped(bounds, &path, stroke, LineCap::Butt)
        {
            draws.push(MaskDraw { mask, color });
        }
        if let Some(path) = heads.finish() {
            let mask = if heads_filled {
                fill_path_mask(bounds, &path)
            } else {
                stroke_path_mask_capped(bounds, &path, stroke, LineCap::Butt)
            };
            if let Some(mask) = mask {
                draws.push(MaskDraw { mask, color });
            }
        }
        if let Some(text) = text
            && !text.text.is_empty()
        {
            let mid = arrow_midpoint(from, to, curve);
            let tangent = arrow_tangent(from, to, curve);
            let angle = if text.follow { tangent } else { 0.0 };
            let wrapped = wrap_text(&text.text, 0, text.font_px);
            let color = text.color.unwrap_or(stroke.color);
            let style = crate::annotation::TextStyle {
                color,
                font_px: text.font_px,
                family: None,
                bold: text.bold,
                italic: text.italic,
                stroke: None,
                background: text.background.map(|color| TextBackground {
                    color,
                    opacity: 0.9,
                    corner: 3.0,
                    padding: 3.0,
                }),
            };
            let (w, h) = rough_size(&wrapped, &style);
            let origin = PointF {
                x: mid.x - w * 0.5,
                y: mid.y - h * 0.5,
            };
            draws.extend(self.text_draws(
                &wrapped,
                origin,
                &style,
                angle,
                None,
                TextWrap::None,
                frame,
            ));
        }
        draws
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "polyline style is a tuple of attributes"
    )]
    fn polyline_draws(
        &self,
        points: &[PointF],
        curve: bool,
        fill: Option<LinearRgba>,
        start: EndMarker,
        end: EndMarker,
        stroke: &StrokeStyle,
        frame: (u32, u32),
    ) -> Vec<MaskDraw> {
        if points.is_empty() {
            return Vec::new();
        }
        let bounds = clamp_rect(pad(points_bounds(points), stroke.width * 4.0 + 8.0), frame);
        if bounds.is_empty() {
            return Vec::new();
        }
        let origin = PointF {
            x: bounds.x as f32,
            y: bounds.y as f32,
        };
        let mut draws = Vec::new();
        let mut pb = PathBuilder::new();
        push_open_path(&mut pb, points, curve, origin);
        if fill.is_some() {
            pb.close();
        }
        if let Some(path) = pb.finish() {
            if let Some(fill) = fill
                && let Some(mask) = fill_path_mask(bounds, &path)
            {
                draws.push(MaskDraw { mask, color: fill });
            }
            if stroke.opacity > 0.0 {
                let mut pb = PathBuilder::new();
                if stroke.style == LineStyle::Wave {
                    let wave = wave_points(points, stroke.width * 0.9, stroke.width * 4.0);
                    push_polyline(&mut pb, &wave, origin);
                } else {
                    push_open_path(&mut pb, points, curve, origin);
                }
                let head = stroke.width * 3.0;
                if fill.is_none() {
                    if let (Some(first), Some(second)) = (points.first(), points.get(1)) {
                        push_end_marker(&mut pb, *first, *second, start, head, origin);
                    }
                    if let (Some(last), Some(prev)) = (points.last(), points.get(points.len() - 2))
                    {
                        push_end_marker(&mut pb, *last, *prev, end, head, origin);
                    }
                }
                if let Some(path) = pb.finish()
                    && let Some(mask) = stroke_path_mask(bounds, &path, stroke)
                {
                    draws.push(MaskDraw {
                        mask,
                        color: stroke.color_with_opacity(),
                    });
                }
            }
        }
        draws
    }

    fn open_path_mask(
        &self,
        points: &[PointF],
        smooth: bool,
        stroke: &StrokeStyle,
        frame: (u32, u32),
    ) -> Option<Mask> {
        if points.is_empty() || stroke.opacity <= 0.0 {
            return None;
        }
        let bounds = clamp_rect(pad(points_bounds(points), stroke.width * 0.5 + 2.0), frame);
        if bounds.is_empty() {
            return None;
        }
        let origin = PointF {
            x: bounds.x as f32,
            y: bounds.y as f32,
        };
        let mut pb = PathBuilder::new();
        if stroke.style == LineStyle::Wave {
            let wave = wave_points(points, stroke.width * 0.9, stroke.width * 4.0);
            push_polyline(&mut pb, &wave, origin);
        } else {
            push_open_path(&mut pb, points, smooth, origin);
        }
        let path = pb.finish()?;
        stroke_path_mask(bounds, &path, stroke)
    }

    fn rect_mask(&self, rect: RectF, frame: (u32, u32)) -> Option<Mask> {
        let bounds = clamp_rect(rect, frame);
        if bounds.is_empty() {
            return None;
        }
        let mut pixmap = Pixmap::new(bounds.width_u32(), bounds.height_u32())?;
        let local = tiny_skia::Rect::from_xywh(
            rect.x - bounds.x as f32,
            rect.y - bounds.y as f32,
            rect.w.max(0.01),
            rect.h.max(0.01),
        )?;
        let mut pb = PathBuilder::new();
        pb.push_rect(local);
        let path = pb.finish()?;
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 255);
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        Some(Mask {
            rect: bounds,
            data: alpha_of(&pixmap),
        })
    }

    fn brush_mask(&self, points: &[PointF], width: f32, frame: (u32, u32)) -> Option<Mask> {
        if points.is_empty() {
            return None;
        }
        let bounds = clamp_rect(pad(points_bounds(points), width * 0.5 + 2.0), frame);
        if bounds.is_empty() {
            return None;
        }
        let origin = PointF {
            x: bounds.x as f32,
            y: bounds.y as f32,
        };
        let mut pb = PathBuilder::new();
        push_polyline(&mut pb, points, origin);
        let path = pb.finish()?;
        let stroke = StrokeStyle {
            color: LinearRgba::opaque(1.0, 1.0, 1.0),
            width: width.max(1.0),
            style: LineStyle::Solid,
            opacity: 1.0,
        };
        stroke_path_mask(bounds, &path, &stroke)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "number skin is a tuple of attributes"
    )]
    fn number_draws(
        &mut self,
        center: PointF,
        n: u32,
        color: LinearRgba,
        form: crate::annotation::NumberForm,
        style: NumberStyle,
        size: f32,
        arrow: Option<PointF>,
        arrow_width: f32,
        label: Option<&str>,
        frame: (u32, u32),
    ) -> Vec<MaskDraw> {
        let radius = (size * 0.5).max(2.0);
        let mut draws = Vec::new();
        let mut text_color = color;
        let ring = if matches!(style, NumberStyle::StrokedCircle) {
            (size * 0.05).max(1.0)
        } else {
            0.0
        };
        match style {
            NumberStyle::FilledCircle | NumberStyle::StrokedCircle => {
                if let Some(mask) = self.circle_mask(center, radius - ring * 0.5, frame) {
                    draws.push(MaskDraw { mask, color });
                }
                text_color = LinearRgba::opaque(1.0, 1.0, 1.0);
                if ring > 0.0
                    && let Some(mask) = self.ring_mask(center, radius - ring * 0.5, ring, frame)
                {
                    draws.push(MaskDraw { mask, color });
                }
            }
            NumberStyle::HollowCircle => {
                if let Some(mask) = self.ring_mask(center, radius, (size * 0.10).max(1.0), frame) {
                    draws.push(MaskDraw { mask, color });
                }
            }
            NumberStyle::TextOnly => {}
            NumberStyle::RoundedSquare => {
                let rect = RectF::new(center.x - radius, center.y - radius, size, size);
                if let Some(mask) = self.round_rect_mask(rect, size * 0.22, frame) {
                    draws.push(MaskDraw { mask, color });
                }
                text_color = LinearRgba::opaque(1.0, 1.0, 1.0);
            }
        }

        let text = form.format(n);
        let digit_style = crate::annotation::TextStyle {
            color: text_color,
            font_px: number_font(size, text.chars().count()),
            family: None,
            bold: false,
            italic: false,
            stroke: None,
            background: None,
        };
        if let Some((data, rect, _)) = self.text_mask_styled(
            &text,
            &digit_style,
            center,
            frame,
            false,
            0.0,
            TextWrap::None,
            0.0,
        ) {
            draws.push(MaskDraw {
                mask: Mask {
                    rect,
                    data: data.into(),
                },
                color: text_color,
            });
        }

        if let Some(arrow) = arrow {
            let stroke = StrokeStyle {
                color,
                width: arrow_width.max(1.0),
                style: LineStyle::Solid,
                opacity: 1.0,
            };
            let dx = arrow.x - center.x;
            let dy = arrow.y - center.y;
            let len = (dx * dx + dy * dy).sqrt();
            if len > radius * 0.5 {
                let ux = dx / len;
                let uy = dy / len;
                let start = PointF {
                    x: center.x + ux * radius * 0.85,
                    y: center.y + uy * radius * 0.85,
                };
                let mut pb = PathBuilder::new();
                let bounds = clamp_rect(
                    pad(points_bounds(&[start, arrow]), stroke.width * 4.0 + 4.0),
                    frame,
                );
                if !bounds.is_empty() {
                    let origin = PointF {
                        x: bounds.x as f32,
                        y: bounds.y as f32,
                    };
                    pb.move_to(start.x - origin.x, start.y - origin.y);
                    pb.line_to(arrow.x - origin.x, arrow.y - origin.y);
                    push_end_marker(
                        &mut pb,
                        arrow,
                        start,
                        EndMarker::Arrow,
                        (stroke.width * 4.0).max(8.0),
                        origin,
                    );
                    if let Some(path) = pb.finish()
                        && let Some(mask) = stroke_path_mask(bounds, &path, &stroke)
                    {
                        draws.push(MaskDraw {
                            mask,
                            color: stroke.color_with_opacity(),
                        });
                    }
                }
            }
        }

        if let Some(label) = label
            && !label.is_empty()
        {
            let label_style = crate::annotation::TextStyle {
                color,
                font_px: (size * 0.5).max(6.0),
                family: None,
                bold: false,
                italic: false,
                stroke: None,
                background: None,
            };
            let origin = PointF {
                x: center.x + radius + 6.0,
                y: center.y,
            };
            if let Some((data, rect, _)) = self.text_mask_styled(
                label,
                &label_style,
                origin,
                frame,
                true,
                0.0,
                TextWrap::None,
                0.0,
            ) {
                let target_y = (center.y - rect.h as f32 * 0.5).round() as i32;
                if let Some((data, rect)) = shift_mask(data, rect, 0, target_y - rect.y, frame) {
                    draws.push(MaskDraw {
                        mask: Mask {
                            rect,
                            data: data.into(),
                        },
                        color,
                    });
                }
            }
        }
        draws
    }

    fn circle_mask(&self, center: PointF, radius: f32, frame: (u32, u32)) -> Option<Mask> {
        let bounds = clamp_rect(
            RectF::new(
                center.x - radius,
                center.y - radius,
                radius * 2.0,
                radius * 2.0,
            ),
            frame,
        );
        if bounds.is_empty() {
            return None;
        }
        let oval = tiny_skia::Rect::from_xywh(
            center.x - radius - bounds.x as f32,
            center.y - radius - bounds.y as f32,
            radius * 2.0,
            radius * 2.0,
        )?;
        let mut pb = PathBuilder::new();
        pb.push_oval(oval);
        let path = pb.finish()?;
        fill_path_mask(bounds, &path)
    }

    fn ring_mask(
        &self,
        center: PointF,
        radius: f32,
        width: f32,
        frame: (u32, u32),
    ) -> Option<Mask> {
        let bounds = clamp_rect(
            RectF::new(
                center.x - radius - width,
                center.y - radius - width,
                (radius + width) * 2.0,
                (radius + width) * 2.0,
            ),
            frame,
        );
        if bounds.is_empty() {
            return None;
        }
        let mut pixmap = Pixmap::new(bounds.width_u32(), bounds.height_u32())?;
        let oval = tiny_skia::Rect::from_xywh(
            center.x - radius - bounds.x as f32,
            center.y - radius - bounds.y as f32,
            radius * 2.0,
            radius * 2.0,
        )?;
        let mut pb = PathBuilder::new();
        pb.push_oval(oval);
        let path = pb.finish()?;
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 255);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: width.max(0.5),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        Some(Mask {
            rect: bounds,
            data: alpha_of(&pixmap),
        })
    }

    fn round_rect_mask(&self, rect: RectF, corner: f32, frame: (u32, u32)) -> Option<Mask> {
        let bounds = clamp_rect(rect, frame);
        if bounds.is_empty() {
            return None;
        }
        let mut pb = PathBuilder::new();
        push_round_rect_rel(
            &mut pb,
            rect,
            corner,
            PointF {
                x: bounds.x as f32,
                y: bounds.y as f32,
            },
        )?;
        let path = pb.finish()?;
        fill_path_mask(bounds, &path)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "text draws carry style + placement"
    )]
    fn text_draws(
        &mut self,
        text: &str,
        origin: PointF,
        style: &crate::annotation::TextStyle,
        rotation: f32,
        pointer: Option<PointF>,
        wrap: TextWrap,
        frame: (u32, u32),
    ) -> Vec<MaskDraw> {
        let text = wrap_text(text, 1, style.font_px);
        let _ = wrap;
        let text = text.as_str();
        let mut draws = Vec::new();
        let max_width = (frame.0 as f32 - origin.x).max(1.0);
        let Some((data, rect, box_rect)) =
            self.text_mask_styled(text, style, origin, frame, true, rotation, wrap, max_width)
        else {
            return draws;
        };
        let text_mask = Mask {
            rect,
            data: data.into(),
        };
        if let Some(bg) = &style.background
            && let Some(mask) = self.text_background_mask(box_rect, rotation, bg, frame)
        {
            draws.push(MaskDraw {
                mask,
                color: LinearRgba {
                    a: bg.color.a * bg.opacity,
                    ..bg.color
                },
            });
        }
        if let Some(pointer) = pointer
            && let Some(mask) = self.pointer_mask(&text_mask, pointer, style, frame)
        {
            draws.push(MaskDraw {
                mask,
                color: style.color,
            });
        }
        if let Some(stroke) = &style.stroke
            && let Some(outline) = outline_mask(&text_mask, stroke.width, frame)
        {
            draws.push(MaskDraw {
                mask: outline,
                color: LinearRgba {
                    a: stroke.color.a,
                    ..stroke.color
                },
            });
        }
        draws.push(MaskDraw {
            mask: text_mask,
            color: style.color,
        });
        draws
    }

    fn text_background_mask(
        &self,
        box_rect: RectF,
        rotation: f32,
        bg: &TextBackground,
        frame: (u32, u32),
    ) -> Option<Mask> {
        let rect = RectF::new(
            box_rect.x - bg.padding,
            box_rect.y - bg.padding,
            box_rect.w + bg.padding * 2.0,
            box_rect.h + bg.padding * 2.0,
        );
        self.rotated_round_rect_mask(rect, bg.corner, rotation, frame)
    }

    fn rotated_round_rect_mask(
        &self,
        rect: RectF,
        corner: f32,
        rotation: f32,
        frame: (u32, u32),
    ) -> Option<Mask> {
        let bounds = clamp_rect(pad(rotate_rect(rect, rotation), 2.0), frame);
        if bounds.is_empty() {
            return None;
        }
        let origin = PointF {
            x: bounds.x as f32,
            y: bounds.y as f32,
        };
        let mut pb = PathBuilder::new();
        push_round_rect_rel(&mut pb, rect, corner, origin)?;
        let mut path = pb.finish()?;
        if rotation != 0.0 {
            let center = rect_center(rect);
            path = path.transform(Transform::from_rotate_at(
                rotation.to_degrees(),
                center.x - origin.x,
                center.y - origin.y,
            ))?;
        }
        fill_path_mask(bounds, &path)
    }

    fn pointer_mask(
        &self,
        text: &Mask,
        pointer: PointF,
        style: &crate::annotation::TextStyle,
        frame: (u32, u32),
    ) -> Option<Mask> {
        let rect = RectF::new(
            text.rect.x as f32,
            text.rect.y as f32,
            text.rect.w as f32,
            text.rect.h as f32,
        );
        let from = PointF {
            x: (rect.x + rect.w * 0.5).clamp(rect.x, rect.right()),
            y: rect.bottom(),
        };
        let width = (style.font_px * 0.06).max(2.0);
        let bounds = clamp_rect(
            pad(points_bounds(&[from, pointer]), width * 4.0 + 4.0),
            frame,
        );
        if bounds.is_empty() {
            return None;
        }
        let origin = PointF {
            x: bounds.x as f32,
            y: bounds.y as f32,
        };
        let mut pb = PathBuilder::new();
        pb.move_to(from.x - origin.x, from.y - origin.y);
        pb.line_to(pointer.x - origin.x, pointer.y - origin.y);
        push_end_marker(
            &mut pb,
            pointer,
            from,
            EndMarker::Arrow,
            (width * 4.0).max(8.0),
            origin,
        );
        let path = pb.finish()?;
        let stroke = StrokeStyle::new(style.color, width);
        stroke_path_mask(bounds, &path, &stroke)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "text layout carries placement and wrap"
    )]
    fn text_mask_styled(
        &mut self,
        text: &str,
        style: &crate::annotation::TextStyle,
        origin: PointF,
        frame: (u32, u32),
        top_left: bool,
        rotation: f32,
        wrap: TextWrap,
        max_width: f32,
    ) -> Option<(Vec<u8>, RectI, RectF)> {
        let metrics = Metrics::new(style.font_px, style.font_px * 1.25);
        let mut fonts = fonts()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut buffer = Buffer::new(&mut fonts, metrics);
        match wrap {
            TextWrap::None => buffer.set_wrap(cosmic_text::Wrap::None),
            TextWrap::Anywhere => {
                buffer.set_wrap(cosmic_text::Wrap::Glyph);
                buffer.set_size(Some(max_width.max(1.0)), None);
            }
            TextWrap::Word => {
                buffer.set_wrap(cosmic_text::Wrap::WordOrGlyph);
                buffer.set_size(Some(max_width.max(1.0)), None);
            }
        }
        let family = style
            .family
            .as_deref()
            .map(Family::Name)
            .unwrap_or(Family::SansSerif);
        let mut attrs = Attrs::new().family(family);
        if style.bold {
            attrs = attrs.weight(Weight::BOLD);
        }
        if style.italic {
            attrs = attrs.style(Style::Italic);
        }
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);

        let mut width: f32 = 0.0;
        let mut height: f32 = metrics.line_height;
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            height = height.max(run.line_top + run.line_height);
        }
        if width <= 0.0 {
            return None;
        }
        let anchor_x = if top_left {
            origin.x
        } else {
            origin.x - width * 0.5
        };
        let anchor_y = if top_left {
            origin.y
        } else {
            origin.y - height * 0.5
        };

        let raw_w = width.ceil().max(1.0) as u32;
        let raw_h = height.ceil().max(1.0) as u32;
        let mut data = vec![0u8; raw_w as usize * raw_h as usize];
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let physical = glyph.physical((0.0, 0.0), 1.0);
                let Some(image) = self.swash.get_image(&mut fonts, physical.cache_key).clone()
                else {
                    continue;
                };
                let gx = physical.x + image.placement.left;
                let gy = (run.line_y + physical.y as f32) as i32 - image.placement.top;
                let iw = image.placement.width as i32;
                let ih = image.placement.height as i32;
                for yy in 0..ih {
                    for xx in 0..iw {
                        let dst_x = gx + xx;
                        let dst_y = gy + yy;
                        if dst_x < 0 || dst_y < 0 || dst_x >= raw_w as i32 || dst_y >= raw_h as i32
                        {
                            continue;
                        }
                        let src = (yy * iw + xx) as usize;
                        if src >= image.data.len() {
                            continue;
                        }
                        let idx = dst_y as usize * raw_w as usize + dst_x as usize;
                        data[idx] = data[idx].max(image.data[src]);
                    }
                }
            }
        }

        let box_rect = RectF::new(anchor_x, anchor_y, raw_w as f32, raw_h as f32);
        if rotation == 0.0 {
            let bounds = clamp_rect(box_rect, frame);
            if bounds.is_empty() {
                return None;
            }
            let w = bounds.width_u32() as usize;
            let h = bounds.height_u32() as usize;
            let ox = (anchor_x - bounds.x as f32).round() as i32;
            let oy = (anchor_y - bounds.y as f32).round() as i32;
            let mut out = vec![0u8; w * h];
            for y in 0..raw_h as i32 {
                for x in 0..raw_w as i32 {
                    let dx = x + ox;
                    let dy = y + oy;
                    if dx < 0 || dy < 0 || dx >= w as i32 || dy >= h as i32 {
                        continue;
                    }
                    out[dy as usize * w + dx as usize] =
                        data[y as usize * raw_w as usize + x as usize];
                }
            }
            Some((out, bounds, box_rect))
        } else {
            let mut src = Pixmap::new(raw_w, raw_h)?;
            for (i, alpha) in data.iter().enumerate() {
                let px = &mut src.data_mut()[i * 4..i * 4 + 4];
                px[0] = 255;
                px[1] = 255;
                px[2] = 255;
                px[3] = *alpha;
            }
            let center = PointF {
                x: raw_w as f32 * 0.5,
                y: raw_h as f32 * 0.5,
            };
            let rotated = rotate_rect(RectF::new(0.0, 0.0, raw_w as f32, raw_h as f32), rotation);
            let dest_w = rotated.w.ceil().max(1.0) as u32;
            let dest_h = rotated.h.ceil().max(1.0) as u32;
            let mut out = Pixmap::new(dest_w, dest_h)?;
            let transform = Transform::from_rotate_at(rotation.to_degrees(), center.x, center.y)
                .post_translate(-rotated.x, -rotated.y);
            let paint = PixmapPaint {
                opacity: 1.0,
                blend_mode: BlendMode::SourceOver,
                quality: tiny_skia::FilterQuality::Bilinear,
            };
            out.draw_pixmap(0, 0, src.as_ref(), &paint, transform, None);
            let anchor = PointF {
                x: anchor_x + rotated.x,
                y: anchor_y + rotated.y,
            };
            let bounds = clamp_rect(
                RectF::new(anchor.x, anchor.y, dest_w as f32, dest_h as f32),
                frame,
            );
            if bounds.is_empty() {
                return None;
            }
            let w = bounds.width_u32() as usize;
            let h = bounds.height_u32() as usize;
            let ox = (anchor.x - bounds.x as f32).round() as i32;
            let oy = (anchor.y - bounds.y as f32).round() as i32;
            let src_data = alpha_of(&out);
            let mut shifted = vec![0u8; w * h];
            for y in 0..dest_h as i32 {
                for x in 0..dest_w as i32 {
                    let dx = x + ox;
                    let dy = y + oy;
                    if dx < 0 || dy < 0 || dx >= w as i32 || dy >= h as i32 {
                        continue;
                    }
                    shifted[dy as usize * w + dx as usize] =
                        src_data[y as usize * dest_w as usize + x as usize];
                }
            }
            Some((shifted, bounds, box_rect))
        }
    }
}

fn number_font(size: f32, chars: usize) -> f32 {
    let factor = match chars {
        0 | 1 => 0.66,
        2 => 0.52,
        3 => 0.44,
        _ => 0.36,
    };
    (size * factor).max(6.0)
}

/// Vertically/horizontally shift a mask, clamped to the frame.
fn shift_mask(
    data: Vec<u8>,
    rect: RectI,
    dx: i32,
    dy: i32,
    frame: (u32, u32),
) -> Option<(Vec<u8>, RectI)> {
    let new_rect = RectI::new(rect.x + dx, rect.y + dy, rect.w, rect.h);
    let clamped = clamp_rect(
        RectF::new(
            new_rect.x as f32,
            new_rect.y as f32,
            new_rect.w as f32,
            new_rect.h as f32,
        ),
        frame,
    );
    if clamped.is_empty() {
        return None;
    }
    let w = clamped.width_u32() as usize;
    let h = clamped.height_u32() as usize;
    let mut out = vec![0u8; w * h];
    let src_w = rect.width_u32() as usize;
    for y in 0..h {
        for x in 0..w {
            let sx = clamped.x - rect.x + x as i32;
            let sy = clamped.y - rect.y + y as i32;
            if sx < 0 || sy < 0 || sx >= rect.w || sy >= rect.h {
                continue;
            }
            out[y * w + x] = data[sy as usize * src_w + sx as usize];
        }
    }
    Some((out, clamped))
}

fn outline_mask(mask: &Mask, width: f32, frame: (u32, u32)) -> Option<Mask> {
    let r = width.ceil().max(0.0) as usize;
    if r == 0 {
        return Some(mask.clone());
    }
    let w = mask.width() as usize;
    let h = mask.height() as usize;
    if w == 0 || h == 0 {
        return None;
    }
    let expanded = dilate(&mask.data, w, h, r);
    let mut out = Vec::with_capacity(expanded.len());
    for (a, b) in expanded.iter().zip(mask.data.iter()) {
        out.push(a.saturating_sub(*b));
    }
    let rect = RectI::new(
        mask.rect.x - r as i32,
        mask.rect.y - r as i32,
        mask.rect.w + r as i32 * 2,
        mask.rect.h + r as i32 * 2,
    );
    let padded = pad_data(&out, w, h, r);
    let clamped = clamp_rect(
        RectF::new(rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32),
        frame,
    );
    if clamped.is_empty() {
        return None;
    }
    if clamped == rect {
        return Some(Mask {
            rect,
            data: padded.into(),
        });
    }
    // Rare: the outline crosses the frame edge; clip it.
    let ow = clamped.width_u32() as usize;
    let oh = clamped.height_u32() as usize;
    let mut clipped = vec![0u8; ow * oh];
    for y in 0..oh {
        for x in 0..ow {
            let sx = clamped.x - rect.x + x as i32;
            let sy = clamped.y - rect.y + y as i32;
            let idx = sy as usize * (w + r * 2) + sx as usize;
            clipped[y * ow + x] = padded[idx];
        }
    }
    Some(Mask {
        rect: clamped,
        data: clipped.into(),
    })
}

fn dilate(data: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    let mut tmp = vec![0u8; data.len()];
    for y in 0..h {
        for x in 0..w {
            let mut m = 0u8;
            for dx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                m = m.max(data[y * w + dx]);
            }
            tmp[y * w + x] = m;
        }
    }
    let mut out = vec![0u8; data.len()];
    for y in 0..h {
        for x in 0..w {
            let mut m = 0u8;
            for dy in y.saturating_sub(r)..=(y + r).min(h - 1) {
                m = m.max(tmp[dy * w + x]);
            }
            out[y * w + x] = m;
        }
    }
    out
}

fn pad_data(data: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    let pw = w + r * 2;
    let ph = h + r * 2;
    let mut out = vec![0u8; pw * ph];
    for y in 0..h {
        out[(y + r) * pw + r..(y + r) * pw + r + w].copy_from_slice(&data[y * w..(y + 1) * w]);
    }
    out
}

fn alpha_of(pixmap: &Pixmap) -> Arc<[u8]> {
    pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| px[3])
        .collect::<Vec<u8>>()
        .into()
}

fn clamp_rect(rect: RectF, frame: (u32, u32)) -> RectI {
    let mut r = rect.to_rect_i();
    let x0 = r.x.max(0);
    let y0 = r.y.max(0);
    let x1 = r.right().min(frame.0 as i32);
    let y1 = r.bottom().min(frame.1 as i32);
    r = RectI::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0));
    r
}

fn pad(rect: RectF, by: f32) -> RectF {
    RectF::new(
        rect.x - by,
        rect.y - by,
        rect.w + by * 2.0,
        rect.h + by * 2.0,
    )
}

fn fill_path_mask(bounds: RectI, path: &tiny_skia::Path) -> Option<Mask> {
    if bounds.w <= 0 || bounds.h <= 0 {
        return None;
    }
    let mut pixmap = Pixmap::new(bounds.width_u32(), bounds.height_u32())?;
    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, 255);
    paint.anti_alias = true;
    pixmap.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
    Some(Mask {
        rect: bounds,
        data: alpha_of(&pixmap),
    })
}

fn stroke_path_mask(bounds: RectI, path: &tiny_skia::Path, style: &StrokeStyle) -> Option<Mask> {
    stroke_path_mask_capped(bounds, path, style, LineCap::Round)
}

fn stroke_path_mask_capped(
    bounds: RectI,
    path: &tiny_skia::Path,
    style: &StrokeStyle,
    line_cap: LineCap,
) -> Option<Mask> {
    if bounds.w <= 0 || bounds.h <= 0 {
        return None;
    }
    let mut pixmap = Pixmap::new(bounds.width_u32(), bounds.height_u32())?;
    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, 255);
    paint.anti_alias = true;
    let mut stroke = Stroke {
        width: style.width.max(0.5),
        line_cap,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    stroke.dash = dash_for(style.style, style.width);
    pixmap.stroke_path(path, &paint, &stroke, Transform::identity(), None);
    Some(Mask {
        rect: bounds,
        data: alpha_of(&pixmap),
    })
}

fn dash_for(style: LineStyle, width: f32) -> Option<StrokeDash> {
    let w = width.max(0.75);
    let (pattern, phase): (Vec<f32>, f32) = match style {
        LineStyle::Solid | LineStyle::Wave => return None,
        LineStyle::Dashed => (vec![w * 4.0, w * 2.5], 0.0),
        LineStyle::Dotted => (vec![w * 0.1, w * 1.8], 0.0),
        LineStyle::DashDot => (vec![w * 4.0, w * 2.0, w, w * 2.0], 0.0),
        LineStyle::DashDotDot => (vec![w * 4.0, w * 1.5, w, w * 1.5, w, w * 1.5], 0.0),
    };
    StrokeDash::new(pattern, phase)
}

fn push_round_rect(pb: &mut PathBuilder, rect: RectF, corner: f32) -> Option<()> {
    push_round_rect_rel(pb, rect, corner, PointF { x: 0.0, y: 0.0 })
}

fn push_round_rect_rel(
    pb: &mut PathBuilder,
    rect: RectF,
    corner: f32,
    origin: PointF,
) -> Option<()> {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    let x = rect.x - origin.x;
    let y = rect.y - origin.y;
    let w = rect.w;
    let h = rect.h;
    let r = corner.clamp(0.0, w.min(h) * 0.5);
    if r <= 0.01 {
        pb.push_rect(tiny_skia::Rect::from_xywh(x, y, w, h)?);
        return Some(());
    }
    let k = r * 0.552_284_8;
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    Some(())
}

fn push_ellipse_sector(
    pb: &mut PathBuilder,
    rect: RectF,
    start_deg: f32,
    sweep_deg: f32,
    inner: f32,
) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    let rx = (rect.w * 0.5).max(0.01);
    let ry = (rect.h * 0.5).max(0.01);
    let sweep = sweep_deg.clamp(-360.0, 360.0);
    let full = sweep.abs() >= 359.9;
    let inner = inner.clamp(0.0, 0.95);
    if full && inner <= 0.001 {
        if let Some(oval) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w, rect.h) {
            pb.push_oval(oval);
        }
        return;
    }
    let start = start_deg.to_radians();
    let delta = sweep.to_radians();
    arc(pb, cx, cy, rx, ry, start, delta, true);
    if inner > 0.0 {
        let irx = rx * inner;
        let iry = ry * inner;
        let p = ellipse_point(cx, cy, irx, iry, start + delta);
        pb.line_to(p.x, p.y);
        arc(pb, cx, cy, irx, iry, start + delta, -delta, false);
    } else {
        pb.line_to(cx, cy);
    }
    pb.close();
}

#[expect(clippy::too_many_arguments, reason = "ellipse arc parameters")]
fn arc(
    pb: &mut PathBuilder,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    start: f32,
    delta: f32,
    move_first: bool,
) {
    let steps = ((delta.abs() / (std::f32::consts::FRAC_PI_2)).ceil() as usize).max(1);
    let step = delta / steps as f32;
    let first = ellipse_point(cx, cy, rx, ry, start);
    if move_first {
        pb.move_to(first.x, first.y);
    }
    let k = 4.0 / 3.0 * (step * 0.25).tan();
    let mut angle = start;
    for _ in 0..steps {
        let p0 = ellipse_point(cx, cy, rx, ry, angle);
        let p1 = ellipse_point(cx, cy, rx, ry, angle + step);
        let c1 = PointF {
            x: p0.x - rx * angle.sin() * k,
            y: p0.y + ry * angle.cos() * k,
        };
        let c2 = PointF {
            x: p1.x + rx * (angle + step).sin() * k,
            y: p1.y - ry * (angle + step).cos() * k,
        };
        pb.cubic_to(c1.x, c1.y, c2.x, c2.y, p1.x, p1.y);
        angle += step;
    }
}

fn ellipse_point(cx: f32, cy: f32, rx: f32, ry: f32, angle: f32) -> PointF {
    PointF {
        x: cx + rx * angle.cos(),
        y: cy + ry * angle.sin(),
    }
}

fn push_open_path(pb: &mut PathBuilder, points: &[PointF], smooth: bool, origin: PointF) {
    if points.len() == 1 {
        pb.move_to(points[0].x - origin.x, points[0].y - origin.y);
        pb.line_to(points[0].x - origin.x + 0.1, points[0].y - origin.y);
        return;
    }
    if !smooth || points.len() == 2 {
        push_polyline(pb, points, origin);
        return;
    }
    // Catmull-Rom through every point, converted to cubic Bezier segments.
    pb.move_to(points[0].x - origin.x, points[0].y - origin.y);
    for i in 0..points.len() - 1 {
        let p0 = points[i.saturating_sub(1)];
        let p1 = points[i];
        let p2 = points[i + 1];
        let p3 = points[(i + 2).min(points.len() - 1)];
        let c1 = PointF {
            x: p1.x + (p2.x - p0.x) / 6.0 - origin.x,
            y: p1.y + (p2.y - p0.y) / 6.0 - origin.y,
        };
        let c2 = PointF {
            x: p2.x - (p3.x - p1.x) / 6.0 - origin.x,
            y: p2.y - (p3.y - p1.y) / 6.0 - origin.y,
        };
        pb.cubic_to(c1.x, c1.y, c2.x, c2.y, p2.x - origin.x, p2.y - origin.y);
    }
}

fn push_polyline(pb: &mut PathBuilder, points: &[PointF], origin: PointF) {
    let Some(first) = points.first() else {
        return;
    };
    pb.move_to(first.x - origin.x, first.y - origin.y);
    for p in &points[1..] {
        pb.line_to(p.x - origin.x, p.y - origin.y);
    }
    if points.len() == 1 {
        pb.line_to(first.x - origin.x + 0.1, first.y - origin.y);
    }
}

fn push_centerline(
    pb: &mut PathBuilder,
    samples: &[PointF],
    style: LineStyle,
    width: f32,
    origin: PointF,
) {
    let wave = style == LineStyle::Wave;
    let samples = if wave {
        wave_points(samples, width * 0.9, width * 4.0)
    } else {
        samples.to_vec()
    };
    if samples.is_empty() {
        return;
    }
    if wave {
        push_polyline(pb, &samples, origin);
        return;
    }
    if samples.len() == 2 {
        pb.move_to(samples[0].x - origin.x, samples[0].y - origin.y);
        pb.line_to(samples[1].x - origin.x, samples[1].y - origin.y);
        return;
    }
    push_polyline(pb, &samples, origin);
}

fn push_filled_head(
    pb: &mut PathBuilder,
    tip: PointF,
    toward: PointF,
    size: f32,
    concave: bool,
    origin: PointF,
) {
    let dx = tip.x - toward.x;
    let dy = tip.y - toward.y;
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let ux = dx / len;
    let uy = dy / len;
    let px = -uy;
    let py = ux;
    let back = PointF {
        x: tip.x - ux * size,
        y: tip.y - uy * size,
    };
    let left = PointF {
        x: back.x + px * size * 0.45,
        y: back.y + py * size * 0.45,
    };
    let right = PointF {
        x: back.x - px * size * 0.45,
        y: back.y - py * size * 0.45,
    };
    pb.move_to(tip.x - origin.x, tip.y - origin.y);
    pb.line_to(left.x - origin.x, left.y - origin.y);
    if concave {
        let notch = PointF {
            x: tip.x - ux * size * 0.93,
            y: tip.y - uy * size * 0.93,
        };
        pb.line_to(notch.x - origin.x, notch.y - origin.y);
    }
    pb.line_to(right.x - origin.x, right.y - origin.y);
    pb.close();
}

fn push_end_marker(
    pb: &mut PathBuilder,
    tip: PointF,
    toward: PointF,
    marker: EndMarker,
    size: f32,
    origin: PointF,
) {
    if marker == EndMarker::None {
        return;
    }
    let dx = tip.x - toward.x;
    let dy = tip.y - toward.y;
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let ux = dx / len;
    let uy = dy / len;
    let px = -uy;
    let py = ux;
    let t = |x: f32, y: f32| (x - origin.x, y - origin.y);
    match marker {
        EndMarker::None => {}
        EndMarker::Arrow => {
            let a = t(
                tip.x - ux * size - px * size * 0.45,
                tip.y - uy * size - py * size * 0.45,
            );
            let b = t(
                tip.x - ux * size + px * size * 0.45,
                tip.y - uy * size + py * size * 0.45,
            );
            let tip_local = t(tip.x, tip.y);
            pb.move_to(tip_local.0, tip_local.1);
            pb.line_to(a.0, a.1);
            pb.move_to(tip_local.0, tip_local.1);
            pb.line_to(b.0, b.1);
        }
        EndMarker::Dot => {
            let c = t(tip.x, tip.y);
            pb.push_circle(c.0, c.1, size * 0.22);
        }
        EndMarker::Diamond => {
            let long = size * 0.45;
            let wide = size * 0.28;
            let p0 = t(tip.x - ux * long, tip.y - uy * long);
            let p1 = t(
                tip.x - ux * long * 0.5 + px * wide,
                tip.y - uy * long * 0.5 + py * wide,
            );
            let p2 = t(tip.x, tip.y);
            let p3 = t(
                tip.x - ux * long * 0.5 - px * wide,
                tip.y - uy * long * 0.5 - py * wide,
            );
            pb.move_to(p0.0, p0.1);
            pb.line_to(p1.0, p1.1);
            pb.line_to(p2.0, p2.1);
            pb.line_to(p3.0, p3.1);
            pb.close();
        }
        EndMarker::Slash => {
            let a = t(tip.x - px * size * 0.45, tip.y - py * size * 0.45);
            let b = t(tip.x + px * size * 0.45, tip.y + py * size * 0.45);
            pb.move_to(a.0, a.1);
            pb.line_to(b.0, b.1);
        }
        EndMarker::Cross => {
            let a = t(tip.x - px * size * 0.35, tip.y - py * size * 0.35);
            let b = t(tip.x + px * size * 0.35, tip.y + py * size * 0.35);
            pb.move_to(a.0, a.1);
            pb.line_to(b.0, b.1);
            let c = t(tip.x - ux * size * 0.3, tip.y - uy * size * 0.3);
            let d = t(tip.x + ux * size * 0.15, tip.y + uy * size * 0.15);
            pb.move_to(c.0, c.1);
            pb.line_to(d.0, d.1);
        }
    }
}

fn push_tapered_arrow(pb: &mut PathBuilder, samples: &[PointF], width: f32, origin: PointF) {
    if samples.len() < 2 {
        return;
    }
    let tail = width * 0.45;
    let head = width * 2.2;
    let mut left = Vec::with_capacity(samples.len());
    let mut right = Vec::with_capacity(samples.len());
    for (i, p) in samples.iter().enumerate() {
        let prev = samples[i.saturating_sub(1)];
        let next = samples[(i + 1).min(samples.len() - 1)];
        let dx = next.x - prev.x;
        let dy = next.y - prev.y;
        let len = (dx * dx + dy * dy).sqrt().max(1e-3);
        let nx = -dy / len;
        let ny = dx / len;
        let t = i as f32 / (samples.len() - 1).max(1) as f32;
        let half = tail + (head - tail) * t;
        left.push(PointF {
            x: p.x + nx * half,
            y: p.y + ny * half,
        });
        right.push(PointF {
            x: p.x - nx * half,
            y: p.y - ny * half,
        });
    }
    let first = left[0];
    pb.move_to(first.x - origin.x, first.y - origin.y);
    for p in &left[1..] {
        pb.line_to(p.x - origin.x, p.y - origin.y);
    }
    if let Some(tip) = samples.last() {
        pb.line_to(tip.x - origin.x, tip.y - origin.y);
    }
    for p in right.iter().rev() {
        pb.line_to(p.x - origin.x, p.y - origin.y);
    }
    pb.close();
}

fn wave_points(points: &[PointF], amplitude: f32, wavelength: f32) -> Vec<PointF> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let wavelength = wavelength.max(4.0);
    let mut out = Vec::new();
    let mut travelled = 0.0f32;
    out.push(points[0]);
    for pair in points.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 0.01 {
            continue;
        }
        let nx = -dy / len;
        let ny = dx / len;
        let steps = ((len / 3.0).ceil() as usize).max(1);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let dist = travelled + len * t;
            let wave = (dist / wavelength * std::f32::consts::TAU).sin() * amplitude;
            out.push(PointF {
                x: a.x + dx * t + nx * wave,
                y: a.y + dy * t + ny * wave,
            });
        }
        travelled += len;
    }
    out
}

fn wrap_text(text: &str, width_chars: i32, font_px: f32) -> String {
    let _ = (width_chars, font_px);
    text.to_string()
}

fn rough_size(text: &str, style: &crate::annotation::TextStyle) -> (f32, f32) {
    let _ = style;
    let lines = text.lines().count().max(1) as f32;
    let widest = text
        .lines()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    (widest * style.font_px * 0.62, lines * style.font_px * 1.25)
}

fn arrow_tangent(from: PointF, to: PointF, curve: f32) -> f32 {
    let mid = arrow_midpoint(from, to, curve);
    (to.y - mid.y).atan2(to.x - mid.x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::{
        EndMarker, GeometryShape, HighlighterBlend, HighlighterMode, NumberForm,
        Stroke as StrokeStyle,
    };

    fn stroke() -> StrokeStyle {
        StrokeStyle::new(LinearRgba::opaque(1.0, 0.0, 0.0), 3.0)
    }

    #[test]
    fn rect_mask_has_coverage() {
        let mut raster = MaskRasterizer::new();
        let ann = Annotation::Geometry {
            rect: RectF::new(10.0, 10.0, 40.0, 30.0),
            shape: GeometryShape::Rect,
            corner: 0.0,
            start_deg: 0.0,
            sweep_deg: 360.0,
            inner: 0.0,
            stroke: stroke(),
            fill: None,
            rotation: 0.0,
        };
        let draws = raster.rasterize(&ann, (200, 200));
        assert_eq!(draws.len(), 1);
        let mask = &draws[0].mask;
        assert!(mask.rect.w > 40 && mask.rect.h > 30);
        let x = 4usize;
        let y = (mask.height() / 2) as usize;
        assert!(mask.data[y * mask.width() as usize + x] > 0);
        let cx = (mask.width() / 2) as usize;
        let cy = (mask.height() / 2) as usize;
        assert_eq!(mask.data[cy * mask.width() as usize + cx], 0);
    }

    #[test]
    fn geometry_respects_line_style() {
        let mut raster = MaskRasterizer::new();
        let mut count = |style: LineStyle| {
            let ann = Annotation::Geometry {
                rect: RectF::new(10.0, 10.0, 80.0, 50.0),
                shape: GeometryShape::Rect,
                corner: 0.0,
                start_deg: 0.0,
                sweep_deg: 360.0,
                inner: 0.0,
                stroke: StrokeStyle {
                    color: LinearRgba::opaque(1.0, 0.0, 0.0),
                    width: 4.0,
                    style,
                    opacity: 1.0,
                },
                fill: None,
                rotation: 0.0,
            };
            raster
                .rasterize(&ann, (120, 100))
                .iter()
                .map(|d| d.mask.data.iter().filter(|&&a| a > 0).count())
                .sum::<usize>()
        };
        let solid = count(LineStyle::Solid);
        let dashed = count(LineStyle::Dashed);
        assert!(solid > 0);
        assert!(dashed > 0);
        assert!(dashed < solid, "dashed={dashed} solid={solid}");
    }

    #[test]
    fn filled_rect_covers_centre() {
        let mut raster = MaskRasterizer::new();
        let ann = Annotation::Geometry {
            rect: RectF::new(10.0, 10.0, 40.0, 30.0),
            shape: GeometryShape::Rect,
            corner: 6.0,
            start_deg: 0.0,
            sweep_deg: 360.0,
            inner: 0.0,
            stroke: stroke(),
            fill: Some(LinearRgba::opaque(0.0, 1.0, 0.0)),
            rotation: 0.0,
        };
        let draws = raster.rasterize(&ann, (200, 200));
        assert_eq!(draws.len(), 1);
        let mask = &draws[0].mask;
        let cx = (mask.width() / 2) as usize;
        let cy = (mask.height() / 2) as usize;
        assert!(mask.data[cy * mask.width() as usize + cx] > 0);
    }

    #[test]
    fn ellipse_ring_has_a_hole() {
        let mut raster = MaskRasterizer::new();
        let ann = Annotation::Geometry {
            rect: RectF::new(20.0, 20.0, 100.0, 100.0),
            shape: GeometryShape::Ellipse,
            corner: 0.0,
            start_deg: 0.0,
            sweep_deg: 360.0,
            inner: 0.5,
            stroke: stroke(),
            fill: Some(LinearRgba::opaque(1.0, 1.0, 1.0)),
            rotation: 0.0,
        };
        let draws = raster.rasterize(&ann, (200, 200));
        let mask = &draws[0].mask;
        let cx = (mask.width() / 2) as usize;
        let cy = (mask.height() / 2) as usize;
        assert_eq!(mask.data[cy * mask.width() as usize + cx], 0);
        let edge = (mask.width() / 2) as usize - 40;
        assert!(mask.data[cy * mask.width() as usize + edge] > 0);
    }

    #[test]
    fn text_mask_is_non_empty() {
        let mut raster = MaskRasterizer::new();
        let ann = Annotation::Text {
            origin: PointF { x: 50.0, y: 50.0 },
            text: "Hi".into(),
            style: crate::annotation::TextStyle {
                color: LinearRgba::opaque(1.0, 1.0, 1.0),
                font_px: 32.0,
                family: None,
                bold: false,
                italic: false,
                stroke: None,
                background: None,
            },
            rotation: 0.0,
            pointer: None,
            wrap: TextWrap::None,
        };
        let draws = raster.rasterize(&ann, (200, 200));
        assert!(!draws.is_empty());
        assert!(draws.iter().any(|d| d.mask.data.iter().any(|&a| a > 0)));
    }

    #[test]
    fn number_styles_all_draw() {
        for style in NumberStyle::ALL {
            let mut raster = MaskRasterizer::new();
            let ann = Annotation::Number {
                center: PointF { x: 100.0, y: 100.0 },
                n: 3,
                color: LinearRgba::opaque(1.0, 0.0, 0.0),
                form: NumberForm::Arabic,
                style,
                size: 48.0,
                arrow: Some(PointF { x: 160.0, y: 130.0 }),
                arrow_width: 2.0,
                label: None,
            };
            let draws = raster.rasterize(&ann, (300, 300));
            assert!(!draws.is_empty(), "{style:?}");
        }
    }

    #[test]
    fn spotlight_union_keeps_region_bright() {
        let raster = MaskRasterizer::new();
        let mask = raster
            .spotlight_union(
                &[(RectF::new(20.0, 20.0, 50.0, 50.0), false, 0.0)],
                (100, 100),
            )
            .unwrap();
        assert_eq!(mask.rect, RectI::new(0, 0, 100, 100));
        let inside = mask.data[45 * 100 + 45];
        let outside = mask.data[5 * 100 + 5];
        assert_eq!(inside, 0);
        assert!(outside > 250);
    }

    #[test]
    fn every_arrow_kind_draws() {
        for kind in ArrowKind::ALL {
            for double in [false, true] {
                if double && !kind.supports_double() {
                    continue;
                }
                let mut raster = MaskRasterizer::new();
                let ann = Annotation::Arrow {
                    from: PointF { x: 40.0, y: 120.0 },
                    to: PointF { x: 180.0, y: 60.0 },
                    curve: 30.0,
                    kind,
                    double,
                    stroke: StrokeStyle {
                        color: LinearRgba::opaque(1.0, 0.0, 0.0),
                        width: 5.0,
                        style: LineStyle::Dashed,
                        opacity: 1.0,
                    },
                    text: None,
                };
                let draws = raster.rasterize(&ann, (240, 200));
                assert!(!draws.is_empty(), "{kind:?} double={double}");
            }
        }
    }

    #[test]
    fn polyline_wave_fill_and_markers_draw() {
        let mut raster = MaskRasterizer::new();
        let points = vec![
            PointF { x: 20.0, y: 80.0 },
            PointF { x: 80.0, y: 40.0 },
            PointF { x: 140.0, y: 90.0 },
            PointF { x: 200.0, y: 50.0 },
        ];
        let ann = Annotation::Polyline {
            points: points.clone(),
            curve: true,
            fill: Some(LinearRgba::opaque(0.0, 1.0, 0.0)),
            start: EndMarker::Dot,
            end: EndMarker::Diamond,
            stroke: StrokeStyle {
                color: LinearRgba::opaque(1.0, 0.0, 0.0),
                width: 4.0,
                style: LineStyle::Wave,
                opacity: 1.0,
            },
        };
        let draws = raster.rasterize(&ann, (240, 160));
        assert!(draws.len() >= 2);
        assert!(draws.iter().any(|d| d.mask.data.iter().any(|&a| a > 0)));
    }

    #[test]
    fn rotated_text_with_effects_draws() {
        let mut raster = MaskRasterizer::new();
        let ann = Annotation::Text {
            origin: PointF { x: 30.0, y: 30.0 },
            text: "旋转文本".into(),
            style: crate::annotation::TextStyle {
                color: LinearRgba::opaque(1.0, 1.0, 1.0),
                font_px: 28.0,
                family: None,
                bold: true,
                italic: false,
                stroke: Some(crate::annotation::TextStroke {
                    color: LinearRgba::opaque(0.0, 0.0, 0.0),
                    width: 2.0,
                }),
                background: Some(crate::annotation::TextBackground {
                    color: LinearRgba::opaque(0.0, 0.0, 1.0),
                    opacity: 0.8,
                    corner: 4.0,
                    padding: 4.0,
                }),
            },
            rotation: 0.3,
            pointer: Some(PointF { x: 30.0, y: 120.0 }),
            wrap: TextWrap::Word,
        };
        let draws = raster.rasterize(&ann, (240, 200));
        assert!(draws.len() >= 4, "background + outline + text + pointer");
        assert!(draws.iter().any(|d| d.mask.data.iter().any(|&a| a > 0)));
    }

    #[test]
    fn highlighter_modes_draw() {
        for mode in [HighlighterMode::Line, HighlighterMode::Rect] {
            let mut raster = MaskRasterizer::new();
            let ann = Annotation::Highlighter {
                mode,
                points: vec![PointF { x: 10.0, y: 20.0 }, PointF { x: 80.0, y: 20.0 }],
                color: LinearRgba::opaque(1.0, 0.8, 0.0),
                width: 16.0,
                blend: HighlighterBlend::Multiply,
                opacity: 0.7,
            };
            let draws = raster.rasterize(&ann, (120, 60));
            assert_eq!(draws.len(), 1, "{mode:?}");
        }
    }

    #[test]
    fn rotated_rounded_effect_mask_has_coverage() {
        let raster = MaskRasterizer::new();
        let mask = raster
            .rotated_rect_mask(RectF::new(20.0, 20.0, 80.0, 40.0), 10.0, 0.35, (160, 120))
            .unwrap();
        assert!(mask.data.iter().any(|&a| a > 0));
        assert!(mask.rect.w > 80 || mask.rect.h > 40);
    }

    #[test]
    fn overlapping_spotlights_are_a_union() {
        let raster = MaskRasterizer::new();
        let mask = raster
            .spotlight_union(
                &[
                    (RectF::new(10.0, 10.0, 50.0, 50.0), false, 0.0),
                    (RectF::new(40.0, 40.0, 50.0, 50.0), false, 0.0),
                ],
                (100, 100),
            )
            .unwrap();
        // Overlap stays bright, not only the exclusive parts.
        assert_eq!(mask.data[45 * 100 + 45], 0);
        assert_eq!(mask.data[15 * 100 + 15], 0);
        assert!(mask.data[90 * 100 + 90] > 250);
    }

    #[test]
    fn rasterizes_single_line_text_mask() {
        let (width, height, data) = rasterize_text_line("Copy", 28.0, false).unwrap();
        assert!(width > 10 && height > 10);
        assert_eq!(data.len(), width as usize * height as usize);
        assert!(data.iter().any(|&coverage| coverage > 0));
    }

    #[test]
    fn effect_areas_and_eraser_draw() {
        let raster = MaskRasterizer::new();
        let area = EffectArea::Rect(RectF::new(10.0, 10.0, 40.0, 30.0));
        assert!(raster.area_mask(&area, (100, 100)).is_some());
        let brush = EffectArea::Brush {
            points: vec![PointF { x: 10.0, y: 40.0 }, PointF { x: 80.0, y: 40.0 }],
            width: 10.0,
        };
        let mask = raster.area_mask(&brush, (100, 100)).unwrap();
        let x = (40 - mask.rect.x) as usize;
        let y = (40 - mask.rect.y) as usize;
        assert!(mask.data[y * mask.width() as usize + x] > 0);
    }

    #[test]
    fn eraser_brush_mask_covers_stroke() {
        let raster = MaskRasterizer::new();
        let mask = raster
            .brush_mask(
                &[PointF { x: 10.0, y: 10.0 }, PointF { x: 90.0, y: 10.0 }],
                12.0,
                (100, 100),
            )
            .unwrap();
        let cx = (50 - mask.rect.x) as usize;
        let cy = (10 - mask.rect.y) as usize;
        assert!(mask.data[cy * mask.width() as usize + cx] > 0);
        let low = (50 - mask.rect.x) as usize;
        let bottom = mask.height() as usize - 1;
        assert_eq!(mask.data[bottom * mask.width() as usize + low], 0);
    }
}
