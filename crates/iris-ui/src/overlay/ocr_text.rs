//! Interactive text layer drawn over recognized OCR lines.
//!
//! Each OCR line gets an outline box on the screenshot. Dragging inside those
//! boxes selects character ranges in reading order; the selection can be
//! copied with a right click. Coordinates in `OcrDocument` are crop pixels;
//! `offset` is the physical frame position of that crop.

use egui::{Color32, Pos2, Stroke, StrokeKind};
use iris_core::geometry::{PointF, RectF};
use iris_element::PointI;
use iris_ocr::{OcrDocument, OcrLine, Point, Quad};

fn box_color() -> Color32 {
    Color32::from_rgba_unmultiplied(0x3B, 0x82, 0xF6, 235)
}

fn selected_fill_color() -> Color32 {
    Color32::from_rgba_unmultiplied(0x2F, 0x8B, 0xFF, 170)
}

fn selected_stroke_color() -> Color32 {
    Color32::from_rgba_unmultiplied(0xE6, 0xF3, 0xFF, 235)
}

fn selected_box_color() -> Color32 {
    Color32::from_rgb(0x9C, 0xD2, 0xFF)
}

/// One selectable atom: a recognized character, or the whole line when the
/// document has no character quads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OcrTextPos {
    pub line: usize,
    pub atom: usize,
}

/// Anchor/focus selection over the OCR text layer.
#[derive(Clone, Debug, Default)]
pub(super) struct OcrTextSelection {
    anchor: Option<OcrTextPos>,
    focus: Option<OcrTextPos>,
    dragging: bool,
    /// A press was consumed by the text layer and its release must not start
    /// another screenshot interaction.
    pressed: bool,
}

impl OcrTextSelection {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn begin(&mut self, pos: OcrTextPos) {
        self.anchor = Some(pos);
        self.focus = Some(pos);
        self.dragging = true;
        self.pressed = true;
    }

    pub(super) fn update(&mut self, pos: OcrTextPos) {
        if self.dragging {
            self.focus = Some(pos);
        }
    }

    /// End a text-layer press/drag; returns `true` when this release was
    /// consumed by the OCR text layer.
    pub(super) fn finish_drag(&mut self) -> bool {
        let was_pressed = self.pressed;
        self.dragging = false;
        self.pressed = false;
        was_pressed
    }

    pub(super) fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub(super) fn is_active(&self) -> bool {
        self.anchor.is_some() && self.focus.is_some()
    }

    /// Select every selectable atom in the document.
    pub(super) fn select_all(&mut self, doc: &OcrDocument) -> bool {
        let mut first = None;
        let mut last = None;
        for (line_idx, line) in doc.lines.iter().enumerate() {
            let count = atom_count(line);
            if count == 0 {
                continue;
            }
            if first.is_none() {
                first = Some(OcrTextPos {
                    line: line_idx,
                    atom: 0,
                });
            }
            last = Some(OcrTextPos {
                line: line_idx,
                atom: count - 1,
            });
        }
        let (Some(start), Some(end)) = (first, last) else {
            return false;
        };
        self.anchor = Some(start);
        self.focus = Some(end);
        self.dragging = false;
        self.pressed = false;
        true
    }

    /// Select the non-whitespace run around `pos` (double-click). Fallback
    /// lines with no character quads select their single whole-line atom.
    pub(super) fn select_word(&mut self, doc: &OcrDocument, pos: OcrTextPos) -> bool {
        let Some((start, end)) = word_range(doc, pos) else {
            return false;
        };
        self.select_range(start, end);
        true
    }

    /// Select every atom on the line containing `pos` (triple-click).
    pub(super) fn select_line(&mut self, doc: &OcrDocument, pos: OcrTextPos) -> bool {
        let Some(line) = doc.lines.get(pos.line) else {
            return false;
        };
        let count = atom_count(line);
        if count == 0 {
            return false;
        }
        self.select_range(
            OcrTextPos {
                line: pos.line,
                atom: 0,
            },
            OcrTextPos {
                line: pos.line,
                atom: count - 1,
            },
        );
        true
    }

    fn select_range(&mut self, start: OcrTextPos, end: OcrTextPos) {
        self.anchor = Some(start);
        self.focus = Some(end);
        self.dragging = false;
        self.pressed = true;
    }

    fn ordered(&self) -> Option<(OcrTextPos, OcrTextPos)> {
        let anchor = self.anchor?;
        let focus = self.focus?;
        let anchor_key = (anchor.line, anchor.atom);
        let focus_key = (focus.line, focus.atom);
        Some(if anchor_key <= focus_key {
            (anchor, focus)
        } else {
            (focus, anchor)
        })
    }
}

fn atom_count(line: &OcrLine) -> usize {
    if !line.chars.is_empty() {
        line.chars.len()
    } else if !line.text.is_empty() {
        1
    } else {
        0
    }
}

fn atom_is_space(doc: &OcrDocument, pos: OcrTextPos) -> bool {
    doc.lines
        .get(pos.line)
        .and_then(|line| line.chars.get(pos.atom))
        .is_some_and(|ch| ch.ch.is_whitespace())
}

fn word_range(doc: &OcrDocument, pos: OcrTextPos) -> Option<(OcrTextPos, OcrTextPos)> {
    let line = doc.lines.get(pos.line)?;
    let count = atom_count(line);
    if pos.atom >= count {
        return None;
    }
    if line.chars.is_empty() || count == 1 {
        return Some((pos, pos));
    }
    let space = atom_is_space(doc, pos);
    let mut start = pos.atom;
    while start > 0 {
        let prev = OcrTextPos {
            line: pos.line,
            atom: start - 1,
        };
        if atom_is_space(doc, prev) != space {
            break;
        }
        start -= 1;
    }
    let mut end = pos.atom;
    while end + 1 < count {
        let next = OcrTextPos {
            line: pos.line,
            atom: end + 1,
        };
        if atom_is_space(doc, next) != space {
            break;
        }
        end += 1;
    }
    Some((
        OcrTextPos {
            line: pos.line,
            atom: start,
        },
        OcrTextPos {
            line: pos.line,
            atom: end,
        },
    ))
}

fn atom_quad(line: &OcrLine, atom: usize) -> Option<Quad> {
    if line.chars.is_empty() {
        (atom == 0 && !line.text.is_empty()).then_some(line.quad)
    } else {
        line.chars.get(atom).map(|ch| ch.quad)
    }
}

fn quad_bounds(quad: &Quad) -> RectF {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in quad {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    RectF::new(
        min_x,
        min_y,
        (max_x - min_x).max(0.0),
        (max_y - min_y).max(0.0),
    )
}

fn rect_distance_sq(rect: RectF, p: PointF) -> f32 {
    let dx = if p.x < rect.x {
        rect.x - p.x
    } else if p.x > rect.right() {
        p.x - rect.right()
    } else {
        0.0
    };
    let dy = if p.y < rect.y {
        rect.y - p.y
    } else if p.y > rect.bottom() {
        p.y - rect.bottom()
    } else {
        0.0
    };
    dx * dx + dy * dy
}

fn center_distance_sq(rect: RectF, p: PointF) -> f32 {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    (p.x - cx).powi(2) + (p.y - cy).powi(2)
}

fn doc_point(offset: PointI, cursor: PointF) -> PointF {
    PointF {
        x: cursor.x - offset.x as f32,
        y: cursor.y - offset.y as f32,
    }
}

fn nearest_atom_in_line(doc: &OcrDocument, line_idx: usize, point: PointF) -> Option<OcrTextPos> {
    let line = doc.lines.get(line_idx)?;
    let count = atom_count(line);
    let mut best: Option<((f32, f32), usize)> = None;
    for atom in 0..count {
        let Some(quad) = atom_quad(line, atom) else {
            continue;
        };
        let bounds = quad_bounds(&quad);
        let score = (
            rect_distance_sq(bounds, point),
            center_distance_sq(bounds, point),
        );
        if best.is_none_or(|(best_score, _)| score < best_score) {
            best = Some((score, atom));
        }
    }
    best.map(|(_, atom)| OcrTextPos {
        line: line_idx,
        atom,
    })
}

/// Character atom on the OCR line under the press point. Returns `None`
/// outside all line boxes so normal selection/annotation input keeps working.
pub(super) fn hit_line(doc: &OcrDocument, offset: PointI, cursor: PointF) -> Option<OcrTextPos> {
    let point = doc_point(offset, cursor);
    let mut hit_line: Option<(usize, RectF)> = None;
    for (line_idx, line) in doc.lines.iter().enumerate() {
        if atom_count(line) == 0 {
            continue;
        }
        let bounds = quad_bounds(&line.quad);
        if rect_distance_sq(bounds, point) > 0.0 {
            continue;
        }
        let area = bounds.w * bounds.h;
        if hit_line.is_none_or(|(_, best)| area < best.w * best.h) {
            hit_line = Some((line_idx, bounds));
        }
    }
    let (line_idx, _) = hit_line?;
    nearest_atom_in_line(doc, line_idx, point)
}

/// Nearest atom in reading order to a drag cursor, even between lines.
pub(super) fn nearest_atom(
    doc: &OcrDocument,
    offset: PointI,
    cursor: PointF,
) -> Option<OcrTextPos> {
    let point = doc_point(offset, cursor);
    let mut best: Option<((f32, f32), OcrTextPos)> = None;
    for (line_idx, line) in doc.lines.iter().enumerate() {
        for atom in 0..atom_count(line) {
            let Some(quad) = atom_quad(line, atom) else {
                continue;
            };
            let bounds = quad_bounds(&quad);
            let score = (
                rect_distance_sq(bounds, point),
                center_distance_sq(bounds, point),
            );
            if best.is_none_or(|(best_score, _)| score < best_score) {
                best = Some((
                    score,
                    OcrTextPos {
                        line: line_idx,
                        atom,
                    },
                ));
            }
        }
    }
    best.map(|(_, pos)| pos)
}

/// Selected text in reading order; partial lines are concatenated by character
/// and separate selected lines are joined with `\n`.
pub(super) fn selected_text(doc: &OcrDocument, selection: &OcrTextSelection) -> String {
    let Some((start, end)) = selection.ordered() else {
        return String::new();
    };
    if doc.lines.is_empty() {
        return String::new();
    }
    let last_line = doc.lines.len() - 1;
    let first_line = start.line.min(last_line);
    let end_line = end.line.min(last_line);
    let mut out = String::new();
    for (line_idx, line) in doc
        .lines
        .iter()
        .enumerate()
        .take(end_line + 1)
        .skip(first_line)
    {
        let count = atom_count(line);
        if count == 0 {
            continue;
        }
        let from = if line_idx == start.line {
            start.atom.min(count - 1)
        } else {
            0
        };
        let to = if line_idx == end.line {
            end.atom.min(count - 1)
        } else {
            count - 1
        };
        if from > to {
            continue;
        }
        let part = if line.chars.is_empty() {
            line.text.clone()
        } else {
            line.chars[from..=to].iter().map(|ch| ch.ch).collect()
        };
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&part);
    }
    out
}

fn selected_atom_range(
    doc: &OcrDocument,
    selection: &OcrTextSelection,
    line_idx: usize,
) -> Option<(usize, usize)> {
    let (start, end) = selection.ordered()?;
    if line_idx < start.line || line_idx > end.line {
        return None;
    }
    let line = doc.lines.get(line_idx)?;
    let count = atom_count(line);
    if count == 0 {
        return None;
    }
    let from = if line_idx == start.line {
        start.atom.min(count - 1)
    } else {
        0
    };
    let to = if line_idx == end.line {
        end.atom.min(count - 1)
    } else {
        count - 1
    };
    (from <= to).then_some((from, to))
}

/// Draw line boxes and the highlighted selection on the preview layer.
pub(super) fn paint(
    ctx: &egui::Context,
    doc: &OcrDocument,
    offset: PointI,
    selection: &OcrTextSelection,
    scale: f32,
) {
    let scale = scale.max(0.1);
    let painter = ctx.layer_painter(super::panels::preview_layer());
    let to_pos = |p: Point| -> Pos2 {
        Pos2::new(
            (offset.x as f32 + p.x) / scale,
            (offset.y as f32 + p.y) / scale,
        )
    };
    let to_rect = |b: RectF| -> egui::Rect {
        egui::Rect::from_min_max(
            Pos2::new(
                (offset.x as f32 + b.x) / scale,
                (offset.y as f32 + b.y) / scale,
            ),
            Pos2::new(
                (offset.x as f32 + b.right()) / scale,
                (offset.y as f32 + b.bottom()) / scale,
            ),
        )
    };

    // One continuous highlight block per selected line span; translucent
    // per-character quads looked faint and left gaps on screenshots.
    for line_idx in 0..doc.lines.len() {
        let Some((from, to)) = selected_atom_range(doc, selection, line_idx) else {
            continue;
        };
        let line = &doc.lines[line_idx];
        let mut bounds: Option<RectF> = None;
        for atom in from..=to {
            let Some(quad) = atom_quad(line, atom) else {
                continue;
            };
            let b = quad_bounds(&quad);
            bounds = Some(match bounds {
                Some(prev) => {
                    let x0 = prev.x.min(b.x);
                    let y0 = prev.y.min(b.y);
                    let x1 = prev.right().max(b.right());
                    let y1 = prev.bottom().max(b.bottom());
                    RectF::new(x0, y0, x1 - x0, y1 - y0)
                }
                None => b,
            });
        }
        let Some(bounds) = bounds else {
            continue;
        };
        let rect = to_rect(bounds);
        painter.rect_filled(rect, 2.0, selected_fill_color());
        painter.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0, selected_stroke_color()),
            StrokeKind::Middle,
        );
    }

    for (line_idx, line) in doc.lines.iter().enumerate() {
        if atom_count(line) == 0 {
            continue;
        }
        let selected = selected_atom_range(doc, selection, line_idx).is_some();
        let points: Vec<Pos2> = line.quad.iter().map(|p| to_pos(*p)).collect();
        let (width, color) = if selected {
            (2.0, selected_box_color())
        } else {
            (1.0, box_color())
        };
        painter.add(egui::Shape::closed_line(points, Stroke::new(width, color)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iris_ocr::OcrChar;

    fn quad(x: f32, y: f32, w: f32, h: f32) -> Quad {
        [
            Point { x, y },
            Point { x: x + w, y },
            Point { x: x + w, y: y + h },
            Point { x, y: y + h },
        ]
    }

    fn char_at(ch: char, x: f32, y: f32, w: f32, h: f32) -> OcrChar {
        OcrChar {
            ch,
            quad: quad(x, y, w, h),
            confidence: 0.99,
        }
    }

    fn doc() -> OcrDocument {
        OcrDocument {
            width: 100,
            height: 100,
            lines: vec![
                OcrLine {
                    text: "AB".into(),
                    quad: quad(0.0, 0.0, 20.0, 10.0),
                    confidence: 0.99,
                    chars: vec![
                        char_at('A', 0.0, 0.0, 10.0, 10.0),
                        char_at('B', 10.0, 0.0, 10.0, 10.0),
                    ],
                },
                OcrLine {
                    text: "CD".into(),
                    quad: quad(0.0, 20.0, 20.0, 10.0),
                    confidence: 0.99,
                    chars: vec![
                        char_at('C', 0.0, 20.0, 10.0, 10.0),
                        char_at('D', 10.0, 20.0, 10.0, 10.0),
                    ],
                },
            ],
        }
    }

    #[test]
    fn hit_line_maps_offset_into_char_atoms() {
        let doc = doc();
        let offset = PointI { x: 100, y: 50 };
        let at = |x, y| PointF { x, y };
        assert_eq!(
            hit_line(&doc, offset, at(105.0, 55.0)),
            Some(OcrTextPos { line: 0, atom: 0 })
        );
        assert_eq!(
            hit_line(&doc, offset, at(115.0, 55.0)),
            Some(OcrTextPos { line: 0, atom: 1 })
        );
        assert_eq!(
            hit_line(&doc, offset, at(105.0, 75.0)),
            Some(OcrTextPos { line: 1, atom: 0 })
        );
        assert_eq!(hit_line(&doc, offset, at(90.0, 55.0)), None);
    }

    #[test]
    fn drag_selection_copies_partial_and_multiline_text() {
        let doc = doc();
        let mut selection = OcrTextSelection::default();
        selection.begin(OcrTextPos { line: 0, atom: 1 });
        selection.update(OcrTextPos { line: 1, atom: 1 });
        assert_eq!(selected_text(&doc, &selection), "B\nCD");
        assert!(selection.finish_drag());

        selection.begin(OcrTextPos { line: 1, atom: 1 });
        selection.update(OcrTextPos { line: 0, atom: 0 });
        assert_eq!(selected_text(&doc, &selection), "AB\nCD");

        selection.begin(OcrTextPos { line: 0, atom: 1 });
        selection.update(OcrTextPos { line: 0, atom: 1 });
        assert_eq!(selected_text(&doc, &selection), "B");
    }

    #[test]
    fn nearest_atom_snaps_across_line_gaps() {
        let doc = doc();
        let offset = PointI { x: 0, y: 0 };
        // Between the two lines, close to the first character column.
        assert_eq!(
            nearest_atom(&doc, offset, PointF { x: 2.0, y: 15.0 }),
            Some(OcrTextPos { line: 0, atom: 0 })
        );
    }

    #[test]
    fn word_and_line_selection_follow_click_count() {
        let text = "hi there";
        let doc = OcrDocument {
            width: 100,
            height: 20,
            lines: vec![OcrLine {
                text: text.into(),
                quad: quad(0.0, 0.0, 80.0, 10.0),
                confidence: 0.99,
                chars: text
                    .chars()
                    .enumerate()
                    .map(|(i, ch)| char_at(ch, i as f32 * 10.0, 0.0, 10.0, 10.0))
                    .collect(),
            }],
        };
        let mut selection = OcrTextSelection::default();
        // 'h' in "there".
        assert!(selection.select_word(&doc, OcrTextPos { line: 0, atom: 4 }));
        assert_eq!(selected_text(&doc, &selection), "there");
        assert!(selection.finish_drag());
        assert!(!selection.is_dragging());

        assert!(selection.select_word(&doc, OcrTextPos { line: 0, atom: 1 }));
        assert_eq!(selected_text(&doc, &selection), "hi");
        assert!(selection.finish_drag());

        assert!(selection.select_line(&doc, OcrTextPos { line: 0, atom: 1 }));
        assert_eq!(selected_text(&doc, &selection), "hi there");
        assert!(selection.finish_drag());
    }

    #[test]
    fn select_all_covers_every_line() {
        let doc = doc();
        let mut selection = OcrTextSelection::default();
        assert!(selection.select_all(&doc));
        assert_eq!(selected_text(&doc, &selection), "AB\nCD");
        assert!(!selection.is_dragging());
    }

    #[test]
    fn line_without_char_quads_selects_whole_line_text() {
        let doc = OcrDocument {
            width: 100,
            height: 100,
            lines: vec![OcrLine {
                text: "fallback".into(),
                quad: quad(5.0, 5.0, 40.0, 12.0),
                confidence: 0.9,
                chars: Vec::new(),
            }],
        };
        let offset = PointI { x: 0, y: 0 };
        let pos = hit_line(&doc, offset, PointF { x: 10.0, y: 10.0 }).unwrap();
        assert_eq!(pos, OcrTextPos { line: 0, atom: 0 });
        let mut selection = OcrTextSelection::default();
        selection.begin(pos);
        assert_eq!(selected_text(&doc, &selection), "fallback");
    }
}
