//! Annotation creation, editing, undo history and canvas rebuild.

use super::*;

// ---------------------------------------------------------------------------
// Annotation creation and editing
// ---------------------------------------------------------------------------

impl OverlaySession {
    pub(super) fn push_history(&mut self) {
        self.click_commit = None;
        self.style_edit_active = false;
        self.history
            .push((self.annotations.clone(), self.number_next));
        if self.history.len() > HISTORY_LIMIT {
            self.history.remove(0);
        }
        self.redo.clear();
    }

    pub(super) fn undo(&mut self) {
        if let Some((previous, number_next)) = self.history.pop() {
            self.redo
                .push((std::mem::take(&mut self.annotations), self.number_next));
            self.annotations = previous;
            self.number_next = number_next;
            self.selected = None;
            self.drag = None;
            self.editing_effect = None;
            self.last_drag_rebuild = None;
            self.handle_marks.clear();
            self.rebuild_canvas();
        }
    }

    pub(super) fn redo(&mut self) {
        if let Some((next, number_next)) = self.redo.pop() {
            self.history
                .push((std::mem::take(&mut self.annotations), self.number_next));
            self.annotations = next;
            self.number_next = number_next;
            self.selected = None;
            self.drag = None;
            self.editing_effect = None;
            self.last_drag_rebuild = None;
            self.handle_marks.clear();
            self.rebuild_canvas();
        }
    }

    pub(super) fn clear_all(&mut self) {
        self.annotations.clear();
        self.raster_cache.clear();
        self.history.clear();
        self.redo.clear();
        self.draft = None;
        self.draft_start = None;
        self.polyline_points.clear();
        self.polyline_press = None;
        self.selected = None;
        self.drag = None;
        self.editing_effect = None;
        self.last_drag_rebuild = None;
        self.style_dirty = false;
        self.handle_marks.clear();
        self.number_next = 1;
        self.click_commit = None;
        self.rebuild_canvas();
    }

    pub(super) fn delete_selected(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        if index >= self.annotations.len() {
            self.selected = None;
            return;
        }
        self.push_history();
        let removed = self.annotations.remove(index);
        if let Annotation::Number { n, form, .. } = &removed {
            renumber_numbers(&mut self.annotations, *n, *form);
        }
        self.selected = None;
        self.drag = None;
        self.editing_effect = None;
        self.last_drag_rebuild = None;
        self.handle_marks.clear();
        self.rebuild_canvas();
    }

    pub(super) fn nudge_selected(&mut self, dx: f32, dy: f32) {
        let Some(index) = self.selected else {
            return;
        };
        if index >= self.annotations.len() {
            return;
        }
        self.push_history();
        let step = if self.modifiers.alt_key() { 0.5 } else { 2.0 };
        let bounds = self.frame_bounds();
        if let Some(ann) = self.annotations.get_mut(index) {
            ann.translate(dx * step, dy * step, bounds);
        }
        self.rebuild_canvas();
        self.refresh_handle_marks();
    }

    pub(super) fn load_style_from(&mut self, index: usize) {
        let Some(ann) = self.annotations.get(index).cloned() else {
            return;
        };
        self.ui.remember_style();
        match &ann {
            Annotation::Geometry {
                shape,
                corner,
                stroke,
                fill,
                ..
            } => {
                self.ui.tool = if *shape == GeometryShape::Rect {
                    Tool::Rect
                } else {
                    Tool::Ellipse
                };
                self.ui.last_geometry = self.ui.tool;
                self.ui.corner = *corner;
                self.ui.fill = fill.is_some();
                self.load_stroke(stroke);
                if let Some(fill) = fill {
                    self.ui.opacity = fill.a;
                }
            }
            Annotation::Arrow {
                kind,
                double,
                stroke,
                ..
            } => {
                self.ui.tool = Tool::Arrow;
                self.ui.last_arrow = Tool::Arrow;
                self.ui.arrow_kind = *kind;
                self.ui.arrow_double = *double;
                self.load_stroke(stroke);
            }
            Annotation::Polyline {
                curve,
                fill,
                start,
                end,
                stroke,
                ..
            } => {
                self.ui.tool = Tool::Polyline;
                self.ui.last_arrow = Tool::Polyline;
                self.ui.polyline_curve = *curve;
                self.ui.polyline_fill = fill.is_some();
                self.ui.start_marker = *start;
                self.ui.end_marker = *end;
                self.load_stroke(stroke);
                if let Some(fill) = fill {
                    self.ui.opacity = fill.a;
                }
            }
            Annotation::Pen { stroke, smooth, .. } => {
                self.ui.tool = Tool::Pen;
                self.ui.last_pencil = Tool::Pen;
                self.ui.smooth_pen = *smooth;
                self.load_stroke(stroke);
            }
            Annotation::Highlighter {
                mode,
                color,
                width,
                blend,
                opacity,
                ..
            } => {
                self.ui.tool = Tool::Highlighter;
                self.ui.last_pencil = Tool::Highlighter;
                self.ui.highlight_mode = *mode;
                self.ui.highlight_blend = *blend;
                self.ui.opacity = *opacity;
                self.ui.stroke_px = *width;
                self.load_color(*color);
            }
            Annotation::Text { style, wrap, .. } => {
                self.ui.tool = Tool::Text;
                self.ui.font_px = style.font_px;
                self.ui.text_bold = style.bold;
                self.ui.text_italic = style.italic;
                self.ui.text_outline = style.stroke.is_some();
                if let Some(stroke) = &style.stroke {
                    self.ui.text_outline_px = stroke.width;
                }
                self.ui.text_background = style.background.is_some();
                if let Some(bg) = &style.background {
                    self.ui.text_bg_opacity = bg.opacity;
                    self.ui.text_bg_corner = bg.corner;
                    self.ui.text_bg_padding = bg.padding;
                }
                self.ui.text_family = style.family.clone();
                self.ui.text_wrap = *wrap;
                self.load_color(style.color);
            }
            Annotation::Number {
                color,
                form,
                style,
                size,
                arrow,
                arrow_width,
                ..
            } => {
                self.ui.tool = Tool::Number;
                self.ui.number_form = *form;
                self.ui.number_style = *style;
                self.ui.number_size = *size;
                self.ui.number_arrow = arrow.is_some();
                self.ui.number_arrow_width = *arrow_width;
                self.load_color(*color);
            }
            Annotation::Spotlight {
                ellipse,
                corner,
                opacity,
                stroke,
                ..
            } => {
                self.ui.tool = Tool::Spotlight;
                self.ui.last_geometry = Tool::Spotlight;
                self.ui.spotlight_ellipse = *ellipse;
                self.ui.spotlight_corner = *corner;
                self.ui.spotlight_opacity = *opacity;
                self.ui.spotlight_stroke = stroke.is_some();
                if let Some(stroke) = stroke {
                    self.load_stroke(stroke);
                }
            }
            Annotation::Effect {
                area,
                mode,
                strength,
                color,
                corner,
                ..
            } => {
                self.ui.tool = if matches!(mode, MosaicMode::Blur) {
                    Tool::Blur
                } else {
                    Tool::Mosaic
                };
                self.ui.mosaic_mode = *mode;
                self.ui.mosaic_strength = *strength;
                self.ui.mosaic_brush = area.is_brush();
                self.ui.corner = *corner;
                if let EffectArea::Brush { width, .. } = area {
                    self.ui.mosaic_brush_px = *width;
                }
                self.load_color(*color);
            }
            Annotation::Eraser { area } => {
                self.ui.tool = Tool::Eraser;
                self.ui.eraser_rect = matches!(area, EffectArea::Rect(_));
                if let EffectArea::Brush { width, .. } = area {
                    self.ui.eraser_px = *width;
                }
            }
        }
        self.ui.remember_style();
    }

    fn load_stroke(&mut self, stroke: &Stroke) {
        self.ui.stroke_px = stroke.width;
        self.ui.line_style = stroke.style;
        self.ui.opacity = stroke.opacity;
        self.load_color(stroke.color);
    }

    fn load_color(&mut self, color: LinearRgba) {
        let q = |v: f32| (srgb_oetf(v).clamp(0.0, 1.0) * 255.0).round() as u8;
        let rgb = [q(color.r), q(color.g), q(color.b)];
        if let Some(index) = COLORS.iter().position(|c| *c == rgb) {
            self.ui.color_index = index;
            self.ui.custom_active = false;
        } else {
            self.ui.custom_color = rgb;
            self.ui.custom_active = true;
        }
    }

    pub(super) fn apply_style_to(&mut self, index: usize) {
        let tool = self.ui.tool;
        let Some(ann) = self.annotations.get_mut(index) else {
            return;
        };
        if !annotation_matches_tool(ann, tool) {
            return;
        }
        let is_effect = matches!(ann, Annotation::Effect { .. });
        match ann {
            Annotation::Geometry {
                shape,
                corner,
                stroke,
                fill,
                ..
            } => {
                *shape = if self.ui.tool == Tool::Ellipse {
                    GeometryShape::Ellipse
                } else {
                    GeometryShape::Rect
                };
                *corner = self.ui.corner;
                *stroke = self.ui.stroke();
                *fill = self.ui.fill.then(|| LinearRgba {
                    a: self.ui.opacity,
                    ..self.ui.current_color()
                });
            }
            Annotation::Arrow {
                kind,
                double,
                stroke,
                ..
            } => {
                *kind = self.ui.arrow_kind;
                *double = self.ui.arrow_double;
                *stroke = self.ui.stroke();
            }
            Annotation::Polyline {
                curve,
                fill,
                start,
                end,
                stroke,
                ..
            } => {
                *curve = self.ui.polyline_curve;
                *fill = self.ui.polyline_fill.then(|| LinearRgba {
                    a: self.ui.opacity,
                    ..self.ui.current_color()
                });
                *start = self.ui.start_marker;
                *end = self.ui.end_marker;
                *stroke = self.ui.stroke();
            }
            Annotation::Pen { stroke, smooth, .. } => {
                *stroke = self.ui.stroke();
                *smooth = self.ui.smooth_pen;
            }
            Annotation::Highlighter {
                mode,
                color,
                width,
                blend,
                opacity,
                points,
            } => {
                *mode = self.ui.highlight_mode;
                *color = self.ui.current_color();
                *width = self.ui.stroke_px;
                *blend = self.ui.highlight_blend;
                *opacity = self.ui.opacity;
                if points.len() > 2 && *mode == HighlighterMode::Line {
                    let first = points[0];
                    let last = *points.last().unwrap_or(&first);
                    points.clear();
                    points.push(first);
                    points.push(last);
                }
            }
            Annotation::Text { style, wrap, .. } => {
                *style = self.ui.text_style();
                *wrap = self.ui.text_wrap;
            }
            Annotation::Number {
                color,
                form,
                style,
                size,
                arrow,
                arrow_width,
                center,
                ..
            } => {
                *color = self.ui.current_color();
                *form = self.ui.number_form;
                *style = self.ui.number_style;
                *size = self.ui.number_size;
                *arrow_width = self.ui.number_arrow_width;
                if self.ui.number_arrow && arrow.is_none() {
                    let r = self.ui.number_size * 0.5;
                    *arrow = Some(PointF {
                        x: center.x + r + 40.0,
                        y: center.y + r + 40.0,
                    });
                } else if !self.ui.number_arrow {
                    *arrow = None;
                }
            }
            Annotation::Spotlight {
                ellipse,
                corner,
                opacity,
                stroke,
                ..
            } => {
                *ellipse = self.ui.spotlight_ellipse;
                *corner = self.ui.spotlight_corner;
                *opacity = self.ui.spotlight_opacity;
                *stroke = self.ui.spotlight_stroke.then(|| self.ui.stroke());
            }
            Annotation::Effect {
                mode,
                strength,
                color,
                corner,
                ..
            } => {
                *mode = self.ui.mosaic_mode;
                *strength = self.ui.mosaic_strength;
                *color = self.ui.current_color();
                *corner = self.ui.corner;
            }
            Annotation::Eraser { area } => {
                if let EffectArea::Brush { width, .. } = area {
                    *width = self.ui.eraser_px;
                }
            }
        }
        self.sync_spotlights();
        if self.left_down {
            self.style_dirty = true;
            if is_effect {
                self.editing_effect = Some(index);
                self.preview_effect_annotation(index, false);
            } else {
                self.rebuild_during_drag();
            }
        } else {
            self.style_dirty = false;
            if is_effect {
                self.editing_effect = None;
            }
            self.rebuild_canvas();
        }
        self.refresh_handle_marks();
    }

    fn sync_spotlights(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(Annotation::Spotlight {
            opacity, stroke, ..
        }) = self.annotations.get(index)
        else {
            return;
        };
        let opacity = *opacity;
        let stroke = stroke.clone();
        for ann in &mut self.annotations {
            if let Annotation::Spotlight {
                opacity: o,
                stroke: s,
                ..
            } = ann
            {
                *o = opacity;
                *s = stroke.clone();
            }
        }
    }

    pub(super) fn snap_angle(&self, from: PointF, to: PointF) -> PointF {
        snap_angle(self.modifiers.shift_key(), from, to)
    }

    fn snap_square(&self, a: PointF, b: PointF) -> RectF {
        snap_square(self.modifiers.shift_key(), a, b)
    }
}

pub(super) fn snap_angle(shift: bool, from: PointF, to: PointF) -> PointF {
    if !shift {
        return to;
    }
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return to;
    }
    let angle =
        (dy.atan2(dx) / (std::f32::consts::PI / 4.0)).round() * (std::f32::consts::PI / 4.0);
    PointF {
        x: from.x + len * angle.cos(),
        y: from.y + len * angle.sin(),
    }
}

pub(super) fn snap_square(shift: bool, a: PointF, b: PointF) -> RectF {
    if !shift {
        return rect_between(a, b);
    }
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let side = dx.abs().max(dy.abs());
    let sx = if dx < 0.0 { -1.0 } else { 1.0 };
    let sy = if dy < 0.0 { -1.0 } else { 1.0 };
    rect_between(
        a,
        PointF {
            x: a.x + side * sx,
            y: a.y + side * sy,
        },
    )
}

/// Close the numbering gap left by a deleted serial number when the
/// "删除序号时修改其他项" option is enabled: every following number of the same
/// form shifts down by one, but only while the remaining sequence is
/// contiguous; a sparse sequence is left alone.
pub(super) fn renumber_numbers(annotations: &mut [Annotation], removed: u32, form: NumberForm) {
    let values: Vec<u32> = annotations
        .iter()
        .filter_map(|ann| match ann {
            Annotation::Number { n, form: f, .. } if *f == form => Some(*n),
            _ => None,
        })
        .collect();
    let Some(max) = values.iter().copied().max() else {
        return;
    };
    if !(removed + 1..=max).all(|value| values.contains(&value)) {
        return;
    }
    for ann in annotations.iter_mut() {
        if let Annotation::Number { n, form: f, .. } = ann
            && *f == form
            && *n > removed
        {
            *n -= 1;
        }
    }
}

impl OverlaySession {
    pub(super) fn begin_annotation(&mut self) {
        self.selected = None;
        self.handle_marks.clear();
        let color = self.ui.current_color();
        match self.ui.tool {
            Tool::Rect | Tool::Ellipse => {
                self.draft_start = Some(self.cursor);
                let rect = self.snap_square(self.cursor, self.cursor);
                self.draft = Some(Annotation::Geometry {
                    rect,
                    shape: if self.ui.tool == Tool::Rect {
                        GeometryShape::Rect
                    } else {
                        GeometryShape::Ellipse
                    },
                    corner: self.ui.corner,
                    start_deg: 0.0,
                    sweep_deg: 360.0,
                    inner: 0.0,
                    stroke: self.ui.stroke(),
                    fill: self.ui.fill.then_some(LinearRgba {
                        a: self.ui.opacity,
                        ..color
                    }),
                    rotation: 0.0,
                });
            }
            Tool::Spotlight => {
                self.draft_start = Some(self.cursor);
                self.draft = Some(Annotation::Spotlight {
                    rect: self.snap_square(self.cursor, self.cursor),
                    ellipse: self.ui.spotlight_ellipse,
                    corner: self.ui.spotlight_corner,
                    opacity: self.ui.spotlight_opacity,
                    stroke: self.ui.spotlight_stroke.then(|| self.ui.stroke()),
                });
            }
            Tool::Arrow => {
                self.draft_start = Some(self.cursor);
                self.draft = Some(Annotation::Arrow {
                    from: self.cursor,
                    to: self.cursor,
                    curve: 0.0,
                    kind: self.ui.arrow_kind,
                    double: self.ui.arrow_double,
                    stroke: self.ui.stroke(),
                    text: None,
                });
            }
            Tool::Polyline => {
                self.polyline_points.clear();
                self.polyline_points.push(self.cursor);
                self.polyline_press = Some(self.cursor);
                self.draft = Some(Annotation::Polyline {
                    points: vec![self.cursor],
                    curve: self.ui.polyline_curve,
                    fill: self.ui.polyline_fill.then_some(LinearRgba {
                        a: self.ui.opacity,
                        ..color
                    }),
                    start: self.ui.start_marker,
                    end: self.ui.end_marker,
                    stroke: self.ui.stroke(),
                });
            }
            Tool::Pen | Tool::Highlighter => {
                self.draft_start = Some(self.cursor);
                self.shift_anchor = Some(self.cursor);
                let points = vec![self.cursor];
                self.draft = Some(if self.ui.tool == Tool::Pen {
                    Annotation::Pen {
                        points,
                        stroke: self.ui.stroke(),
                        smooth: self.ui.smooth_pen,
                    }
                } else if self.ui.highlight_mode == HighlighterMode::Rect {
                    Annotation::Highlighter {
                        mode: HighlighterMode::Rect,
                        points: vec![self.cursor, self.cursor],
                        color,
                        width: self.ui.stroke_px,
                        blend: self.ui.highlight_blend,
                        opacity: self.ui.opacity,
                    }
                } else {
                    Annotation::Highlighter {
                        mode: HighlighterMode::Line,
                        points,
                        color,
                        width: self.ui.stroke_px,
                        blend: self.ui.highlight_blend,
                        opacity: self.ui.opacity,
                    }
                });
            }
            Tool::Number => {
                self.draft_start = Some(self.cursor);
                self.draft = Some(Annotation::Number {
                    center: self.cursor,
                    n: self.number_next,
                    color,
                    form: self.ui.number_form,
                    style: self.ui.number_style,
                    size: self.ui.number_size,
                    arrow: None,
                    arrow_width: self.ui.number_arrow_width,
                    label: None,
                });
            }
            Tool::Mosaic | Tool::Blur => {
                self.draft_start = Some(self.cursor);
                self.shift_anchor = Some(self.cursor);
                let area = if self.ui.mosaic_brush {
                    EffectArea::Brush {
                        points: vec![self.cursor],
                        width: self.ui.mosaic_brush_px,
                    }
                } else {
                    EffectArea::Rect(self.snap_square(self.cursor, self.cursor))
                };
                self.draft = Some(Annotation::Effect {
                    area,
                    mode: self.ui.mosaic_mode,
                    strength: self.ui.mosaic_strength,
                    color,
                    corner: if self.ui.mosaic_brush {
                        0.0
                    } else {
                        self.ui.corner
                    },
                    rotation: 0.0,
                });
            }
            Tool::Eraser => {
                self.draft_start = Some(self.cursor);
                self.shift_anchor = Some(self.cursor);
                let area = if self.ui.eraser_rect {
                    EffectArea::Rect(self.snap_square(self.cursor, self.cursor))
                } else {
                    EffectArea::Brush {
                        points: vec![self.cursor],
                        width: self.ui.eraser_px,
                    }
                };
                self.draft = Some(Annotation::Eraser { area });
            }
            Tool::Select | Tool::Text | Tool::Ocr => {}
        }
    }

    pub(super) fn update_draft(&mut self) {
        let Some(start) = self.draft_start else {
            return;
        };
        let cursor = self.cursor;
        if (cursor.x - start.x).abs() > DOUBLE_CLICK_PX
            || (cursor.y - start.y).abs() > DOUBLE_CLICK_PX
        {
            self.last_click = None;
        }
        let shift = self.modifiers.shift_key();
        let square = self.snap_square(start, cursor);
        let snapped_end = self.snap_angle(start, cursor);
        match self.draft.as_mut() {
            Some(Annotation::Geometry { rect, .. }) | Some(Annotation::Spotlight { rect, .. }) => {
                *rect = square;
            }
            Some(Annotation::Arrow { from, to, .. }) => {
                *to = snap_angle(shift, *from, cursor);
            }
            Some(Annotation::Effect {
                area: EffectArea::Rect(rect),
                ..
            })
            | Some(Annotation::Eraser {
                area: EffectArea::Rect(rect),
            }) => {
                *rect = square;
            }
            Some(Annotation::Highlighter {
                mode: HighlighterMode::Rect,
                points,
                ..
            }) => {
                points.clear();
                let rect = snap_square(shift, start, cursor);
                points.push(PointF {
                    x: rect.x,
                    y: rect.y,
                });
                points.push(PointF {
                    x: rect.right(),
                    y: rect.bottom(),
                });
            }
            Some(Annotation::Highlighter {
                mode: HighlighterMode::Line,
                points,
                ..
            }) => {
                points.clear();
                points.push(start);
                let end = if self.ui.highlight_snap && !shift {
                    snap_angle(true, start, cursor)
                } else if shift {
                    snapped_end
                } else {
                    cursor
                };
                points.push(end);
            }
            Some(Annotation::Pen { points, .. }) => {
                if shift {
                    if points.len() >= 2 {
                        *points.last_mut().expect("point") = cursor;
                    } else {
                        points.push(cursor);
                    }
                } else {
                    self.shift_anchor = Some(cursor);
                    if points.last().is_none_or(|p| {
                        let dx = p.x - cursor.x;
                        let dy = p.y - cursor.y;
                        dx * dx + dy * dy > 1.0
                    }) {
                        points.push(cursor);
                    }
                }
            }
            Some(Annotation::Effect {
                area: EffectArea::Brush { points, .. },
                ..
            })
            | Some(Annotation::Eraser {
                area: EffectArea::Brush { points, .. },
            }) => {
                if shift {
                    if points.len() >= 2 {
                        *points.last_mut().expect("point") = cursor;
                    } else {
                        points.push(cursor);
                    }
                } else {
                    self.shift_anchor = Some(cursor);
                    if points.last().is_none_or(|p| {
                        let dx = p.x - cursor.x;
                        let dy = p.y - cursor.y;
                        dx * dx + dy * dy > 1.0
                    }) {
                        points.push(cursor);
                    }
                }
            }
            Some(Annotation::Number { arrow, .. }) => {
                *arrow = Some(snapped_end);
            }
            _ => {}
        }
        self.preview_draft_effect();
    }

    pub(super) fn finish_annotation(&mut self) {
        let Some(mut ann) = self.draft.take() else {
            self.draft_start = None;
            return;
        };
        self.draft_start = None;
        self.shift_anchor = None;
        let (w, h) = self.frame_bounds();
        match &mut ann {
            Annotation::Geometry { rect, .. } | Annotation::Spotlight { rect, .. } => {
                rect.x = rect.x.clamp(0.0, w);
                rect.y = rect.y.clamp(0.0, h);
                rect.w = rect.w.min(w - rect.x);
                rect.h = rect.h.min(h - rect.y);
            }
            Annotation::Effect {
                area: EffectArea::Rect(rect),
                ..
            }
            | Annotation::Eraser {
                area: EffectArea::Rect(rect),
            } => {
                rect.x = rect.x.clamp(0.0, w);
                rect.y = rect.y.clamp(0.0, h);
                rect.w = rect.w.min(w - rect.x);
                rect.h = rect.h.min(h - rect.y);
            }
            _ => {}
        }
        let valid = match &ann {
            Annotation::Geometry { rect, .. } | Annotation::Spotlight { rect, .. } => {
                rect.w > 1.0 && rect.h > 1.0
            }
            Annotation::Arrow { from, to, .. } => {
                (from.x - to.x).abs() + (from.y - to.y).abs() > 1.0
            }
            Annotation::Polyline { points, .. } => points.len() >= 2,
            Annotation::Pen { points, .. } => !points.is_empty(),
            Annotation::Highlighter { points, .. } => points.len() >= 2,
            Annotation::Number { arrow, .. } => {
                arrow.is_none_or(|arrow| arrow.x.is_finite() && arrow.y.is_finite())
            }
            Annotation::Effect { area, .. } => match area {
                EffectArea::Rect(rect) => rect.w > 2.0 && rect.h > 2.0,
                EffectArea::Brush { points, .. } => !points.is_empty(),
            },
            Annotation::Eraser { area } => match area {
                EffectArea::Rect(rect) => rect.w > 2.0 && rect.h > 2.0,
                EffectArea::Brush { points, .. } => !points.is_empty(),
            },
            Annotation::Text { text, .. } => !text.trim().is_empty(),
        };
        if !valid {
            self.renderer.preview_effect(None);
            self.last_effect_preview = None;
            self.window.request_redraw();
            return;
        }
        if matches!(ann, Annotation::Number { .. }) {
            self.number_next = self.number_next.saturating_add(1);
        }
        self.commit_annotation(ann);
    }

    pub(super) fn update_polyline_preview(&mut self) {
        let mut points = self.polyline_points.clone();
        points.push(self.snap_angle(*points.last().unwrap_or(&self.cursor), self.cursor));
        self.draft = Some(Annotation::Polyline {
            points,
            curve: self.ui.polyline_curve,
            fill: self.ui.polyline_fill.then(|| LinearRgba {
                a: self.ui.opacity,
                ..self.ui.current_color()
            }),
            start: self.ui.start_marker,
            end: self.ui.end_marker,
            stroke: self.ui.stroke(),
        });
    }

    /// Finish the in-progress polyline; returns false when there was none.
    pub(super) fn finish_polyline(&mut self) -> bool {
        if self.polyline_points.is_empty() && self.draft.is_none() {
            return false;
        }
        let points = std::mem::take(&mut self.polyline_points);
        self.polyline_press = None;
        self.draft = None;
        if points.len() >= 2 {
            let ann = Annotation::Polyline {
                points,
                curve: self.ui.polyline_curve,
                fill: self.ui.polyline_fill.then(|| LinearRgba {
                    a: self.ui.opacity,
                    ..self.ui.current_color()
                }),
                start: self.ui.start_marker,
                end: self.ui.end_marker,
                stroke: self.ui.stroke(),
            };
            self.commit_annotation(ann);
        }
        true
    }

    pub(super) fn cancel_polyline(&mut self) {
        self.polyline_points.clear();
        self.polyline_press = None;
        self.draft = None;
    }

    fn commit_annotation(&mut self, ann: Annotation) {
        log::debug!("commit {ann:?}");
        if let Annotation::Spotlight {
            opacity, stroke, ..
        } = &ann
        {
            for existing in &mut self.annotations {
                if let Annotation::Spotlight {
                    opacity: o,
                    stroke: s,
                    ..
                } = existing
                {
                    *o = *opacity;
                    *s = stroke.clone();
                }
            }
        }
        self.push_history();
        let editable = annotation_editable(&ann);
        self.annotations.push(ann);
        if editable {
            self.selected = Some(self.annotations.len() - 1);
        } else {
            self.selected = None;
            self.handle_marks.clear();
        }
        self.rebuild_canvas();
        if editable {
            self.refresh_handle_marks();
        }
    }

    pub(super) fn rebuild_canvas(&mut self) {
        let frame_size = self.renderer.frame_size();
        let mut ops: Vec<CompositeOp> = Vec::new();
        let spotlight_opacity = self
            .annotations
            .iter()
            .find_map(|ann| match ann {
                Annotation::Spotlight { opacity, .. } => Some(*opacity),
                _ => None,
            })
            .unwrap_or(0.7);
        let spotlight_regions: Vec<(RectF, bool, f32)> = self
            .annotations
            .iter()
            .filter_map(|ann| match ann {
                Annotation::Spotlight {
                    rect,
                    ellipse,
                    corner,
                    ..
                } => Some((*rect, *ellipse, *corner)),
                _ => None,
            })
            .collect();
        self.last_effect_preview = None;
        let mut spotlight_emitted = false;
        for index in 0..self.annotations.len() {
            let ann = &self.annotations[index];
            match ann {
                Annotation::Spotlight { .. } => {
                    let mut heads = cached_rasterize(
                        ann,
                        index,
                        &mut self.raster,
                        &mut self.raster_cache,
                        frame_size,
                    );
                    ops.extend(
                        heads
                            .drain(..)
                            .map(|draw| CompositeOp::Mask(draw, MaskBlend::Normal)),
                    );
                    if spotlight_emitted {
                        continue;
                    }
                    spotlight_emitted = true;
                    if let Some(mask) = self.raster.spotlight_union(&spotlight_regions, frame_size)
                    {
                        ops.push(CompositeOp::Mask(
                            iris_core::mask::MaskDraw {
                                mask,
                                color: LinearRgba::opaque(0.0, 0.0, 0.0),
                            },
                            MaskBlend::Normal,
                        ));
                        // The black draw above carries no alpha; emit the dim
                        // pass with the shared opacity instead.
                        if let Some(CompositeOp::Mask(draw, _)) = ops.last_mut() {
                            draw.color.a = spotlight_opacity;
                        }
                    }
                }
                Annotation::Effect {
                    area,
                    mode,
                    strength,
                    color,
                    corner,
                    rotation,
                } => {
                    if let Some(op) = effect_composite_op(
                        &mut self.raster,
                        area,
                        *mode,
                        *strength,
                        *color,
                        *corner,
                        *rotation,
                        frame_size,
                    ) {
                        ops.push(op);
                    }
                }
                Annotation::Eraser { area } => {
                    if let Some(mask) = self.raster.area_mask(area, frame_size) {
                        ops.push(CompositeOp::Restore(mask));
                    }
                }
                _ => {
                    let blend = if matches!(
                        ann,
                        Annotation::Highlighter {
                            blend: HighlighterBlend::Multiply,
                            ..
                        }
                    ) {
                        MaskBlend::Multiply
                    } else {
                        MaskBlend::Normal
                    };
                    for draw in cached_rasterize(
                        ann,
                        index,
                        &mut self.raster,
                        &mut self.raster_cache,
                        frame_size,
                    ) {
                        ops.push(CompositeOp::Mask(draw, blend));
                    }
                }
            }
        }
        if let Err(err) = self.renderer.rebuild(&ops) {
            log::error!("rebuild failed: {err}");
        }
    }

    pub(super) fn begin_text_edit(&mut self, index: Option<usize>) {
        self.pending_text_edit = None;
        self.draft = None;
        self.draft_start = None;
        self.selected = None;
        self.handle_marks.clear();
        let (origin, text, style, rotation, pointer, wrap, target) = match index {
            Some(index) => {
                if let Some(Annotation::Text {
                    origin,
                    text,
                    style,
                    rotation,
                    pointer,
                    wrap,
                }) = self.annotations.get(index).cloned()
                {
                    if index < self.annotations.len() {
                        self.push_history();
                        self.annotations.remove(index);
                    }
                    (origin, text, style, rotation, pointer, wrap, Some(index))
                } else {
                    return;
                }
            }
            None => (
                self.cursor,
                String::new(),
                self.ui.text_style(),
                0.0,
                None,
                self.ui.text_wrap,
                None,
            ),
        };
        self.text_editor = Some(TextEditor {
            target,
            origin,
            text,
            style,
            rotation,
            pointer,
            wrap,
            focus: true,
        });
        self.text_editor_rect = None;
    }

    pub(super) fn commit_text_editor(&mut self) {
        let Some(editor) = self.text_editor.take() else {
            return;
        };
        self.text_editor_rect = None;
        let text = editor.text.trim_end().to_string();
        if text.is_empty() {
            // Empty boxes disappear; a re-edited text is deleted.
            return;
        }
        let ann = Annotation::Text {
            origin: editor.origin,
            text,
            style: editor.style,
            rotation: editor.rotation,
            pointer: editor.pointer,
            wrap: editor.wrap,
        };
        let index = editor
            .target
            .unwrap_or(self.annotations.len())
            .min(self.annotations.len());
        if editor.target.is_none() {
            self.push_history();
        }
        self.annotations.insert(index, ann);
        self.selected = Some(index);
        self.rebuild_canvas();
        self.refresh_handle_marks();
    }

    pub(super) fn commit_prompt(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        self.prompt_rect = None;
        let Some(index) = prompt.target else {
            return;
        };
        if index >= self.annotations.len() {
            return;
        }
        self.push_history();
        match prompt.kind {
            panels::PromptKind::ArrowText => {
                if let Annotation::Arrow { text, .. } = &mut self.annotations[index] {
                    let trimmed = prompt.text.trim().to_string();
                    *text = (!trimmed.is_empty()).then(|| ArrowText {
                        text: trimmed,
                        follow: prompt.follow,
                        font_px: prompt.font_px.max(8.0),
                        bold: prompt.bold,
                        italic: prompt.italic,
                        color: None,
                        background: self.ui.text_background.then(|| self.ui.current_color()),
                    });
                }
            }
            panels::PromptKind::NumberLabel => {
                if let Annotation::Number { label, .. } = &mut self.annotations[index] {
                    let trimmed = prompt.text.trim().to_string();
                    *label = (!trimmed.is_empty()).then_some(NumberLabel { text: trimmed });
                }
            }
        }
        self.rebuild_canvas();
        self.refresh_handle_marks();
    }

    pub(super) fn rebuild_during_drag(&mut self) {
        let now = Instant::now();
        let due = self
            .last_drag_rebuild
            .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(33));
        if due {
            self.rebuild_canvas();
            self.last_drag_rebuild = Some(now);
        }
    }

    /// Update the GPU preview for the in-progress effect draft (throttled).
    pub(super) fn preview_draft_effect(&mut self) {
        if !matches!(self.draft, Some(Annotation::Effect { .. })) {
            return;
        }
        let now = Instant::now();
        if self
            .last_effect_preview
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(33))
        {
            return;
        }
        let frame_size = self.renderer.frame_size();
        let op = match self.draft.as_ref() {
            Some(Annotation::Effect {
                area,
                mode,
                strength,
                color,
                corner,
                rotation,
            }) => effect_composite_op(
                &mut self.raster,
                area,
                *mode,
                *strength,
                *color,
                *corner,
                *rotation,
                frame_size,
            ),
            _ => None,
        };
        self.last_effect_preview = Some(now);
        self.renderer.preview_effect(op.as_ref());
    }

    /// Update the GPU preview for an effect being moved/resized or styled.
    pub(super) fn preview_effect_annotation(&mut self, index: usize, force: bool) {
        let now = Instant::now();
        if !force
            && self
                .last_effect_preview
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(33))
        {
            return;
        }
        let frame_size = self.renderer.frame_size();
        let op = match self.annotations.get(index) {
            Some(Annotation::Effect {
                area,
                mode,
                strength,
                color,
                corner,
                rotation,
            }) => effect_composite_op(
                &mut self.raster,
                area,
                *mode,
                *strength,
                *color,
                *corner,
                *rotation,
                frame_size,
            ),
            _ => None,
        };
        self.last_effect_preview = Some(now);
        self.renderer.preview_effect(op.as_ref());
    }
}

/// Rasterize one annotation, reusing the cached mask draws when its value is
/// unchanged. Masks share `Arc<[u8]>` data, so cache clones are cheap.
fn cached_rasterize(
    ann: &Annotation,
    index: usize,
    raster: &mut MaskRasterizer,
    cache: &mut Vec<Option<RasterCacheEntry>>,
    frame_size: (u32, u32),
) -> Vec<MaskDraw> {
    while cache.len() <= index {
        cache.push(None);
    }
    if let Some(entry) = cache[index].as_ref()
        && entry.annotation == *ann
    {
        return entry.draws.clone();
    }
    let draws = raster.rasterize(ann, frame_size);
    cache[index] = Some(RasterCacheEntry {
        annotation: ann.clone(),
        draws: draws.clone(),
    });
    draws
}

/// Build the single composite op for an Effect annotation. Shared by normal
/// canvas rebuilds and the topmost realtime preview so both produce identical
/// pixels.
#[expect(
    clippy::too_many_arguments,
    reason = "effect fields expressed directly"
)]
fn effect_composite_op(
    raster: &mut MaskRasterizer,
    area: &EffectArea,
    mode: MosaicMode,
    strength: f32,
    color: LinearRgba,
    corner: f32,
    rotation: f32,
    frame_size: (u32, u32),
) -> Option<CompositeOp> {
    let mask = match area {
        EffectArea::Rect(rect) if corner > 0.0 || rotation != 0.0 => {
            raster.rotated_rect_mask(*rect, corner, rotation, frame_size)
        }
        EffectArea::Rect(_) => None,
        EffectArea::Brush { .. } => raster.area_mask(area, frame_size),
    };
    match mode {
        MosaicMode::Mosaic => match (mask, area) {
            (Some(mask), _) => Some(CompositeOp::MaskedMosaic {
                mask,
                block: strength.max(1.0) as u32,
            }),
            (None, EffectArea::Rect(rect)) => Some(CompositeOp::Mosaic {
                rect: rect.to_rect_i(),
                block: strength.max(1.0) as u32,
            }),
            _ => None,
        },
        MosaicMode::Blur => match (mask, area) {
            (Some(mask), _) => Some(CompositeOp::MaskedBlur {
                mask,
                radius: strength,
            }),
            (None, EffectArea::Rect(rect)) => Some(CompositeOp::Blur {
                rect: rect.to_rect_i(),
                radius: strength,
            }),
            _ => None,
        },
        MosaicMode::Solid => mask.map(|mask| {
            CompositeOp::Mask(iris_core::mask::MaskDraw { mask, color }, MaskBlend::Normal)
        }),
    }
}

pub(super) fn annotation_matches_tool(ann: &Annotation, tool: Tool) -> bool {
    match tool.family() {
        ToolFamily::Select => true,
        ToolFamily::Geometry => matches!(ann, Annotation::Geometry { .. }),
        ToolFamily::Spotlight => matches!(ann, Annotation::Spotlight { .. }),
        ToolFamily::Arrow => matches!(ann, Annotation::Arrow { .. }),
        ToolFamily::Polyline => matches!(ann, Annotation::Polyline { .. }),
        ToolFamily::Pen => matches!(ann, Annotation::Pen { .. }),
        ToolFamily::Highlighter => matches!(ann, Annotation::Highlighter { .. }),
        ToolFamily::Text => matches!(ann, Annotation::Text { .. }),
        ToolFamily::Number => matches!(ann, Annotation::Number { .. }),
        ToolFamily::Effect => matches!(ann, Annotation::Effect { .. }),
        ToolFamily::Eraser => matches!(ann, Annotation::Eraser { .. }),
        ToolFamily::Ocr => false,
    }
}

pub(super) fn annotation_editable(_ann: &Annotation) -> bool {
    // Pen/brush strokes have no resize handles, but they can still be
    // selected (bounds outline), moved and deleted once committed.
    true
}
