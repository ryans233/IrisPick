//! Selection and drag editing of committed annotations (handles, move, resize).

use super::annotations::{annotation_editable, annotation_matches_tool, snap_angle};
use super::*;

impl OverlaySession {
    pub(super) fn begin_drag_preview(&mut self, index: usize) {
        self.last_drag_rebuild = None;
        self.last_effect_preview = None;
        if matches!(
            self.annotations.get(index),
            Some(Annotation::Effect {
                area: EffectArea::Rect(_),
                ..
            })
        ) {
            // Keep the real effect visible: drag updates go through the GPU
            // preview pass instead of rebuilding the whole annotation stack.
            self.editing_effect = Some(index);
        }
    }

    pub(super) fn annotation_at(&self, p: PointF) -> Option<usize> {
        let tolerance = 6.0 * self.scale();
        let tool = self.ui.tool;
        for (index, ann) in self.annotations.iter().enumerate().rev() {
            if !annotation_matches_tool(ann, tool) {
                continue;
            }
            if !annotation_editable(ann) {
                continue;
            }
            if ann.hit(p, tolerance) {
                return Some(index);
            }
        }
        None
    }

    pub(super) fn handle_at(&self, p: PointF) -> Option<Handle> {
        let index = self.selected?;
        let ann = self.annotations.get(index)?;
        let hit = (HANDLE_HIT_PT - 2.0) * self.scale();
        let hit = hit.max(8.0);
        let mut best: Option<(Handle, f32)> = None;
        for (handle, pos, _) in self.handle_points(ann) {
            let dist = (p.x - pos.x).powi(2) + (p.y - pos.y).powi(2);
            if dist <= hit * hit && best.is_none_or(|(_, best)| dist < best) {
                best = Some((handle, dist));
            }
        }
        best.map(|(handle, _)| handle)
    }

    fn handle_points(&self, ann: &Annotation) -> Vec<(Handle, PointF, bool)> {
        let scale = self.scale();
        let mut out = Vec::new();
        match ann {
            Annotation::Arrow {
                from,
                to,
                curve,
                stroke,
                ..
            } => {
                out.push((Handle::ArrowFrom, *from, false));
                out.push((Handle::ArrowTo, *to, false));
                out.push((Handle::ArrowCurve, arrow_midpoint(*from, *to, *curve), true));
                let _ = stroke;
            }
            Annotation::Polyline { points, stroke, .. } => {
                for (i, p) in points.iter().enumerate() {
                    out.push((Handle::Point(i), *p, false));
                }
                let _ = stroke;
            }
            Annotation::Highlighter {
                mode: HighlighterMode::Line,
                points,
                ..
            } => {
                if let (Some(a), Some(b)) = (points.first(), points.last()) {
                    out.push((Handle::Point(0), *a, false));
                    out.push((Handle::Point(points.len().saturating_sub(1)), *b, false));
                }
            }
            Annotation::Text {
                rotation, pointer, ..
            } => {
                let rect = ann.rect().unwrap_or_else(|| ann.bounds());
                let center = rect_center(rect);
                push_rect_handles(&mut out, rect, *rotation, center);
                out.push((
                    Handle::Rotate,
                    rotate_point(
                        PointF {
                            x: center.x,
                            y: rect.y - 26.0 * scale,
                        },
                        center,
                        *rotation,
                    ),
                    true,
                ));
                if let Some(p) = pointer {
                    out.push((Handle::Pointer, *p, true));
                }
            }
            Annotation::Number { center, arrow, .. } => {
                if let Some(arrow) = arrow {
                    out.push((Handle::NumberArrow, *arrow, false));
                }
                let _ = center;
            }
            Annotation::Geometry {
                rect,
                shape,
                rotation,
                start_deg,
                sweep_deg,
                inner,
                ..
            } => {
                let center = rect_center(*rect);
                push_rect_handles(&mut out, *rect, *rotation, center);
                out.push((
                    Handle::Rotate,
                    rotate_point(
                        PointF {
                            x: center.x,
                            y: rect.y - 26.0 * scale,
                        },
                        center,
                        *rotation,
                    ),
                    true,
                ));
                if *shape == GeometryShape::Rect {
                    out.push((
                        Handle::CornerRadius,
                        rotate_point(
                            PointF {
                                x: rect.x + 12.0 * scale,
                                y: rect.y + 12.0 * scale,
                            },
                            center,
                            *rotation,
                        ),
                        true,
                    ));
                } else {
                    let rx = rect.w * 0.5;
                    let ry = rect.h * 0.5;
                    let start = start_deg.to_radians();
                    let end = (start_deg + sweep_deg).to_radians();
                    let point = |angle: f32, radius: f32| PointF {
                        x: center.x + rx * radius * angle.cos(),
                        y: center.y + ry * radius * angle.sin(),
                    };
                    out.push((
                        Handle::EllipseStart,
                        rotate_point(point(start, 1.0), center, *rotation),
                        true,
                    ));
                    out.push((
                        Handle::EllipseSweep,
                        rotate_point(point(end, 1.0), center, *rotation),
                        true,
                    ));
                    out.push((
                        Handle::EllipseInner,
                        rotate_point(point(start, inner.clamp(0.01, 0.95)), center, *rotation),
                        true,
                    ));
                }
            }
            Annotation::Spotlight { rect, corner, .. } => {
                push_rect_handles(&mut out, *rect, 0.0, rect_center(*rect));
                if *corner > 0.0 {
                    out.push((
                        Handle::CornerRadius,
                        PointF {
                            x: rect.x + 10.0 * scale,
                            y: rect.y + 10.0 * scale,
                        },
                        true,
                    ));
                }
            }
            Annotation::Effect {
                area: EffectArea::Rect(rect),
                corner,
                rotation,
                ..
            } => {
                let center = rect_center(*rect);
                push_rect_handles(&mut out, *rect, *rotation, center);
                out.push((
                    Handle::Rotate,
                    rotate_point(
                        PointF {
                            x: center.x,
                            y: rect.y - 26.0 * scale,
                        },
                        center,
                        *rotation,
                    ),
                    true,
                ));
                if *corner > 0.0 {
                    out.push((
                        Handle::CornerRadius,
                        rotate_point(
                            PointF {
                                x: rect.x + 10.0 * scale,
                                y: rect.y + 10.0 * scale,
                            },
                            center,
                            *rotation,
                        ),
                        true,
                    ));
                }
            }
            Annotation::Eraser {
                area: EffectArea::Rect(rect),
            } => {
                push_rect_handles(&mut out, *rect, 0.0, rect_center(*rect));
            }
            Annotation::Highlighter {
                mode: HighlighterMode::Rect,
                points,
                ..
            } => {
                let rect = points_bounds(points);
                push_rect_handles(&mut out, rect, 0.0, rect_center(rect));
            }
            _ => {}
        }
        out
    }

    pub(super) fn refresh_handle_marks(&mut self) {
        self.handle_marks.clear();
        let Some(index) = self.selected else {
            self.hot_handle = None;
            return;
        };
        let Some(ann) = self.annotations.get(index) else {
            self.selected = None;
            self.hot_handle = None;
            return;
        };
        if self.drag.is_none() {
            self.hot_handle = self.handle_at(self.cursor);
        }
        for (handle, pos, circle) in self.handle_points(ann) {
            self.handle_marks.push(HandleMark {
                pos,
                circle,
                active: self.hot_handle == Some(handle),
            });
        }
    }

    pub(super) fn update_drag(&mut self, drag: DragState) {
        let cursor = self.cursor;
        let bounds = self.frame_bounds();
        match drag {
            DragState::Move {
                start,
                original,
                mut dirty,
            } => {
                let mut dx = cursor.x - start.x;
                let mut dy = cursor.y - start.y;
                if self.modifiers.shift_key() {
                    if dx.abs() > dy.abs() {
                        dy = 0.0;
                    } else {
                        dx = 0.0;
                    }
                }
                let index = self.selected;
                let Some(index) = index else {
                    self.drag = None;
                    return;
                };
                let threshold = 3.0 * self.scale();
                if dx.abs() + dy.abs() > threshold && !dirty {
                    self.push_history();
                    dirty = true;
                }
                if dirty {
                    self.pending_text_edit = None;
                    let mut next = original.clone();
                    next.translate(dx, dy, bounds);
                    self.annotations[index] = next;
                    if self.editing_effect.is_some() {
                        self.preview_effect_annotation(index, false);
                    } else {
                        self.rebuild_during_drag();
                    }
                    self.refresh_handle_marks();
                }
                self.drag = Some(DragState::Move {
                    start,
                    original,
                    dirty,
                });
            }
            DragState::Handle {
                handle,
                start,
                original,
                mut dirty,
            } => {
                let Some(index) = self.selected else {
                    self.drag = None;
                    return;
                };
                if !dirty {
                    self.push_history();
                    dirty = true;
                }
                let mut next = original.clone();
                self.apply_handle(&mut next, handle, start, cursor);
                self.annotations[index] = next;
                self.drag = Some(DragState::Handle {
                    handle,
                    start,
                    original,
                    dirty,
                });
                if self.editing_effect.is_some() {
                    self.preview_effect_annotation(index, false);
                } else {
                    self.rebuild_during_drag();
                }
                self.refresh_handle_marks();
            }
        }
    }

    fn apply_handle(&self, ann: &mut Annotation, handle: Handle, start: PointF, cursor: PointF) {
        let shift = self.modifiers.shift_key();
        match handle {
            Handle::Move => {}
            Handle::ArrowFrom => {
                if let Annotation::Arrow { from, to, .. } = ann {
                    *from = if shift {
                        self.snap_angle(*to, cursor)
                    } else {
                        cursor
                    };
                }
            }
            Handle::ArrowTo => {
                if let Annotation::Arrow { from, to, .. } = ann {
                    *to = if shift {
                        self.snap_angle(*from, cursor)
                    } else {
                        cursor
                    };
                }
            }
            Handle::ArrowCurve => {
                if let Annotation::Arrow {
                    from, to, curve, ..
                } = ann
                {
                    let mid = PointF {
                        x: (from.x + to.x) * 0.5,
                        y: (from.y + to.y) * 0.5,
                    };
                    let dx = to.x - from.x;
                    let dy = to.y - from.y;
                    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
                    *curve = (cursor.x - mid.x) * (-dy / len) + (cursor.y - mid.y) * (dx / len);
                }
            }
            Handle::Point(i) => match ann {
                Annotation::Polyline { points, .. } => {
                    let anchor = if i > 0 {
                        points.get(i - 1).copied()
                    } else {
                        points.get(1).copied()
                    };
                    if let Some(p) = points.get_mut(i) {
                        *p = if shift {
                            anchor
                                .map(|a| snap_angle(shift, a, cursor))
                                .unwrap_or(cursor)
                        } else {
                            cursor
                        };
                    }
                }
                Annotation::Highlighter { points, .. } => {
                    if let Some(p) = points.get_mut(i) {
                        *p = cursor;
                    }
                }
                _ => {}
            },
            Handle::Pointer => {
                if let Annotation::Text {
                    origin,
                    text,
                    style,
                    pointer,
                    ..
                } = ann
                {
                    let (w, h) = iris_core::annotation::rough_text_size(text, style.font_px);
                    let inside = RectF::new(origin.x, origin.y, w, h).contains_point(cursor);
                    *pointer = (!inside).then_some(cursor);
                }
            }
            Handle::NumberArrow => {
                if let Annotation::Number { arrow, .. } = ann {
                    *arrow = Some(cursor);
                }
            }
            Handle::CornerRadius => {
                let delta = cursor.y - start.y;
                match ann {
                    Annotation::Geometry { corner, .. } => {
                        *corner = (*corner + delta).clamp(0.0, 200.0);
                    }
                    Annotation::Spotlight { corner, .. } => {
                        *corner = (*corner + delta).clamp(0.0, 200.0);
                    }
                    Annotation::Effect { corner, .. } => {
                        *corner = (*corner + delta).clamp(0.0, 200.0);
                    }
                    _ => {}
                }
            }
            Handle::EllipseStart => {
                let rotation = ann.rotation();
                if let Annotation::Geometry {
                    rect,
                    start_deg,
                    sweep_deg,
                    ..
                } = ann
                {
                    let center = rect_center(*rect);
                    let local = unrotate_point(cursor, center, rotation);
                    let angle = (local.y - center.y).atan2(local.x - center.x).to_degrees();
                    let end = *start_deg + *sweep_deg;
                    *start_deg = angle;
                    *sweep_deg = end - angle;
                }
            }
            Handle::EllipseSweep => {
                let rotation = ann.rotation();
                if let Annotation::Geometry {
                    rect,
                    start_deg,
                    sweep_deg,
                    ..
                } = ann
                {
                    let center = rect_center(*rect);
                    let local = unrotate_point(cursor, center, rotation);
                    let angle = (local.y - center.y).atan2(local.x - center.x).to_degrees();
                    *sweep_deg = angle - *start_deg;
                }
            }
            Handle::EllipseInner => {
                let rotation = ann.rotation();
                if let Annotation::Geometry { rect, inner, .. } = ann {
                    let center = rect_center(*rect);
                    let local = unrotate_point(cursor, center, rotation);
                    let dx = (local.x - center.x) / (rect.w * 0.5).max(1.0);
                    let dy = (local.y - center.y) / (rect.h * 0.5).max(1.0);
                    *inner = (dx * dx + dy * dy).sqrt().clamp(0.0, 0.95);
                }
            }
            Handle::Rotate => {
                if let Some(rect) = ann.rect() {
                    let center = rect_center(rect);
                    let current = (cursor.y - center.y).atan2(cursor.x - center.x);
                    let original = (start.y - center.y).atan2(start.x - center.x);
                    let mut angle = current - original + ann.rotation();
                    if shift {
                        let step = std::f32::consts::PI / 12.0;
                        angle = (angle / step).round() * step;
                    }
                    ann.set_rotation(angle);
                }
            }
            Handle::Corner(_) | Handle::Edge(_) => {
                let Some(rect) = ann.rect() else {
                    return;
                };
                let center = rect_center(rect);
                let local = unrotate_point(cursor, center, ann.rotation());
                let new_rect = resize_rect(rect, handle, local, shift);
                ann.set_rect(new_rect);
            }
        }
    }
}

fn push_rect_handles(
    out: &mut Vec<(Handle, PointF, bool)>,
    rect: RectF,
    rotation: f32,
    center: PointF,
) {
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
    for (i, p) in corners.into_iter().enumerate() {
        out.push((
            Handle::Corner(i as u8),
            rotate_point(p, center, rotation),
            false,
        ));
    }
    let mid_x = rect.x + rect.w * 0.5;
    let mid_y = rect.y + rect.h * 0.5;
    let edges = [
        PointF {
            x: mid_x,
            y: rect.y,
        },
        PointF {
            x: rect.right(),
            y: mid_y,
        },
        PointF {
            x: mid_x,
            y: rect.bottom(),
        },
        PointF {
            x: rect.x,
            y: mid_y,
        },
    ];
    for (i, p) in edges.into_iter().enumerate() {
        out.push((
            Handle::Edge(i as u8),
            rotate_point(p, center, rotation),
            false,
        ));
    }
}

pub(super) fn resize_rect(rect: RectF, handle: Handle, cursor: PointF, shift: bool) -> RectF {
    let min = 1.0;
    let (mut x0, mut y0, mut x1, mut y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    let idx = match handle {
        Handle::Corner(i) => Some(i),
        Handle::Edge(i) => Some(100 + i),
        _ => None,
    };
    match idx {
        Some(0) => {
            x0 = cursor.x.min(x1 - min);
            y0 = cursor.y.min(y1 - min);
        }
        Some(1) => {
            x1 = cursor.x.max(x0 + min);
            y0 = cursor.y.min(y1 - min);
        }
        Some(2) => {
            x1 = cursor.x.max(x0 + min);
            y1 = cursor.y.max(y0 + min);
        }
        Some(3) => {
            x0 = cursor.x.min(x1 - min);
            y1 = cursor.y.max(y0 + min);
        }
        Some(100) => y0 = cursor.y.min(y1 - min),
        Some(101) => x1 = cursor.x.max(x0 + min),
        Some(102) => y1 = cursor.y.max(y0 + min),
        Some(103) => x0 = cursor.x.min(x1 - min),
        _ => {}
    }
    let mut out = RectF::new(x0, y0, x1 - x0, y1 - y0);
    if shift && matches!(handle, Handle::Corner(_)) {
        let aspect = if rect.h > 0.0 { rect.w / rect.h } else { 1.0 };
        let h = out.h.max(1.0);
        let w = h * aspect;
        match handle {
            Handle::Corner(0) => {
                out.x = x1 - w;
                out.w = w;
            }
            Handle::Corner(1) => {
                out.w = w;
            }
            Handle::Corner(2) => {
                out.w = w;
            }
            Handle::Corner(3) => {
                out.x = x1 - w;
                out.w = w;
            }
            _ => {}
        }
    }
    out
}
