//! Overlay drawing helpers: selection chrome, annotation drafts, element card,
//! curve panel, toolbar and the inline text/comment editors.

use super::*;
use iris_core::export::SaveFormat;

pub(super) struct TextEditor {
    pub target: Option<usize>,
    pub origin: PointF,
    pub text: String,
    pub style: TextStyle,
    pub rotation: f32,
    pub pointer: Option<PointF>,
    pub wrap: TextWrap,
    pub focus: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptKind {
    ArrowText,
    NumberLabel,
}

pub(super) struct PromptEditor {
    pub kind: PromptKind,
    pub target: Option<usize>,
    pub text: String,
    pub follow: bool,
    pub font_px: f32,
    pub bold: bool,
    pub italic: bool,
}

impl PromptEditor {
    pub fn arrow_text(target: usize, text: String, follow: bool) -> Self {
        Self {
            kind: PromptKind::ArrowText,
            target: Some(target),
            text,
            follow,
            font_px: 28.0,
            bold: false,
            italic: false,
        }
    }

    pub fn number_label(target: usize, text: String) -> Self {
        Self {
            kind: PromptKind::NumberLabel,
            target: Some(target),
            text,
            follow: false,
            font_px: 28.0,
            bold: false,
            italic: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptAction {
    None,
    Cancel,
    Commit,
}

#[derive(Default)]
pub(super) struct ToolbarResponse {
    pub style_changed: bool,
    pub undo: bool,
    pub redo: bool,
    pub clear: bool,
    pub close: bool,
    pub ocr: bool,
    pub pin: bool,
    pub copy: bool,
    pub save: bool,
    pub save_format: Option<SaveFormat>,
    pub quick_save: bool,
    pub label_request: bool,
    pub pointer_toggle: bool,
    pub menu_rect: Option<egui::Rect>,
}

/// The full-screen annotation preview layer, ignored by pointer routing.
pub(super) fn preview_layer() -> egui::LayerId {
    egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("annotation-preview"),
    )
}

/// Magnifier / readout layer, painted above every other egui layer.
pub(super) fn picker_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Debug, egui::Id::unique("color-picker"))
}

/// Register the annotation preview layer with egui as an area for this pass.
///
/// The preview is painted through a raw `ctx.layer_painter(preview_layer())`.
/// Raw layers are absent from `Areas::order()`, so `GraphicLayers::drain`
/// paints them after every `Area` of the same order — including
/// `Order::Foreground` dialogs and toolbar. Registering it (non-interactable)
/// before any other Foreground area gives it its proper bottom position.
pub(super) fn register_preview_layer(ctx: &egui::Context, screen_pts: egui::Vec2) {
    let state = egui::AreaState {
        pivot_pos: Some(egui::pos2(0.0, 0.0)),
        size: Some(screen_pts),
        interactable: false,
        ..Default::default()
    };
    ctx.memory_mut(|mem| mem.areas_mut().set_state(preview_layer(), state));
}

/// Lens + readout-card rectangles for a given cursor position, in points.
/// The block stays fully on screen and clears the cursor, so the card never
/// drifts away from the lens near screen edges.
fn picker_card_layout(
    cursor_pt: egui::Pos2,
    screen: egui::Vec2,
    side: f32,
    card_w: f32,
    card_h: f32,
) -> (egui::Rect, egui::Rect) {
    let gap = 20.0f32;
    let block_h = side + 6.0 + card_h;
    let mut x = cursor_pt.x + gap;
    if x + card_w > screen.x - 8.0 {
        x = cursor_pt.x - card_w - gap;
    }
    x = x.clamp(8.0, (screen.x - card_w - 8.0).max(8.0));
    let mut top = cursor_pt.y - gap - block_h;
    if top < 8.0 {
        top = cursor_pt.y + gap;
    }
    top = top.clamp(8.0, (screen.y - block_h - 8.0).max(8.0));
    (
        egui::Rect::from_min_size(egui::pos2(x, top), egui::vec2(side, side)),
        egui::Rect::from_min_size(egui::pos2(x, top + side + 6.0), egui::vec2(card_w, card_h)),
    )
}

/// Bottom-left, closable shortcut help card, drawn with a painter so it owns
/// no egui widgets (Tab focus never lands here). Returns (card, close-button)
/// rectangles in points so the overlay can hit-test the close button.
pub(super) fn draw_shortcut_hints(
    ctx: &egui::Context,
    screen_pts: egui::Vec2,
    shortcuts: &ShotShortcuts,
    hdr: bool,
) -> (egui::Rect, egui::Rect) {
    let mut lines: Vec<(String, String)> = Vec::new();
    let push = |lines: &mut Vec<(String, String)>, id: ShotShortcutId, desc: &str| {
        let binding = shortcuts.get(id);
        if binding.is_bound() && frame_allows_shortcut(id, hdr) {
            lines.push((binding.label(), desc.to_string()));
        }
    };
    let push_group = |lines: &mut Vec<(String, String)>,
                      cycle: ShotShortcutId,
                      desc: &str,
                      direct: &[(ShotShortcutId, &str)]| {
        let binding = shortcuts.get(cycle);
        if binding.is_bound() {
            lines.push((
                binding.label(),
                iris_i18n::tf("{desc} (cycle)", &[("desc", desc)]),
            ));
        }
        for (id, name) in direct {
            let binding = shortcuts.get(*id);
            if binding.is_bound() {
                lines.push((
                    binding.label(),
                    iris_i18n::tf("{name} (direct)", &[("name", name)]),
                ));
            }
        }
    };

    push(
        &mut lines,
        ShotShortcutId::Select,
        iris_i18n::t("Select tool"),
    );
    push_group(
        &mut lines,
        ShotShortcutId::GeometryCycle,
        iris_i18n::t("Rectangle / Ellipse / Spotlight"),
        &[
            (ShotShortcutId::Rect, iris_i18n::t("Rectangle")),
            (ShotShortcutId::Ellipse, iris_i18n::t("Ellipse")),
            (ShotShortcutId::Spotlight, iris_i18n::t("Spotlight")),
        ],
    );
    push_group(
        &mut lines,
        ShotShortcutId::ArrowCycle,
        iris_i18n::t("Arrow / Polyline"),
        &[
            (ShotShortcutId::Arrow, iris_i18n::t("Arrow")),
            (ShotShortcutId::Polyline, iris_i18n::t("Polyline")),
        ],
    );
    push_group(
        &mut lines,
        ShotShortcutId::PencilCycle,
        iris_i18n::t("Pen / Highlighter"),
        &[
            (ShotShortcutId::Pen, iris_i18n::t("Pen")),
            (ShotShortcutId::Highlighter, iris_i18n::t("Highlighter")),
        ],
    );
    push(&mut lines, ShotShortcutId::Text, iris_i18n::t("Text"));
    push(&mut lines, ShotShortcutId::Number, iris_i18n::t("Number"));
    push_group(
        &mut lines,
        ShotShortcutId::PrivacyCycle,
        iris_i18n::t("Mosaic / Blur"),
        &[
            (ShotShortcutId::Mosaic, iris_i18n::t("Mosaic")),
            (ShotShortcutId::Blur, iris_i18n::t("Blur")),
        ],
    );
    push(&mut lines, ShotShortcutId::Eraser, iris_i18n::t("Eraser"));
    push(&mut lines, ShotShortcutId::Undo, iris_i18n::t("Undo"));
    push(&mut lines, ShotShortcutId::Redo, iris_i18n::t("Redo"));
    push(
        &mut lines,
        ShotShortcutId::Clear,
        iris_i18n::t("Clear all annotations"),
    );
    push(
        &mut lines,
        ShotShortcutId::HdrCurve,
        iris_i18n::t("HDR curve panel"),
    );
    push(
        &mut lines,
        ShotShortcutId::Ocr,
        iris_i18n::t("OCR text recognition"),
    );
    push(&mut lines, ShotShortcutId::Pin, iris_i18n::t("Pin"));
    push(
        &mut lines,
        ShotShortcutId::Copy,
        iris_i18n::t("Copy and exit"),
    );
    push(
        &mut lines,
        ShotShortcutId::Save,
        iris_i18n::t("Save and exit"),
    );
    push(
        &mut lines,
        ShotShortcutId::QuickSave,
        iris_i18n::t("Quick save and exit"),
    );

    push(
        &mut lines,
        ShotShortcutId::PickColor,
        iris_i18n::t("Pick color (copy / apply to annotation tool)"),
    );
    push(
        &mut lines,
        ShotShortcutId::CycleColorFormat,
        iris_i18n::t("Cycle color format"),
    );
    let picker_keys = [
        ShotShortcutId::PickerUp,
        ShotShortcutId::PickerDown,
        ShotShortcutId::PickerLeft,
        ShotShortcutId::PickerRight,
    ]
    .into_iter()
    .filter_map(|id| {
        let binding = shortcuts.get(id);
        binding.is_bound().then(|| binding.label())
    })
    .collect::<Vec<_>>();
    if !picker_keys.is_empty() {
        lines.push((
            picker_keys.join(" "),
            iris_i18n::t("Move magnifier by pixel").into(),
        ));
    }
    lines.push((
        if cfg!(target_os = "macos") {
            iris_i18n::t("Wheel / Cmd+Wheel").into()
        } else {
            iris_i18n::t("Wheel / Ctrl+Wheel").into()
        },
        iris_i18n::t("Pick element / adjust width / adjust opacity").into(),
    ));
    let exposure_keys = [ShotShortcutId::ExposureDown, ShotShortcutId::ExposureUp]
        .into_iter()
        .filter(|&id| frame_allows_shortcut(id, hdr))
        .filter_map(|id| {
            let binding = shortcuts.get(id);
            binding.is_bound().then(|| binding.label())
        })
        .collect::<Vec<_>>();
    if !exposure_keys.is_empty() {
        lines.push((
            exposure_keys.join(" / "),
            iris_i18n::t("Exposure −/+").into(),
        ));
    }
    let element_keys = [
        ShotShortcutId::ToggleElements,
        ShotShortcutId::WindowOnlyElements,
    ]
    .into_iter()
    .filter_map(|id| {
        let binding = shortcuts.get(id);
        binding.is_bound().then(|| binding.label())
    })
    .collect::<Vec<_>>();
    if !element_keys.is_empty() {
        lines.push((
            element_keys.join(" · "),
            iris_i18n::t("Element detection toggle · window only (no selection)").into(),
        ));
    }
    push(
        &mut lines,
        ShotShortcutId::Cancel,
        iris_i18n::t("Cancel / Exit"),
    );

    let line_h = 16.0f32;
    let key_font = FontId::proportional(11.0);
    let desc_font = FontId::proportional(11.0);
    let key_color = Color32::from_rgb(0x7E, 0xC6, 0xFF);
    let desc_color = Color32::from_gray(200);
    // Non-interactable preview layer: no egui widgets, no focus stealing.
    let painter = ctx.layer_painter(preview_layer());

    // Measure actual text so the card fits its content at any font/DPI.
    let max_key_w = lines
        .iter()
        .map(|(key, _)| {
            painter
                .layout_no_wrap(key.clone(), key_font.clone(), key_color)
                .size()
                .x
        })
        .fold(0.0f32, f32::max);
    let max_desc_w = lines
        .iter()
        .map(|(_, desc)| {
            painter
                .layout_no_wrap(desc.clone(), desc_font.clone(), desc_color)
                .size()
                .x
        })
        .fold(0.0f32, f32::max);
    let desc_x = 10.0 + max_key_w + 10.0;
    let card_w = (desc_x + max_desc_w + 10.0).max(180.0);
    let card_h = 24.0 + lines.len() as f32 * line_h + 8.0;
    let min = egui::pos2(8.0, screen_pts.y - card_h - 8.0);
    let card = egui::Rect::from_min_size(min, egui::vec2(card_w, card_h));
    let close = egui::Rect::from_min_size(
        egui::pos2(card.max.x - 22.0, card.min.y + 3.0),
        egui::vec2(18.0, 18.0),
    );

    painter.rect_filled(card, 8.0, Color32::from_rgba_premultiplied(28, 28, 30, 238));
    painter.rect_stroke(
        card,
        8.0,
        EguiStroke::new(1.0, Color32::from_gray(70)),
        StrokeKind::Middle,
    );
    painter.text(
        card.min + egui::vec2(10.0, 6.0),
        egui::Align2::LEFT_TOP,
        iris_i18n::t("Shortcuts"),
        FontId::proportional(13.0),
        Color32::WHITE,
    );
    painter.text(
        close.center(),
        egui::Align2::CENTER_CENTER,
        "×",
        FontId::proportional(16.0),
        Color32::from_gray(180),
    );

    for (i, (key, desc)) in lines.iter().enumerate() {
        let y = card.min.y + 24.0 + i as f32 * line_h;
        painter.text(
            egui::pos2(card.min.x + 10.0, y),
            egui::Align2::LEFT_TOP,
            key.as_str(),
            key_font.clone(),
            key_color,
        );
        painter.text(
            egui::pos2(card.min.x + desc_x, y),
            egui::Align2::LEFT_TOP,
            desc.as_str(),
            FontId::proportional(11.0),
            Color32::from_gray(200),
        );
    }
    (card, close)
}
/// Draw the pixel magnifier and its readout on the preview layer.
pub(super) fn draw_color_picker(
    ctx: &egui::Context,
    view: &super::PickerView,
    cursor: PointF,
    scale: f32,
    screen_pts: egui::Vec2,
) {
    use egui::ColorImage;

    let painter = ctx.layer_painter(picker_layer());
    let side = 120.0f32;
    let card_w = 210.0f32;
    let hint_h = if view.hint.is_some() { 16.0 } else { 0.0 };
    let mut card_h = 44.0f32 + hint_h;
    if view.element.is_some() {
        card_h += 58.0;
    }
    let cursor_pt = egui::pos2(cursor.x / scale, cursor.y / scale);
    let (lens, card) = picker_card_layout(cursor_pt, screen_pts, side, card_w, card_h);

    // Keep every readout string inside the card: long window titles / process
    // names are wrapped to the card width and clipped as a final guard.
    let card_painter = painter.with_clip_rect(card.shrink(2.0));
    let text_width = card_w - 20.0;
    let guide = Color32::from_rgb(
        view.guide_color[0],
        view.guide_color[1],
        view.guide_color[2],
    );

    // Snap cell edges to physical pixels so neighbouring cells never leave a
    // seam. Default mode draws one coloured quad per source pixel: unlike an
    // egui texture this is pixel-exact on both wgpu and D3D11.
    let zoom = view.zoom.max(1) as f32;
    let cell = zoom / scale;
    let center_x = cursor.x.floor() as i32;
    let center_y = cursor.y.floor() as i32;
    let span = side * scale / zoom;
    let half = (span * 0.5).ceil() as i32;
    if let Some((rect, rgba)) = &view.patch {
        let width = rect.width_u32() as i32;
        let height = rect.height_u32() as i32;
        if view.smooth {
            let image = ColorImage::from_rgba_unmultiplied(
                [width.max(1) as usize, height.max(1) as usize],
                rgba,
            );
            let texture = ctx.load_texture("picker-loupe", image, egui::TextureOptions::LINEAR);
            painter.image(
                texture.id(),
                lens,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            let mut mesh = egui::Mesh::default();
            let lens_cx = lens.center().x;
            let lens_cy = lens.center().y;
            for py in -half..=half {
                for px in -half..=half {
                    let sx = center_x + px;
                    let sy = center_y + py;
                    let ix = sx - rect.x;
                    let iy = sy - rect.y;
                    if ix < 0 || iy < 0 || ix >= width || iy >= height {
                        continue;
                    }
                    let offset = ((iy as usize * width as usize) + ix as usize) * 4;
                    let Some(pixel) = rgba.get(offset..offset + 3) else {
                        continue;
                    };
                    let x = lens_cx + (sx as f32 - cursor.x) * cell;
                    let y = lens_cy + (sy as f32 - cursor.y) * cell;
                    let tile = egui::Rect::from_min_max(
                        egui::pos2(
                            ((x * scale).floor() / scale).max(lens.min.x),
                            ((y * scale).floor() / scale).max(lens.min.y),
                        ),
                        egui::pos2(
                            (((x + cell) * scale).ceil() / scale).min(lens.max.x),
                            (((y + cell) * scale).ceil() / scale).min(lens.max.y),
                        ),
                    );
                    if tile.min.x < tile.max.x && tile.min.y < tile.max.y {
                        mesh.add_colored_rect(
                            tile,
                            Color32::from_rgb(pixel[0], pixel[1], pixel[2]),
                        );
                    }
                }
            }
            painter.add(egui::Shape::mesh(mesh));
        }
    }
    // Grid lines sit exactly on pixel-block boundaries (the same coordinate
    // the coloured quads use), covering all four quadrants. Faint black stays
    // readable on any colour without distracting from the magnified pixels.
    if view.grid && cell >= 3.0 {
        let grid_color = Color32::from_rgba_unmultiplied(0, 0, 0, 70);
        let lc = lens.center();
        let first_sx = (cursor.x + (lens.min.x - lc.x) / cell).floor() as i32;
        let last_sx = (cursor.x + (lens.max.x - lc.x) / cell).ceil() as i32;
        for sx in first_sx..=last_sx {
            let gx = ((lc.x + (sx as f32 - cursor.x) * cell) * scale).floor() / scale;
            if gx >= lens.min.x && gx <= lens.max.x {
                painter.line_segment(
                    [egui::pos2(gx, lens.min.y), egui::pos2(gx, lens.max.y)],
                    EguiStroke::new(1.0 / scale, grid_color),
                );
            }
        }
        let first_sy = (cursor.y + (lens.min.y - lc.y) / cell).floor() as i32;
        let last_sy = (cursor.y + (lens.max.y - lc.y) / cell).ceil() as i32;
        for sy in first_sy..=last_sy {
            let gy = ((lc.y + (sy as f32 - cursor.y) * cell) * scale).floor() / scale;
            if gy >= lens.min.y && gy <= lens.max.y {
                painter.line_segment(
                    [egui::pos2(lens.min.x, gy), egui::pos2(lens.max.x, gy)],
                    EguiStroke::new(1.0 / scale, grid_color),
                );
            }
        }
    }

    let center = lens.center();
    if let Some(selection) = view.selection_outline {
        let mapped = egui::Rect::from_min_max(
            egui::pos2(
                center.x + (selection.x - cursor.x) * cell,
                center.y + (selection.y - cursor.y) * cell,
            ),
            egui::pos2(
                center.x + (selection.right() - cursor.x) * cell,
                center.y + (selection.bottom() - cursor.y) * cell,
            ),
        );
        painter.rect_stroke(
            mapped.intersect(lens),
            0.0,
            EguiStroke::new(1.0, guide),
            StrokeKind::Middle,
        );
    }
    if view.crosshair {
        painter.line_segment(
            [
                egui::pos2(lens.min.x, center.y),
                egui::pos2(lens.max.x, center.y),
            ],
            EguiStroke::new(1.0, Color32::from_rgb(0x0A, 0x84, 0xFF)),
        );
        painter.line_segment(
            [
                egui::pos2(center.x, lens.min.y),
                egui::pos2(center.x, lens.max.y),
            ],
            EguiStroke::new(1.0, Color32::from_rgb(0x0A, 0x84, 0xFF)),
        );
    }
    if view.center_box {
        let box_size = cell.max(4.0 / scale);
        let box_rect = egui::Rect::from_center_size(center, egui::vec2(box_size, box_size));
        painter.rect_stroke(
            box_rect,
            0.0,
            EguiStroke::new(1.5, guide),
            StrokeKind::Middle,
        );
    }
    painter.rect_stroke(
        lens,
        4.0,
        EguiStroke::new(2.0, Color32::WHITE),
        StrokeKind::Middle,
    );
    painter.rect_stroke(
        lens,
        4.0,
        EguiStroke::new(1.0, Color32::BLACK),
        StrokeKind::Outside,
    );

    // Single-line, ellipsized text. `galley` positions by its top-left, so we
    // pass an absolute point and never add the card origin twice.
    let text_line = |painter: &egui::Painter,
                     top_left: egui::Pos2,
                     text: &str,
                     font: FontId,
                     color: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, text_width);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        painter.galley(top_left, galley, color);
    };
    let lines = [
        format!("{}, {}", view.coordinate.x, view.coordinate.y),
        view.rgb
            .map(|[r, g, b]| iris_core::color_format::format_color(view.format, r, g, b))
            .unwrap_or_else(|| "—".into()),
    ];

    painter.rect_filled(card, 4.0, Color32::from_rgba_premultiplied(20, 20, 22, 235));
    painter.rect_stroke(
        card,
        4.0,
        EguiStroke::new(1.0, Color32::from_gray(120)),
        StrokeKind::Middle,
    );
    if view.coordinates {
        text_line(
            &card_painter,
            card.min + egui::vec2(10.0, 8.0),
            &lines[0],
            FontId::proportional(13.0),
            Color32::from_gray(210),
        );
    }
    card_painter.rect_filled(
        egui::Rect::from_min_size(card.min + egui::vec2(10.0, 26.0), egui::vec2(16.0, 12.0)),
        2.0,
        view.rgb
            .map(|[r, g, b]| Color32::from_rgb(r, g, b))
            .unwrap_or(Color32::TRANSPARENT),
    );
    text_line(
        &card_painter,
        card.min + egui::vec2(32.0, 24.0),
        &lines[1],
        FontId::proportional(14.0),
        Color32::WHITE,
    );
    if let Some(hint) = &view.hint {
        text_line(
            &card_painter,
            card.min + egui::vec2(10.0, 43.0),
            hint,
            FontId::proportional(10.0),
            Color32::from_gray(160),
        );
    }

    if let Some(info) = &view.element {
        let base_y = card.min.y + 42.0 + hint_h;
        card_painter.line_segment(
            [
                egui::pos2(card.min.x + 8.0, base_y),
                egui::pos2(card.max.x - 8.0, base_y),
            ],
            EguiStroke::new(1.0, Color32::from_gray(70)),
        );
        text_line(
            &card_painter,
            egui::pos2(card.min.x + 10.0, base_y + 4.0),
            &info.title,
            FontId::proportional(12.0),
            Color32::WHITE,
        );
        let sub = format!(
            "{} · {} · {}",
            info.kind_label, info.size_label, info.timing
        );
        text_line(
            &card_painter,
            egui::pos2(card.min.x + 10.0, base_y + 20.0),
            &sub,
            FontId::proportional(10.0),
            Color32::from_gray(170),
        );
        if !info.process.is_empty() {
            text_line(
                &card_painter,
                egui::pos2(card.min.x + 10.0, base_y + 34.0),
                &info.process,
                FontId::proportional(10.0),
                Color32::from_gray(140),
            );
        }
    }
    if let Some(status) = &view.status {
        painter.text(
            egui::pos2(screen_pts.x * 0.5, screen_pts.y - 24.0),
            egui::Align2::CENTER_CENTER,
            status,
            FontId::proportional(16.0),
            Color32::from_rgb(0x34, 0xC7, 0x59),
        );
    }
}
#[expect(
    clippy::too_many_arguments,
    reason = "single drawing pass over screen-space inputs"
)]
pub(super) fn draw_preview(
    ctx: &egui::Context,
    selected: Option<&Annotation>,
    handles: &[HandleMark],
    _hot_handle: Option<Handle>,
    polyline_points: &[PointF],
    draft: Option<&Annotation>,
    selection: Option<RectF>,
    preview: Option<RectF>,
    number_preview: Option<&Annotation>,
    scale: f32,
    screen_pts: egui::Vec2,
    hot_edge: Option<RectEdge>,
    origin: RectI,
    qr_codes: &[QrCode],
) {
    let painter = ctx.layer_painter(preview_layer());

    if selection.is_none() {
        if let Some(preview) = preview {
            let rect = egui::Rect::from_min_size(
                egui::pos2(preview.x / scale, preview.y / scale),
                egui::vec2(preview.w / scale, preview.h / scale),
            );
            painter.rect_stroke(
                rect,
                0.0,
                EguiStroke::new(1.5, Color32::from_rgb(0x0A, 0x84, 0xFF)),
                StrokeKind::Middle,
            );
        }
        if let Some(ann) = draft {
            draw_annotation(&painter, ann, scale, screen_pts);
        }
        return;
    }

    if let Some(selection) = selection {
        let rect = egui::Rect::from_min_size(
            egui::pos2(selection.x / scale, selection.y / scale),
            egui::vec2(selection.w / scale, selection.h / scale),
        );
        painter.rect_stroke(
            rect,
            0.0,
            EguiStroke::new(1.0, Color32::WHITE),
            StrokeKind::Middle,
        );

        // Blue markers at decoded QR centres, clickable in the overlay.
        for code in qr_codes {
            let center = egui::pos2(code.center.x / scale, code.center.y / scale);
            painter.circle_filled(center, 8.0, Color32::from_rgb(0x0A, 0x84, 0xFF));
            painter.circle_stroke(center, 8.0, EguiStroke::new(1.5, Color32::WHITE));
        }

        // Edge handles at the four midpoints.
        let mid_x = selection.x + selection.w * 0.5;
        let mid_y = selection.y + selection.h * 0.5;
        let edges = [
            (
                RectEdge::Top,
                PointF {
                    x: mid_x,
                    y: selection.y,
                },
            ),
            (
                RectEdge::Bottom,
                PointF {
                    x: mid_x,
                    y: selection.bottom(),
                },
            ),
            (
                RectEdge::Left,
                PointF {
                    x: selection.x,
                    y: mid_y,
                },
            ),
            (
                RectEdge::Right,
                PointF {
                    x: selection.right(),
                    y: mid_y,
                },
            ),
        ];
        for (edge, point) in edges {
            let handle_rect =
                egui::Rect::from_center_size(to_pos(point, scale), egui::vec2(9.0, 9.0));
            let active = hot_edge == Some(edge);
            painter.rect_filled(
                handle_rect,
                2.0,
                if active {
                    Color32::from_rgb(0x0A, 0x84, 0xFF)
                } else {
                    Color32::from_gray(235)
                },
            );
            painter.rect_stroke(
                handle_rect,
                2.0,
                EguiStroke::new(1.0, Color32::from_gray(50)),
                StrokeKind::Middle,
            );
        }

        // Size + screen coordinate of the top-left corner, shown at the corner.
        // Use the same outward-rounded rect the exporter crops.
        let crop = selection.to_rect_i();
        let label = format!(
            "{} \u{00D7} {}   ({}, {})",
            crop.w,
            crop.h,
            origin.x + crop.x,
            origin.y + crop.y
        );
        let label_w =
            (label.chars().count() as f32 * 7.2 + 16.0).min((screen_pts.x - 8.0).max(1.0));
        const LABEL_H: f32 = 22.0;
        let mut label_min = egui::pos2(rect.min.x, rect.min.y - LABEL_H - 4.0);
        if label_min.y < 4.0 {
            label_min.y = rect.min.y + 4.0;
        }
        if label_min.x + label_w > screen_pts.x - 4.0 {
            label_min.x = screen_pts.x - 4.0 - label_w;
        }
        let label_rect = egui::Rect::from_min_size(label_min, egui::vec2(label_w, LABEL_H));
        painter.rect_filled(
            label_rect,
            4.0,
            Color32::from_rgba_premultiplied(28, 28, 30, 235),
        );
        painter.rect_stroke(
            label_rect,
            4.0,
            EguiStroke::new(1.0, Color32::from_gray(70)),
            StrokeKind::Middle,
        );
        painter.text(
            label_rect.min + egui::vec2(8.0, 3.0),
            Align2::LEFT_TOP,
            label,
            FontId::proportional(12.0),
            Color32::from_gray(235),
        );
    }

    // Selected annotation chrome: bounding box and handles over the GPU layer.
    if let Some(ann) = selected {
        let bounds = ann.rect().unwrap_or_else(|| ann.bounds());
        let rotation = ann.rotation();
        let center = rect_center(bounds);
        let corners = [
            PointF {
                x: bounds.x,
                y: bounds.y,
            },
            PointF {
                x: bounds.right(),
                y: bounds.y,
            },
            PointF {
                x: bounds.right(),
                y: bounds.bottom(),
            },
            PointF {
                x: bounds.x,
                y: bounds.bottom(),
            },
        ]
        .map(|p| to_pos(rotate_point(p, center, rotation), scale));
        painter.add(egui::Shape::closed_line(
            corners.to_vec(),
            EguiStroke::new(1.0, Color32::from_rgb(0x0A, 0x84, 0xFF)),
        ));
    }

    for mark in handles {
        let pos = to_pos(mark.pos, scale);
        let color = if mark.active {
            Color32::from_rgb(0x0A, 0x84, 0xFF)
        } else {
            Color32::from_gray(245)
        };
        if mark.circle {
            painter.circle_filled(pos, 5.0, color);
            painter.circle_stroke(pos, 5.0, EguiStroke::new(1.0, Color32::from_gray(40)));
        } else {
            let rect = egui::Rect::from_center_size(pos, egui::vec2(8.0, 8.0));
            painter.rect_filled(rect, 1.5, color);
            painter.rect_stroke(
                rect,
                1.5,
                EguiStroke::new(1.0, Color32::from_gray(40)),
                StrokeKind::Middle,
            );
        }
    }

    for point in polyline_points {
        painter.circle_filled(
            to_pos(*point, scale),
            3.0,
            Color32::from_rgb(0x0A, 0x84, 0xFF),
        );
    }

    if let Some(ann) = draft {
        draw_annotation(&painter, ann, scale, screen_pts);
    }
    if let Some(ann) = number_preview {
        draw_annotation(&painter, ann, scale, screen_pts);
    }
}

/// Sample a Catmull-Rom smoothed polyline for draft previews, matching the
/// final mask path closely enough to avoid a visible jump on commit.
fn preview_curve_points(points: &[PointF], smooth: bool) -> Vec<PointF> {
    if !smooth || points.len() < 3 {
        return points.to_vec();
    }
    let steps = 8usize;
    let mut out = Vec::with_capacity((points.len() - 1) * steps + 1);
    out.push(points[0]);
    for i in 0..points.len() - 1 {
        let p0 = points[i.saturating_sub(1)];
        let p1 = points[i];
        let p2 = points[i + 1];
        let p3 = points[(i + 2).min(points.len() - 1)];
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1.x)
                    + (-p0.x + p2.x) * t
                    + (2.0 * p0.x - 5.0 * p1.x + 4.0 * p2.x - p3.x) * t2
                    + (-p0.x + 3.0 * p1.x - 3.0 * p2.x + p3.x) * t3);
            let y = 0.5
                * ((2.0 * p1.y)
                    + (-p0.y + p2.y) * t
                    + (2.0 * p0.y - 5.0 * p1.y + 4.0 * p2.y - p3.y) * t2
                    + (-p0.y + 3.0 * p1.y - 3.0 * p2.y + p3.y) * t3);
            out.push(PointF { x, y });
        }
    }
    out
}

fn draw_annotation(painter: &egui::Painter, ann: &Annotation, scale: f32, screen_pts: egui::Vec2) {
    let stroke_of = |stroke: &Stroke| {
        EguiStroke::new(
            (stroke.width / scale).max(1.0),
            preview_color(stroke.color_with_opacity()),
        )
    };
    match ann {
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
            let points = geometry_points(
                *rect, *shape, *corner, *start_deg, *sweep_deg, *inner, *rotation, scale,
            );
            if let Some(fill) = fill {
                painter.add(egui::Shape::convex_polygon(
                    points.clone(),
                    preview_color(*fill),
                    EguiStroke::NONE,
                ));
            } else if points.len() > 1 {
                painter.add(egui::Shape::closed_line(points, stroke_of(stroke)));
            }
        }
        Annotation::Arrow {
            from,
            to,
            curve,
            kind,
            double,
            stroke,
            text: _,
        } => {
            let samples = iris_core::annotation::arrow_samples(*from, *to, *curve);
            let mid = iris_core::annotation::arrow_midpoint(*from, *to, *curve);
            let control = PointF {
                x: mid.x * 2.0 - (from.x + to.x) * 0.5,
                y: mid.y * 2.0 - (from.y + to.y) * 0.5,
            };
            let head_px = iris_core::annotation::arrow_head_len(*kind, stroke.width);
            let both_ends =
                *double || matches!(kind, ArrowKind::DimensionLine | ArrowKind::DimensionArrow);
            let mut shaft = samples.clone();
            if matches!(
                kind,
                ArrowKind::Line
                    | ArrowKind::Straight
                    | ArrowKind::Solid
                    | ArrowKind::DimensionArrow
            ) {
                let filled = !matches!(kind, ArrowKind::Line);
                let inset = head_px * if filled { 0.7 } else { 0.5 };
                if let Some(last) = samples.last() {
                    let dx = last.x - control.x;
                    let dy = last.y - control.y;
                    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
                    if let Some(out) = shaft.last_mut() {
                        out.x -= dx / len * inset;
                        out.y -= dy / len * inset;
                    }
                }
                if both_ends && let Some(first) = samples.first() {
                    let dx = control.x - first.x;
                    let dy = control.y - first.y;
                    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
                    if let Some(out) = shaft.first_mut() {
                        out.x += dx / len * inset;
                        out.y += dy / len * inset;
                    }
                }
            }
            let pts: Vec<_> = shaft.iter().map(|p| to_pos(*p, scale)).collect();
            let s = stroke_of(stroke);
            painter.add(egui::Shape::line(pts, s));
            let head = head_px / scale;
            match kind {
                ArrowKind::Straight | ArrowKind::Solid | ArrowKind::DimensionArrow => {
                    let concave = matches!(kind, ArrowKind::Straight);
                    if let Some(last) = samples.last() {
                        draw_filled_head(painter, *last, control, head_px, concave, scale, s.color);
                    }
                    if both_ends && let Some(first) = samples.first() {
                        draw_filled_head(
                            painter, *first, control, head_px, concave, scale, s.color,
                        );
                    }
                }
                ArrowKind::Line => {
                    if let Some(last) = samples.last() {
                        draw_marker(painter, *last, control, scale, head, EndMarker::Arrow, s);
                    }
                    if both_ends && let Some(first) = samples.first() {
                        draw_marker(painter, *first, control, scale, head, EndMarker::Arrow, s);
                    }
                }
                ArrowKind::DimensionLine => {
                    if let Some(last) = samples.last() {
                        draw_marker(painter, *last, control, scale, head, EndMarker::Slash, s);
                    }
                    if let Some(first) = samples.first() {
                        draw_marker(painter, *first, control, scale, head, EndMarker::Slash, s);
                    }
                }
                ArrowKind::Outline | ArrowKind::Filled => {
                    if let Some(last) = samples.last() {
                        draw_filled_head(painter, *last, control, head_px, false, scale, s.color);
                    }
                }
            }
        }
        Annotation::Polyline {
            points,
            curve,
            fill,
            start,
            end,
            stroke,
        } => {
            let samples = preview_curve_points(points, *curve);
            let pts: Vec<_> = samples.iter().map(|p| to_pos(*p, scale)).collect();
            if pts.len() > 1 {
                if let Some(fill) = fill {
                    painter.add(egui::Shape::convex_polygon(
                        pts.clone(),
                        preview_color(*fill),
                        EguiStroke::NONE,
                    ));
                }
                painter.add(egui::Shape::line(pts, stroke_of(stroke)));
                let s = stroke_of(stroke);
                let head = stroke.width * 3.0 / scale;
                if let (Some(first), Some(second)) = (points.first(), points.get(1)) {
                    draw_marker(painter, *first, *second, scale, head, *start, s);
                }
                if let (Some(last), Some(prev)) = (points.last(), points.get(points.len() - 2)) {
                    draw_marker(painter, *last, *prev, scale, head, *end, s);
                }
            }
        }
        Annotation::Pen {
            points,
            stroke,
            smooth,
        } => {
            let samples = preview_curve_points(points, *smooth);
            let pts: Vec<_> = samples.iter().map(|p| to_pos(*p, scale)).collect();
            if pts.len() > 1 {
                painter.add(egui::Shape::line(pts, stroke_of(stroke)));
            } else if let Some(p) = pts.first() {
                painter.circle_filled(
                    *p,
                    (stroke.width / scale * 0.5).max(1.0),
                    preview_color(stroke.color),
                );
            }
        }
        Annotation::Highlighter {
            mode,
            points,
            color,
            width,
            blend: _,
            opacity,
        } => {
            let color = preview_color(LinearRgba {
                a: color.a * opacity,
                ..*color
            });
            match mode {
                HighlighterMode::Line => {
                    if let (Some(a), Some(b)) = (points.first(), points.last()) {
                        painter.line_segment(
                            [to_pos(*a, scale), to_pos(*b, scale)],
                            EguiStroke::new((width / scale).max(1.0), color),
                        );
                    }
                }
                HighlighterMode::Rect => {
                    let rect = points_bounds(points);
                    let r = egui::Rect::from_min_size(
                        egui::pos2(rect.x / scale, rect.y / scale),
                        egui::vec2(rect.w / scale, rect.h / scale),
                    );
                    painter.rect_filled(r, 0.0, color);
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
        } => {
            let font_px = (style.font_px / scale).max(6.0);
            if let Some(bg) = &style.background {
                let (w, h) = iris_core::annotation::rough_text_size(text, style.font_px);
                let r = egui::Rect::from_min_size(
                    egui::pos2(
                        (origin.x - bg.padding) / scale,
                        (origin.y - bg.padding) / scale,
                    ),
                    egui::vec2(
                        (w + bg.padding * 2.0) / scale,
                        (h + bg.padding * 2.0) / scale,
                    ),
                );
                painter.rect_filled(
                    r,
                    bg.corner / scale,
                    preview_color(LinearRgba {
                        a: bg.color.a * bg.opacity,
                        ..bg.color
                    }),
                );
            }
            let family = match style.family.as_deref() {
                Some(name)
                    if ["mono", "consolas", "courier", "menlo", "monaco", "code"]
                        .iter()
                        .any(|key| name.to_ascii_lowercase().contains(key)) =>
                {
                    egui::FontFamily::Monospace
                }
                _ => egui::FontFamily::Proportional,
            };
            let color = preview_color(style.color);
            let wrap_width = if matches!(wrap, TextWrap::None) {
                f32::INFINITY
            } else {
                (screen_pts.x - origin.x / scale).max(20.0)
            };
            let galley = painter.layout(
                text.clone(),
                FontId::new(font_px, family),
                color,
                wrap_width,
            );
            let draw_at = |painter: &egui::Painter, offset: egui::Vec2, color: Color32| {
                if *rotation != 0.0 {
                    let (w, h) = iris_core::annotation::rough_text_size(text, style.font_px);
                    let center = egui::pos2(
                        (origin.x + w * 0.5) / scale + offset.x,
                        (origin.y + h * 0.5) / scale + offset.y,
                    );
                    painter.add(
                        egui::epaint::TextShape::new(center, galley.clone(), color)
                            .with_angle_and_anchor(*rotation, Align2::CENTER_CENTER),
                    );
                } else {
                    painter.galley(to_pos(*origin, scale) + offset, galley.clone(), color);
                }
            };
            if let Some(stroke) = &style.stroke {
                let s = (stroke.width / scale).max(1.0);
                let outline = preview_color(stroke.color);
                for (dx, dy) in [
                    (-s, 0.0),
                    (s, 0.0),
                    (0.0, -s),
                    (0.0, s),
                    (-s, -s),
                    (s, -s),
                    (-s, s),
                    (s, s),
                ] {
                    draw_at(painter, egui::vec2(dx, dy), outline);
                }
            }
            if style.bold {
                draw_at(painter, egui::vec2(0.4, 0.0), color);
            }
            draw_at(painter, egui::Vec2::ZERO, color);
            if let Some(pointer) = pointer {
                painter.line_segment(
                    [to_pos(*origin, scale), to_pos(*pointer, scale)],
                    EguiStroke::new((style.font_px * 0.06 / scale).max(1.0), color),
                );
            }
        }
        Annotation::Number {
            center,
            n,
            color,
            form,
            style,
            size,
            arrow,
            label,
            ..
        } => {
            let c = to_pos(*center, scale);
            let r = (size * 0.5 / scale).max(2.0);
            let color = preview_color(*color);
            match style {
                NumberStyle::FilledCircle | NumberStyle::StrokedCircle => {
                    painter.circle_filled(c, r, color);
                }
                NumberStyle::HollowCircle => {
                    painter.circle_stroke(c, r, EguiStroke::new(r * 0.2, color));
                }
                NumberStyle::TextOnly => {}
                NumberStyle::RoundedSquare => {
                    painter.rect_filled(
                        egui::Rect::from_center_size(c, egui::vec2(r * 2.0, r * 2.0)),
                        r * 0.4,
                        color,
                    );
                }
            }
            let text_color = if matches!(
                style,
                NumberStyle::FilledCircle | NumberStyle::StrokedCircle | NumberStyle::RoundedSquare
            ) {
                Color32::WHITE
            } else {
                color
            };
            painter.text(
                c,
                Align2::CENTER_CENTER,
                form.format(*n),
                FontId::proportional((size * 0.52 / scale).max(6.0)),
                text_color,
            );
            if let Some(arrow) = arrow {
                painter.line_segment([c, to_pos(*arrow, scale)], EguiStroke::new(2.0, color));
            }
            if let Some(label) = label {
                painter.text(
                    egui::pos2(c.x + r + 6.0, c.y),
                    Align2::LEFT_CENTER,
                    &label.text,
                    FontId::proportional((size * 0.5 / scale).max(6.0)),
                    color,
                );
            }
        }
        Annotation::Spotlight {
            rect,
            ellipse,
            opacity,
            stroke,
            ..
        } => {
            let r = egui::Rect::from_min_size(
                egui::pos2(rect.x / scale, rect.y / scale),
                egui::vec2(rect.w / scale, rect.h / scale),
            );
            // Approximate the final dim: darken everything outside the box.
            let dim = Color32::from_black_alpha((*opacity * 255.0) as u8);
            for outside in [
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(screen_pts.x, r.min.y)),
                egui::Rect::from_min_max(
                    egui::pos2(0.0, r.max.y),
                    egui::pos2(screen_pts.x, screen_pts.y),
                ),
                egui::Rect::from_min_max(egui::pos2(0.0, r.min.y), egui::pos2(r.min.x, r.max.y)),
                egui::Rect::from_min_max(
                    egui::pos2(r.max.x, r.min.y),
                    egui::pos2(screen_pts.x, r.max.y),
                ),
            ] {
                painter.rect_filled(outside, 0.0, dim);
            }
            if *ellipse {
                painter.add(egui::Shape::ellipse_stroke(
                    r.center(),
                    r.size() * 0.5,
                    stroke.as_ref().map(stroke_of).unwrap_or(EguiStroke::NONE),
                ));
            } else if let Some(stroke) = stroke {
                painter.rect_stroke(r, 0.0, stroke_of(stroke), StrokeKind::Middle);
            }
        }
        Annotation::Effect { area, .. } => {
            // The effect pixels come from the GPU preview pass; draw only an
            // outline so a draft or reshaped rectangle never gets a fake
            // translucent fill on top of the real mosaic/blur/solid result.
            let outline = EguiStroke::new(1.5, Color32::from_white_alpha(225));
            match area {
                EffectArea::Rect(rect) => {
                    let r = egui::Rect::from_min_size(
                        egui::pos2(rect.x / scale, rect.y / scale),
                        egui::vec2(rect.w / scale, rect.h / scale),
                    );
                    painter.rect_stroke(r, 0.0, outline, StrokeKind::Middle);
                }
                EffectArea::Brush { points, .. } => {
                    let pts: Vec<_> = points.iter().map(|p| to_pos(*p, scale)).collect();
                    if pts.len() > 1 {
                        painter.add(egui::Shape::line(pts, outline));
                    } else if let Some(p) = pts.first() {
                        painter.circle_stroke(*p, 5.0, outline);
                    }
                }
            }
        }
        Annotation::Eraser { area } => match area {
            EffectArea::Rect(rect) => {
                let r = egui::Rect::from_min_size(
                    egui::pos2(rect.x / scale, rect.y / scale),
                    egui::vec2(rect.w / scale, rect.h / scale),
                );
                painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 55));
                painter.rect_stroke(
                    r,
                    0.0,
                    EguiStroke::new(1.0, Color32::WHITE),
                    StrokeKind::Middle,
                );
            }
            EffectArea::Brush { points, .. } => {
                let pts: Vec<_> = points.iter().map(|p| to_pos(*p, scale)).collect();
                if pts.len() > 1 {
                    painter.add(egui::Shape::line(
                        pts,
                        EguiStroke::new(10.0, Color32::from_rgba_unmultiplied(255, 255, 255, 90)),
                    ));
                }
            }
        },
    }
}

fn draw_filled_head(
    painter: &egui::Painter,
    tip: PointF,
    toward: PointF,
    size: f32,
    concave: bool,
    scale: f32,
    color: Color32,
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
    let mut pts = vec![to_pos(tip, scale), to_pos(left, scale)];
    if concave {
        pts.push(to_pos(
            PointF {
                x: tip.x - ux * size * 0.93,
                y: tip.y - uy * size * 0.93,
            },
            scale,
        ));
    }
    pts.push(to_pos(right, scale));
    painter.add(egui::Shape::convex_polygon(pts, color, EguiStroke::NONE));
}

fn draw_marker(
    painter: &egui::Painter,
    tip: PointF,
    toward: PointF,
    scale: f32,
    size: f32,
    marker: EndMarker,
    stroke: EguiStroke,
) {
    let dx = tip.x - toward.x;
    let dy = tip.y - toward.y;
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let ux = dx / len;
    let uy = dy / len;
    let px = -uy;
    let py = ux;
    let tip = to_pos(tip, scale);
    match marker {
        EndMarker::None => {}
        EndMarker::Arrow => {
            let a = egui::pos2(
                (tip.x - (ux - px * 0.45) * size).max(-10_000.0),
                (tip.y - (uy - py * 0.45) * size).max(-10_000.0),
            );
            let b = egui::pos2(
                tip.x - (ux + px * 0.45) * size,
                tip.y - (uy + py * 0.45) * size,
            );
            painter.line_segment([tip, a], stroke);
            painter.line_segment([tip, b], stroke);
        }
        EndMarker::Dot => {
            painter.circle_filled(tip, (size * 0.22).max(2.0), stroke.color);
        }
        EndMarker::Diamond => {
            let long = size * 0.45;
            let wide = size * 0.28;
            let center = egui::pos2(tip.x - ux * long, tip.y - uy * long);
            painter.add(egui::Shape::closed_line(
                vec![
                    center,
                    tip,
                    egui::pos2(
                        tip.x - ux * long * 0.5 - px * wide,
                        tip.y - uy * long * 0.5 - py * wide,
                    ),
                    egui::pos2(
                        tip.x - ux * long * 0.5 - px * wide,
                        tip.y - uy * long * 0.5 - py * wide,
                    ),
                    egui::pos2(
                        tip.x - ux * long * 0.5 + px * wide,
                        tip.y - uy * long * 0.5 + py * wide,
                    ),
                ],
                stroke,
            ));
        }
        EndMarker::Slash => {
            painter.line_segment(
                [
                    egui::pos2(tip.x - px * size * 0.45, tip.y - py * size * 0.45),
                    egui::pos2(tip.x + px * size * 0.45, tip.y + py * size * 0.45),
                ],
                stroke,
            );
        }
        EndMarker::Cross => {
            painter.line_segment(
                [
                    egui::pos2(tip.x - px * size * 0.35, tip.y - py * size * 0.35),
                    egui::pos2(tip.x + px * size * 0.35, tip.y + py * size * 0.35),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(tip.x - ux * size * 0.3, tip.y - uy * size * 0.3),
                    egui::pos2(tip.x + ux * size * 0.15, tip.y + uy * size * 0.15),
                ],
                stroke,
            );
        }
    }
}

#[expect(clippy::too_many_arguments, reason = "ellipse/rect style tuple")]
fn geometry_points(
    rect: RectF,
    shape: GeometryShape,
    corner: f32,
    start_deg: f32,
    sweep_deg: f32,
    inner: f32,
    rotation: f32,
    scale: f32,
) -> Vec<egui::Pos2> {
    let center = rect_center(rect);
    let mut points = Vec::new();
    match shape {
        GeometryShape::Rect => {
            let r = corner.clamp(0.0, rect.w.min(rect.h) * 0.5);
            if r <= 0.5 {
                for (x, y) in [
                    (rect.x, rect.y),
                    (rect.right(), rect.y),
                    (rect.right(), rect.bottom()),
                    (rect.x, rect.bottom()),
                ] {
                    points.push(rotate_point(PointF { x, y }, center, rotation));
                }
            } else {
                let steps = 6;
                for (cx, cy, start) in [
                    (rect.right() - r, rect.y + r, -90.0f32),
                    (rect.right() - r, rect.bottom() - r, 0.0),
                    (rect.x + r, rect.bottom() - r, 90.0),
                    (rect.x + r, rect.y + r, 180.0),
                ] {
                    for i in 0..=steps {
                        let angle = (start + 90.0 * i as f32 / steps as f32).to_radians();
                        points.push(rotate_point(
                            PointF {
                                x: cx + r * angle.cos(),
                                y: cy + r * angle.sin(),
                            },
                            center,
                            rotation,
                        ));
                    }
                }
            }
        }
        GeometryShape::Ellipse => {
            let full = sweep_deg.abs() >= 359.9 && inner <= 0.001;
            let rx = rect.w * 0.5;
            let ry = rect.h * 0.5;
            if full {
                for i in 0..72 {
                    let a = i as f32 / 72.0 * std::f32::consts::TAU;
                    points.push(rotate_point(
                        PointF {
                            x: center.x + rx * a.cos(),
                            y: center.y + ry * a.sin(),
                        },
                        center,
                        rotation,
                    ));
                }
            } else {
                let sweep = sweep_deg.clamp(-360.0, 360.0);
                let steps = ((sweep.abs() / 5.0).ceil() as usize).max(2);
                let start = start_deg.to_radians();
                let delta = sweep.to_radians();
                for i in 0..=steps {
                    let a = start + delta * i as f32 / steps as f32;
                    points.push(rotate_point(
                        PointF {
                            x: center.x + rx * a.cos(),
                            y: center.y + ry * a.sin(),
                        },
                        center,
                        rotation,
                    ));
                }
                if inner > 0.001 {
                    for i in (0..=steps).rev() {
                        let a = start + delta * i as f32 / steps as f32;
                        points.push(rotate_point(
                            PointF {
                                x: center.x + rx * inner * a.cos(),
                                y: center.y + ry * inner * a.sin(),
                            },
                            center,
                            rotation,
                        ));
                    }
                } else {
                    points.push(rotate_point(center, center, rotation));
                }
            }
        }
    }
    points.into_iter().map(|p| to_pos(p, scale)).collect()
}

pub(super) fn tone_slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    tip: &str,
    decimals: usize,
) -> bool {
    ui.add(
        egui::Slider::new(value, range)
            .text(label)
            .fixed_decimals(decimals)
            // Without this, egui writes the rounded display value back to the
            // setting every frame, silently losing precision and marking the
            // tone map dirty just by opening the panel.
            .clamping(egui::SliderClamping::Never),
    )
    .on_hover_text(tip)
    .changed()
}

/// Live HDR -> SDR curve editor. The frozen screenshot behind the panel is the
/// preview: every slider re-runs the same pass on the whole screen.
pub(super) fn tone_panel(
    ctx: &egui::Context,
    tone: &mut ToneMapSettings,
    defaults: &ToneMapSettings,
    tone_map: &mut ToneMapUi,
    changed: &mut bool,
) -> Option<egui::Rect> {
    let screen = ctx.content_rect().size();
    let width = 360.0f32.min((screen.x - 32.0).max(280.0));

    crate::overlay_window(iris_i18n::t("HDR → SDR curve"))
        .collapsible(false)
        .resizable(false)
        .default_pos(egui::pos2((screen.x - width - 16.0).max(16.0), 16.0))
        .default_width(width)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(iris_i18n::t(
                    "Dragging a slider re-maps the entire screenshot live; reference images moved to the settings page.",
                ))
                .size(11.0)
                .color(Color32::from_gray(150)),
            );
            ui.separator();

            let mut dirty = false;
            dirty |= tone_slider(
                ui,
                iris_i18n::t("Paper white (nits)"),
                &mut tone.paper_white_nits,
                80.0..=600.0,
                iris_i18n::t("HDR luminance mapped to SDR white. Defaults to the system SDR white point so desktop pixels stay unchanged."),
                0,
            );
            dirty |= tone_slider(
                ui,
                iris_i18n::t("Peak (nits)"),
                &mut tone.peak_nits,
                200.0..=4_000.0,
                iris_i18n::t("Upper limit for highlight shoulder compression; higher preserves more highlight gradation."),
                0,
            );
            dirty |= tone_slider(
                ui,
                iris_i18n::t("Exposure"),
                &mut tone.exposure,
                0.1..=4.0,
                iris_i18n::t("Linear gain before mapping. Below 1 darkens, above 1 brightens."),
                2,
            );
            ui.separator();
            dirty |= tone_slider(
                ui,
                iris_i18n::t("Highlight knee"),
                &mut tone.knee,
                0.3..=1.0,
                iris_i18n::t("1.0 = default: no roll-off, paper white stays pure white, and extreme highlights clip hard. Lower values start roll-off before 1.0 to preserve highlights, but paper white (desktop white) falls slightly below #FFFFFF."),
                2,
            );
            dirty |= tone_slider(
                ui,
                iris_i18n::t("Shoulder softness"),
                &mut tone.shoulder,
                0.05..=2.0,
                iris_i18n::t("Softness of the highlight transition: higher is softer with more gradation; lower approaches a hard clip."),
                2,
            );
            ui.separator();
            dirty |= tone_slider(
                ui,
                iris_i18n::t("Shadow toe"),
                &mut tone.toe,
                -0.5..=1.0,
                iris_i18n::t("Encoded-domain shadow gamma: positive darkens shadows, negative brightens them; 0 = no change, values above 0.25 have no effect."),
                2,
            );
            dirty |= tone_slider(
                ui,
                iris_i18n::t("Contrast"),
                &mut tone.contrast,
                -1.0..=1.0,
                iris_i18n::t("S-curve around mid-grey: positive is stronger, negative is flatter; endpoints (black/white) stay fixed."),
                2,
            );

            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .button(iris_i18n::t("Save"))
                    .on_hover_text(iris_i18n::t("Save the current curve to the tonemap directory"))
                    .clicked()
                {
                    tone_map.input_open = true;
                    tone_map.focus = true;
                    tone_map.status.clear();
                }
                if ui
                    .button(iris_i18n::t("Load"))
                    .on_hover_text(iris_i18n::t("List curves in the tonemap directory"))
                    .clicked()
                {
                    tone_map.list_open = true;
                    tone_map.input_open = false;
                    tone_map.entries = iris_core::color::list_tone_maps();
                    tone_map.status.clear();
                    log::debug!("tone map list: {} entries", tone_map.entries.len());
                }
                if ui
                    .button(iris_i18n::t("Reset"))
                    .on_hover_text(iris_i18n::t("Restore the app curve (tonemap\\app.json)"))
                    .clicked()
                {
                    *tone = *defaults;
                    dirty = true;
                    tone_map.status = iris_i18n::t("Reset to the app curve").into();
                }
                ui.label(
                    RichText::new(iris_i18n::tf(
                        "White = {white} nits · ×{ratio}",
                        &[
                            ("white", &format!("{:.0}", tone.paper_white_nits)),
                            ("ratio", &format!("{:.2}", tone.peak_ratio())),
                        ],
                    ))
                    .size(11.0)
                    .color(Color32::from_gray(150)),
                );
            });

            if tone_map.input_open {
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut tone_map.name)
                            .hint_text(iris_i18n::t("Preset name"))
                            .desired_width(150.0),
                    );
                    if tone_map.focus {
                        edit.request_focus();
                        tone_map.focus = false;
                    }
                    let submitted = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button(iris_i18n::t("OK")).clicked() || submitted {
                        match iris_core::color::save_tone_map(&tone_map.name, tone) {
                            Ok(path) => {
                                tone_map.status = iris_i18n::tf(
                                    "Saved preset: {path}",
                                    &[("path", &path.display().to_string())],
                                );
                                if tone_map.list_open {
                                    tone_map.entries = iris_core::color::list_tone_maps();
                                }
                            }
                            Err(err) => {
                                tone_map.status = iris_i18n::tf(
                                    "Save failed: {err}",
                                    &[("err", &err)],
                                );
                            }
                        }
                        tone_map.input_open = false;
                    }
                    if ui.button(iris_i18n::t("Cancel")).clicked() {
                        tone_map.input_open = false;
                    }
                });
            }

            if tone_map.list_open {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(iris_i18n::t("Load preset"));
                    if ui.small_button(iris_i18n::t("Refresh")).clicked() {
                        tone_map.entries = iris_core::color::list_tone_maps();
                    }
                    if ui.small_button(iris_i18n::t("Cancel")).clicked() {
                        tone_map.list_open = false;
                    }
                });
                if tone_map.entries.is_empty() {
                    ui.label(
                        RichText::new(iris_i18n::t("The tonemap directory is empty"))
                            .size(11.0)
                            .color(Color32::from_gray(160)),
                    );
                } else {
                    let mut picked: Option<std::path::PathBuf> = None;
                    egui::ScrollArea::vertical()
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for path in &tone_map.entries {
                                let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
                                    continue;
                                };
                                let name = file.strip_suffix(".json").unwrap_or(file);
                                let label = if file == iris_core::APP_TONEMAP_FILE {
                                    iris_i18n::tf(
                                        "{name} (app default)",
                                        &[("name", name)],
                                    )
                                } else {
                                    name.to_string()
                                };
                                if ui.selectable_label(false, label).clicked() {
                                    picked = Some(path.clone());
                                }
                            }
                        });
                    if let Some(path) = picked {
                        match iris_core::color::load_tone_map(&path, *defaults) {
                            Ok(settings) => {
                                *tone = settings;
                                dirty = true;
                                tone_map.status = iris_i18n::tf(
                                    "Loaded preset: {path}",
                                    &[(
                                        "path",
                                        &path
                                            .file_name()
                                            .map(|name| name.to_string_lossy().into_owned())
                                            .unwrap_or_default(),
                                    )],
                                );
                            }
                            Err(err) => {
                                tone_map.status = iris_i18n::tf(
                                    "Load failed: {err}",
                                    &[("err", &err)],
                                );
                            }
                        }
                        tone_map.list_open = false;
                    }
                }
            }

            if !tone_map.status.is_empty() {
                ui.label(
                    RichText::new(&tone_map.status)
                        .size(11.0)
                        .color(Color32::from_gray(175)),
                );
            }

            if dirty {
                *changed = true;
            }
        })
        .map(|response| response.response.rect)
}

fn with_shortcut(base: &str, binding: &Hotkey) -> String {
    if binding.is_bound() {
        iris_i18n::tf(
            "{base} ({binding})",
            &[("base", base), ("binding", &binding.label())],
        )
    } else {
        base.to_string()
    }
}

fn tool_icon(tool: Tool) -> iris_fonts::icons::Icon {
    use iris_fonts::icons::Icon;
    match tool {
        Tool::Select => Icon::Pointer,
        Tool::Rect => Icon::Rectangle,
        Tool::Ellipse => Icon::Oval,
        Tool::Spotlight => Icon::Bulb,
        Tool::Arrow => Icon::ArrowUpRight,
        Tool::Polyline => Icon::VectorBezier,
        Tool::Pen => Icon::Pencil,
        Tool::Highlighter => Icon::Highlight,
        Tool::Text => Icon::LetterT,
        Tool::Number => Icon::ListNumbers,
        Tool::Mosaic => Icon::Texture,
        Tool::Blur => Icon::Blur,
        Tool::Eraser => Icon::Eraser,
        Tool::Ocr => Icon::TextRecognition,
    }
}

fn icon_rich(icon: iris_fonts::icons::Icon, size: f32) -> RichText {
    RichText::new(icon.glyph().to_string()).font(FontId::new(size, iris_fonts::icons::family()))
}

fn icon_button(ui: &mut egui::Ui, icon: iris_fonts::icons::Icon, selected: bool) -> egui::Response {
    ui.add_sized(
        [32.0, 32.0],
        egui::Button::new(icon_rich(icon, 18.0)).selected(selected),
    )
}

const TOOL_MENU_CORNER: f32 = 12.0;

fn tool_menu_corner_rect(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(
            rect.right() - TOOL_MENU_CORNER,
            rect.bottom() - TOOL_MENU_CORNER,
        ),
        rect.max,
    )
}

/// Tool button with a small dropdown badge in its bottom-right corner.
fn tool_menu_button(
    ui: &mut egui::Ui,
    icon: iris_fonts::icons::Icon,
    selected: bool,
    has_menu: bool,
) -> egui::Response {
    let response = icon_button(ui, icon, selected);
    if has_menu {
        let color = if selected || response.hovered() {
            Color32::WHITE
        } else {
            Color32::from_gray(170)
        };
        ui.painter().text(
            egui::pos2(response.rect.right() - 3.0, response.rect.bottom() - 1.0),
            egui::Align2::RIGHT_BOTTOM,
            iris_fonts::icons::Icon::ChevronDown.glyph().to_string(),
            FontId::new(8.0, iris_fonts::icons::family()),
            color,
        );
    }
    response
}

fn icon_menu_text(
    ui: &egui::Ui,
    icon: iris_fonts::icons::Icon,
    text: &str,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &icon.glyph().to_string(),
        0.0,
        egui::TextFormat {
            font_id: FontId::new(14.0, iris_fonts::icons::family()),
            color: Color32::PLACEHOLDER,
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    job.append(
        text,
        6.0,
        egui::TextFormat {
            font_id: egui::TextStyle::Button.resolve(ui.style()),
            color: Color32::PLACEHOLDER,
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    job
}

/// One row of primary tool buttons plus their secondary menus.
#[expect(
    clippy::too_many_arguments,
    reason = "single toolbar pass over shared state"
)]
pub(super) fn toolbar(
    ctx: &egui::Context,
    ui_state: &mut UiState,
    selection: Option<RectF>,
    scale: f32,
    screen_pts: egui::Vec2,
    show_tone_panel: Option<&mut bool>,
    can_undo: bool,
    can_redo: bool,
    number_next: &mut u32,
    shortcuts: &ShotShortcuts,
) -> ToolbarResponse {
    let mut response = ToolbarResponse::default();
    let Some(selection) = selection else {
        return response;
    };
    if ui_state.font_families.is_empty() && ui_state.tool == Tool::Text {
        ui_state.font_families = iris_core::mask::font_families();
    }

    let ocr_mode = ui_state.tool == Tool::Ocr;
    let has_style = !matches!(ui_state.tool, Tool::Select | Tool::Ocr);
    let x = (selection.x / scale).clamp(8.0, (screen_pts.x - 8.0).max(8.0));
    let gap = 8.0;
    let edge_margin = 8.0;
    let toolbar_height_guess = if has_style { 118.0 } else { 60.0 };
    // Never under-estimate the height across style-row transitions.
    let toolbar_height = ui_state.toolbar_rect.map_or(toolbar_height_guess, |rect| {
        rect.height().max(toolbar_height_guess)
    });
    let selection_top = selection.y / scale;
    let selection_bottom = selection.bottom() / scale;
    let below_y = selection_bottom + gap;
    let above_y = selection_top - gap - toolbar_height;
    let max_y = (screen_pts.y - edge_margin - toolbar_height).max(edge_margin);
    let y = if below_y + toolbar_height <= screen_pts.y - edge_margin {
        below_y
    } else if above_y >= edge_margin {
        above_y
    } else {
        // Neither side of the selection fits fully; prefer the side with more room.
        let below_space = (screen_pts.y - edge_margin - below_y).max(0.0);
        let above_space = (selection_top - gap - edge_margin).max(0.0);
        if below_space >= above_space {
            below_y.min(max_y)
        } else {
            above_y.max(edge_margin)
        }
    };
    let y = y.clamp(edge_margin, max_y);
    let pos = egui::pos2(x, y);

    let area = egui::Area::new(ui_state.toolbar_id)
        .order(egui::Order::Foreground)
        .fixed_pos(pos);
    let response_rect = area.show(ctx, |ui| {
        egui::Frame::NONE
            .fill(Color32::from_rgba_premultiplied(28, 28, 30, 238))
            .stroke(EguiStroke::new(1.0, Color32::from_gray(70)))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
                    ui.horizontal(|ui| {
                        let mut chosen: Option<Tool> = None;
                        let privacy_tool = if matches!(ui_state.tool, Tool::Mosaic | Tool::Blur) {
                            ui_state.tool
                        } else {
                            ui_state.last_privacy
                        };
                        let groups = [
                            (Tool::Select, &[][..]),
                            (ui_state.last_geometry, &GEOMETRY_MEMBERS[..]),
                            (ui_state.last_arrow, &ARROW_MEMBERS[..]),
                            (ui_state.last_pencil, &PENCIL_MEMBERS[..]),
                            (Tool::Text, &[][..]),
                            (Tool::Number, &[][..]),
                            (privacy_tool, &PRIVACY_MEMBERS[..]),
                            (Tool::Eraser, &[][..]),
                        ];
                        for (primary, members) in groups {
                            let active = ui_state.tool == primary;
                            let selected = ui_state.tool.group() == primary.group();
                            let has_menu = !members.is_empty();
                            let button_response =
                                tool_menu_button(ui, tool_icon(primary), selected, has_menu)
                                    .on_hover_text(primary.tip(shortcuts));
                            let corner_clicked = button_response.clicked()
                                && button_response.interact_pointer_pos().is_some_and(|pos| {
                                    tool_menu_corner_rect(button_response.rect).contains(pos)
                                });
                            if has_menu {
                                let open = if corner_clicked || button_response.secondary_clicked()
                                {
                                    Some(egui::SetOpenCommand::Toggle)
                                } else if button_response.clicked() {
                                    Some(egui::SetOpenCommand::Bool(false))
                                } else {
                                    None
                                };
                                egui::Popup::menu(&button_response)
                                    .open_memory(open)
                                    .show(|ui| {
                                        response.menu_rect = Some(ui.min_rect());
                                        for &tool in members {
                                            let tip = tool.tip(shortcuts);
                                            if ui
                                                .selectable_label(
                                                    ui_state.tool == tool,
                                                    icon_menu_text(ui, tool_icon(tool), &tip),
                                                )
                                                .clicked()
                                            {
                                                chosen = Some(tool);
                                                ui.close();
                                            }
                                        }
                                    });
                            }
                            if button_response.clicked() && !corner_clicked {
                                // Clicking the active tool again exits to select.
                                chosen = Some(if active { Tool::Select } else { primary });
                            }
                        }
                        if let Some(tool) = chosen {
                            match tool {
                                Tool::Mosaic => ui_state.mosaic_mode = MosaicMode::Mosaic,
                                Tool::Blur => ui_state.mosaic_mode = MosaicMode::Blur,
                                _ => {}
                            }
                            ui_state.select_tool(tool);
                        }
                        ui.separator();
                        let undo = ui
                            .add_enabled_ui(can_undo, |ui| {
                                icon_button(ui, iris_fonts::icons::Icon::ArrowBackUp, false)
                            })
                            .inner
                            .on_hover_text(with_shortcut(
                                iris_i18n::t("Undo"),
                                shortcuts.get(ShotShortcutId::Undo),
                            ));
                        if undo.clicked() {
                            response.undo = true;
                        }
                        let redo = ui
                            .add_enabled_ui(can_redo, |ui| {
                                icon_button(ui, iris_fonts::icons::Icon::ArrowForwardUp, false)
                            })
                            .inner
                            .on_hover_text(with_shortcut(
                                iris_i18n::t("Redo"),
                                shortcuts.get(ShotShortcutId::Redo),
                            ));
                        if redo.clicked() {
                            response.redo = true;
                        }
                        if icon_button(ui, iris_fonts::icons::Icon::Trash, false)
                            .on_hover_text(with_shortcut(
                                iris_i18n::t("Clear all annotations"),
                                shortcuts.get(ShotShortcutId::Clear),
                            ))
                            .clicked()
                        {
                            response.clear = true;
                        }
                        ui.separator();
                        if let Some(open) = show_tone_panel {
                            let label = with_shortcut(
                                iris_i18n::t("HDR → SDR curve"),
                                shortcuts.get(ShotShortcutId::HdrCurve),
                            );
                            let button = icon_button(
                                ui,
                                iris_fonts::icons::Icon::AdjustmentsHorizontal,
                                *open,
                            )
                            .on_hover_text(iris_i18n::tf(
                                "{label}: live preview",
                                &[("label", &label)],
                            ));
                            if button.clicked() {
                                *open = !*open;
                            }
                        }
                        let ocr_base = if ocr_mode {
                            iris_i18n::t("Exit OCR")
                        } else {
                            iris_i18n::t("Recognize text")
                        };
                        let ocr_tip = with_shortcut(ocr_base, shortcuts.get(ShotShortcutId::Ocr));
                        if icon_button(ui, iris_fonts::icons::Icon::TextRecognition, ocr_mode)
                            .on_hover_text(ocr_tip)
                            .clicked()
                        {
                            response.ocr = true;
                        }
                        if icon_button(ui, iris_fonts::icons::Icon::Pin, false)
                            .on_hover_text(with_shortcut(
                                iris_i18n::t("Pin the selection to the screen"),
                                shortcuts.get(ShotShortcutId::Pin),
                            ))
                            .clicked()
                        {
                            response.pin = true;
                        }
                        if icon_button(ui, iris_fonts::icons::Icon::Copy, false)
                            .on_hover_text(with_shortcut(
                                iris_i18n::t("Copy image"),
                                shortcuts.get(ShotShortcutId::Copy),
                            ))
                            .clicked()
                        {
                            response.copy = true;
                        }
                        let save_response =
                            tool_menu_button(ui, iris_fonts::icons::Icon::DeviceFloppy, false, true)
                                .on_hover_text(with_shortcut(
                                    iris_i18n::t("Save and exit"),
                                    shortcuts.get(ShotShortcutId::Save),
                                ));
                        let save_corner_clicked = save_response.clicked()
                            && save_response.interact_pointer_pos().is_some_and(|pos| {
                                tool_menu_corner_rect(save_response.rect).contains(pos)
                            });
                        let save_menu_open =
                            if save_corner_clicked || save_response.secondary_clicked() {
                                Some(egui::SetOpenCommand::Toggle)
                            } else if save_response.clicked() {
                                Some(egui::SetOpenCommand::Bool(false))
                            } else {
                                None
                            };
                        egui::Popup::menu(&save_response)
                            .open_memory(save_menu_open)
                            .show(|ui| {
                                response.menu_rect = Some(ui.min_rect());
                                for format in SaveFormat::ALL {
                                    if ui
                                        .button(crate::save_dialog::format_menu_label(format))
                                        .clicked()
                                    {
                                        response.save_format = Some(format);
                                        ui.close();
                                    }
                                }
                            });
                        if save_response.clicked() && !save_corner_clicked {
                            response.save = true;
                        }
                        if icon_button(ui, iris_fonts::icons::Icon::Bolt, false)
                            .on_hover_text(with_shortcut(
                                iris_i18n::t("Quick save and exit"),
                                shortcuts.get(ShotShortcutId::QuickSave),
                            ))
                            .clicked()
                        {
                            response.quick_save = true;
                        }
                        ui.separator();
                        if icon_button(ui, iris_fonts::icons::Icon::X, false)
                            .on_hover_text(with_shortcut(
                                iris_i18n::t("Close"),
                                shortcuts.get(ShotShortcutId::Cancel),
                            ))
                            .clicked()
                        {
                            response.close = true;
                        }
                    });

                    if has_style {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 3.0);
                            ui.spacing_mut().slider_width = 74.0;
                            match ui_state.tool {
                                Tool::Rect | Tool::Ellipse => {
                                    response.style_changed |= shape_combo(ui, ui_state);
                                    if ui
                                        .checkbox(
                                            &mut ui_state.fill,
                                            iris_i18n::t("Fill"),
                                        )
                                        .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    response.style_changed |= line_combo(ui, ui_state);
                                    response.style_changed |= width_slider(ui, ui_state);
                                    response.style_changed |= corner_slider(
                                        ui,
                                        ui_state,
                                        iris_i18n::t("Corner radius"),
                                    );
                                    response.style_changed |= opacity_slider(ui, ui_state);
                                    response.style_changed |= color_row(ui, ui_state);
                                }
                                Tool::Spotlight => {
                                    response.style_changed |= spotlight_shape(ui, ui_state);
                                    response.style_changed |= corner_slider(
                                        ui,
                                        ui_state,
                                        iris_i18n::t("Corner radius"),
                                    );
                                    response.style_changed |= opacity_slider(ui, ui_state);
                                    if ui
                                        .checkbox(
                                            &mut ui_state.spotlight_stroke,
                                            iris_i18n::t("Stroke"),
                                        )
                                        .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    if ui_state.spotlight_stroke {
                                        response.style_changed |= width_slider(ui, ui_state);
                                        response.style_changed |= color_row(ui, ui_state);
                                    }
                                }
                                Tool::Arrow => {
                                    response.style_changed |= arrow_kind_combo(ui, ui_state);
                                    if ui_state.arrow_kind.supports_double()
                                        && ui
                                            .checkbox(
                                                &mut ui_state.arrow_double,
                                                iris_i18n::t("Double"),
                                            )
                                            .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    response.style_changed |= line_combo(ui, ui_state);
                                    response.style_changed |= width_slider(ui, ui_state);
                                    response.style_changed |= opacity_slider(ui, ui_state);
                                    response.style_changed |= color_row(ui, ui_state);
                                }
                                Tool::Polyline => {
                                    if ui
                                        .checkbox(
                                            &mut ui_state.polyline_curve,
                                            iris_i18n::t("Curve"),
                                        )
                                        .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    if ui
                                        .checkbox(
                                            &mut ui_state.polyline_fill,
                                            iris_i18n::t("Fill"),
                                        )
                                        .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    response.style_changed |= line_combo(ui, ui_state);
                                    response.style_changed |= width_slider(ui, ui_state);
                                    response.style_changed |= opacity_slider(ui, ui_state);
                                    response.style_changed |= end_combo(ui, ui_state);
                                    response.style_changed |= color_row(ui, ui_state);
                                }
                                Tool::Pen => {
                                    response.style_changed |= line_combo(ui, ui_state);
                                    response.style_changed |= width_slider(ui, ui_state);
                                    response.style_changed |= opacity_slider(ui, ui_state);
                                    if ui
                                        .checkbox(
                                            &mut ui_state.smooth_pen,
                                            iris_i18n::t("Smooth strokes"),
                                        )
                                        .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    response.style_changed |= color_row(ui, ui_state);
                                }
                                Tool::Highlighter => {
                                    let mut line = ui_state.highlight_mode == HighlighterMode::Line;
                                    if ui
                                        .selectable_label(
                                            line,
                                            iris_i18n::t("Straight line"),
                                        )
                                        .clicked()
                                        && !line
                                    {
                                        ui_state.highlight_mode = HighlighterMode::Line;
                                        response.style_changed = true;
                                    }
                                    line = ui_state.highlight_mode == HighlighterMode::Line;
                                    if ui
                                        .selectable_label(
                                            !line,
                                            iris_i18n::t("Rectangle"),
                                        )
                                        .clicked()
                                        && line
                                    {
                                        ui_state.highlight_mode = HighlighterMode::Rect;
                                        response.style_changed = true;
                                    }
                                    response.style_changed |= width_slider(ui, ui_state);
                                    response.style_changed |= opacity_slider(ui, ui_state);
                                    response.style_changed |= blend_combo(ui, ui_state);
                                    ui.checkbox(
                                        &mut ui_state.highlight_snap,
                                        iris_i18n::t("8-way snap"),
                                    )
                                    .on_hover_text(iris_i18n::t(
                                        "Snap horizontally, vertically or at 45° unless Shift is held",
                                    ));
                                    response.style_changed |= color_row(ui, ui_state);
                                }
                                Tool::Text => {
                                    if ui.toggle_value(&mut ui_state.text_bold, "B").changed() {
                                        response.style_changed = true;
                                    }
                                    if ui.toggle_value(&mut ui_state.text_italic, "I").changed() {
                                        response.style_changed = true;
                                    }
                                    if ui
                                        .toggle_value(
                                            &mut ui_state.text_outline,
                                            iris_i18n::t("Stroke"),
                                        )
                                        .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    if ui_state.text_outline {
                                        response.style_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut ui_state.text_outline_px,
                                                    1.0..=12.0,
                                                )
                                                .text(iris_i18n::t("Stroke width"))
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    }
                                    if ui
                                        .toggle_value(
                                            &mut ui_state.text_background,
                                            iris_i18n::t("Background"),
                                        )
                                        .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    if ui_state.text_background {
                                        response.style_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut ui_state.text_bg_opacity,
                                                    0.05..=1.0,
                                                )
                                                .text(iris_i18n::t("BG opacity"))
                                                .fixed_decimals(2),
                                            )
                                            .changed();
                                        response.style_changed |=
                                            corner_slider(
                                                ui,
                                                ui_state,
                                                iris_i18n::t("BG radius"),
                                            );
                                        response.style_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut ui_state.text_bg_padding,
                                                    0.0..=24.0,
                                                )
                                                .text(iris_i18n::t("Padding"))
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    }
                                    if ui
                                        .button(iris_i18n::t("Pointer"))
                                        .on_hover_text(iris_i18n::t(
                                            "Add a pointer arrow to the text",
                                        ))
                                        .clicked()
                                    {
                                        response.pointer_toggle = true;
                                    }
                                    response.style_changed |= font_combo(ui, ui_state);
                                    response.style_changed |= font_slider(ui, ui_state);
                                    response.style_changed |= wrap_combo(ui, ui_state);
                                    response.style_changed |= color_row(ui, ui_state);
                                }
                                Tool::Number => {
                                    response.style_changed |= number_form_combo(ui, ui_state);
                                    response.style_changed |= number_style_combo(ui, ui_state);
                                    response.style_changed |= ui
                                        .add(
                                            egui::Slider::new(
                                                &mut ui_state.number_size,
                                                16.0..=160.0,
                                            )
                                            .text(iris_i18n::t("Size"))
                                            .fixed_decimals(0),
                                        )
                                        .changed();
                                    ui.separator();
                                    ui.label(iris_i18n::t("Next"));
                                    if ui.small_button("−").clicked() {
                                        *number_next = number_next.saturating_sub(1).max(1);
                                    }
                                    ui.label(
                                        RichText::new(ui_state.number_form.format(*number_next))
                                            .strong(),
                                    );
                                    if ui.small_button("+").clicked() {
                                        *number_next = number_next.saturating_add(1);
                                    }
                                    ui.label(RichText::new("(Z/X)").size(10.0));
                                    if ui
                                        .checkbox(
                                            &mut ui_state.number_arrow,
                                            iris_i18n::t("Arrow"),
                                        )
                                        .changed()
                                    {
                                        response.style_changed = true;
                                    }
                                    if ui_state.number_arrow {
                                        response.style_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut ui_state.number_arrow_width,
                                                    1.0..=12.0,
                                                )
                                                .text(iris_i18n::t("Arrow thickness"))
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    }
                                    if ui
                                        .button(iris_i18n::t("Note (A)"))
                                        .on_hover_text(iris_i18n::t(
                                            "Add a note to the number",
                                        ))
                                        .clicked()
                                    {
                                        response.label_request = true;
                                    }
                                    response.style_changed |= color_row(ui, ui_state);
                                }
                                Tool::Mosaic | Tool::Blur => {
                                    if ui
                                        .selectable_label(
                                            !ui_state.mosaic_brush,
                                            iris_i18n::t("Rectangle"),
                                        )
                                        .clicked()
                                        && ui_state.mosaic_brush
                                    {
                                        ui_state.mosaic_brush = false;
                                        response.style_changed = true;
                                    }
                                    if ui
                                        .selectable_label(
                                            ui_state.mosaic_brush,
                                            iris_i18n::t("Brush"),
                                        )
                                        .clicked()
                                        && !ui_state.mosaic_brush
                                    {
                                        ui_state.mosaic_brush = true;
                                        response.style_changed = true;
                                    }
                                    response.style_changed |= mosaic_mode_combo(ui, ui_state);
                                    if ui_state.mosaic_brush {
                                        response.style_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut ui_state.mosaic_brush_px,
                                                    4.0..=128.0,
                                                )
                                                .text(iris_i18n::t("Brush width"))
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    }
                                    if !ui_state.mosaic_brush {
                                        response.style_changed |= corner_slider(
                                            ui,
                                            ui_state,
                                            iris_i18n::t("Corner radius"),
                                        );
                                    }
                                    if ui_state.mosaic_mode != MosaicMode::Solid {
                                        response.style_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut ui_state.mosaic_strength,
                                                    2.0..=48.0,
                                                )
                                                .text(iris_i18n::t("Strength"))
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    } else {
                                        response.style_changed |= color_row(ui, ui_state);
                                    }
                                }
                                Tool::Eraser => {
                                    if ui
                                        .selectable_label(
                                            !ui_state.eraser_rect,
                                            iris_i18n::t("Brush"),
                                        )
                                        .clicked()
                                        && ui_state.eraser_rect
                                    {
                                        ui_state.eraser_rect = false;
                                        response.style_changed = true;
                                    }
                                    if ui
                                        .selectable_label(
                                            ui_state.eraser_rect,
                                            iris_i18n::t("Rectangle"),
                                        )
                                        .clicked()
                                        && !ui_state.eraser_rect
                                    {
                                        ui_state.eraser_rect = true;
                                        response.style_changed = true;
                                    }
                                    if !ui_state.eraser_rect {
                                        response.style_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut ui_state.eraser_px,
                                                    2.0..=96.0,
                                                )
                                                .text(iris_i18n::t("Brush width"))
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    }
                                    if ui.button(iris_i18n::t("Clear all")).clicked() {
                                        response.clear = true;
                                    }
                                }
                                Tool::Select | Tool::Ocr => {}
                            }
                        });
                        let _ = scale;
                    }
                });
            });
    });
    ui_state.toolbar_rect = Some(response_rect.response.rect);
    response
}

fn shape_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    for (tool, label) in [
        (Tool::Rect, iris_i18n::t("Rectangle")),
        (Tool::Ellipse, iris_i18n::t("Ellipse")),
    ] {
        if ui.selectable_label(ui_state.tool == tool, label).clicked() && ui_state.tool != tool {
            ui_state.tool = tool;
            ui_state.last_geometry = tool;
            changed = true;
        }
    }
    changed
}

fn spotlight_shape(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    for (ellipse, label) in [
        (false, iris_i18n::t("Rectangle")),
        (true, iris_i18n::t("Ellipse")),
    ] {
        if ui
            .selectable_label(ui_state.spotlight_ellipse == ellipse, label)
            .clicked()
            && ui_state.spotlight_ellipse != ellipse
        {
            ui_state.spotlight_ellipse = ellipse;
            changed = true;
        }
    }
    changed
}

fn line_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("line-style")
        .selected_text(ui_state.line_style.label())
        .width(78.0)
        .show_ui(ui, |ui| {
            for style in LineStyle::ALL {
                if ui
                    .selectable_value(&mut ui_state.line_style, style, style.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn width_slider(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    ui.add(
        egui::Slider::new(&mut ui_state.stroke_px, 1.0..=64.0)
            .text(iris_i18n::t("Width"))
            .fixed_decimals(0),
    )
    .changed()
}

fn font_slider(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    ui.add(
        egui::Slider::new(&mut ui_state.font_px, 8.0..=200.0)
            .text(iris_i18n::t("Font size"))
            .fixed_decimals(0),
    )
    .changed()
}

fn corner_slider(ui: &mut egui::Ui, ui_state: &mut UiState, label: &str) -> bool {
    ui.add(
        egui::Slider::new(&mut ui_state.corner, 0.0..=120.0)
            .text(label)
            .fixed_decimals(0),
    )
    .changed()
}

fn opacity_slider(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    ui.add(
        egui::Slider::new(&mut ui_state.opacity, 0.05..=1.0)
            .text(iris_i18n::t("Transparency"))
            .fixed_decimals(2),
    )
    .changed()
}

fn color_row(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    for (index, rgb) in COLORS.iter().enumerate() {
        let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        let mut button = egui::Button::new("")
            .min_size(egui::vec2(18.0, 18.0))
            .fill(color);
        if index == ui_state.color_index && !ui_state.custom_active {
            button = button.stroke(EguiStroke::new(2.0, Color32::WHITE));
        }
        if ui.add(button).clicked() {
            ui_state.color_index = index;
            ui_state.custom_active = false;
            changed = true;
        }
    }
    let mut picker =
        egui::Button::new("")
            .min_size(egui::vec2(18.0, 18.0))
            .fill(Color32::from_rgb(
                ui_state.custom_color[0],
                ui_state.custom_color[1],
                ui_state.custom_color[2],
            ));
    if ui_state.custom_active {
        picker = picker.stroke(EguiStroke::new(2.0, Color32::WHITE));
    }
    if ui
        .add(picker)
        .on_hover_text(iris_i18n::t("Custom color"))
        .clicked()
    {
        ui_state.custom_active = true;
        changed = true;
    }
    if ui
        .color_edit_button_srgb(&mut ui_state.custom_color)
        .changed()
    {
        ui_state.custom_active = true;
        changed = true;
    }
    changed
}

fn arrow_kind_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("arrow-kind")
        .selected_text(ui_state.arrow_kind.label_pair(ui_state.arrow_double))
        .width(110.0)
        .show_ui(ui, |ui| {
            for kind in ArrowKind::ALL {
                if ui
                    .selectable_value(&mut ui_state.arrow_kind, kind, kind.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn end_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("start-marker")
        .selected_text(iris_i18n::tf(
            "Start:{label}",
            &[("label", ui_state.start_marker.label())],
        ))
        .width(72.0)
        .show_ui(ui, |ui| {
            for marker in EndMarker::ALL {
                if ui
                    .selectable_value(&mut ui_state.start_marker, marker, marker.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    egui::ComboBox::from_id_salt("end-marker")
        .selected_text(iris_i18n::tf(
            "End:{label}",
            &[("label", ui_state.end_marker.label())],
        ))
        .width(72.0)
        .show_ui(ui, |ui| {
            for marker in EndMarker::ALL {
                if ui
                    .selectable_value(&mut ui_state.end_marker, marker, marker.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn blend_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("hl-blend")
        .selected_text(ui_state.highlight_blend.label())
        .width(84.0)
        .show_ui(ui, |ui| {
            for blend in [HighlighterBlend::Multiply, HighlighterBlend::Translucent] {
                if ui
                    .selectable_value(&mut ui_state.highlight_blend, blend, blend.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn font_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    let selected = ui_state
        .text_family
        .clone()
        .unwrap_or_else(|| iris_i18n::t("System Default").into());
    egui::ComboBox::from_id_salt("font-family")
        .selected_text(selected)
        .width(140.0)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(
                    ui_state.text_family.is_none(),
                    iris_i18n::t("System Default"),
                )
                .clicked()
            {
                ui_state.text_family = None;
                changed = true;
            }
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for family in &ui_state.font_families {
                        if ui
                            .selectable_label(
                                ui_state.text_family.as_deref() == Some(family.as_str()),
                                family,
                            )
                            .clicked()
                        {
                            ui_state.text_family = Some(family.clone());
                            changed = true;
                        }
                    }
                });
        });
    changed
}

fn wrap_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("text-wrap")
        .selected_text(ui_state.text_wrap.label())
        .width(120.0)
        .show_ui(ui, |ui| {
            for wrap in [TextWrap::None, TextWrap::Anywhere, TextWrap::Word] {
                if ui
                    .selectable_value(&mut ui_state.text_wrap, wrap, wrap.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn number_form_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("number-form")
        .selected_text(ui_state.number_form.label())
        .width(100.0)
        .show_ui(ui, |ui| {
            for form in NumberForm::ALL {
                if ui
                    .selectable_value(&mut ui_state.number_form, form, form.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn number_style_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("number-style")
        .selected_text(ui_state.number_style.label())
        .width(100.0)
        .show_ui(ui, |ui| {
            for style in NumberStyle::ALL {
                if ui
                    .selectable_value(&mut ui_state.number_style, style, style.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

fn mosaic_mode_combo(ui: &mut egui::Ui, ui_state: &mut UiState) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt("mosaic-mode")
        .selected_text(ui_state.mosaic_mode.label())
        .width(84.0)
        .show_ui(ui, |ui| {
            for mode in [MosaicMode::Mosaic, MosaicMode::Blur, MosaicMode::Solid] {
                if ui
                    .selectable_value(&mut ui_state.mosaic_mode, mode, mode.label())
                    .changed()
                {
                    changed = true;
                }
            }
        });
    changed
}

pub(super) fn draw_text_editor(
    ctx: &egui::Context,
    editor: &mut TextEditor,
    scale: f32,
) -> egui::Rect {
    let pos = egui::pos2(editor.origin.x / scale, editor.origin.y / scale);
    let font_px = (editor.style.font_px / scale).max(6.0);
    let mut rect = egui::Rect::NOTHING;
    egui::Area::new(egui::Id::unique("text-editor"))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(20, 20, 22, 225))
                .stroke(EguiStroke::new(1.0, Color32::from_rgb(0x0A, 0x84, 0xFF)))
                .corner_radius(3.0)
                .inner_margin(egui::Margin::same(4))
                .show(ui, |ui| {
                    let response = ui.add(
                        egui::TextEdit::multiline(&mut editor.text)
                            .font(FontId::proportional(font_px))
                            .text_color(preview_color(editor.style.color))
                            .desired_width((260.0f32).max(font_px * 4.0))
                            .desired_rows(1),
                    );
                    if editor.focus {
                        response.request_focus();
                        if response.has_focus() {
                            editor.focus = false;
                        }
                    }
                    rect = response.rect;
                });
        });
    rect
}

pub(super) fn prompt_editor(
    ctx: &egui::Context,
    editor: &mut PromptEditor,
) -> (Option<egui::Rect>, PromptAction) {
    let mut action = PromptAction::None;
    let title = match editor.kind {
        PromptKind::ArrowText => iris_i18n::t("Comment text"),
        PromptKind::NumberLabel => iris_i18n::t("Number note"),
    };
    let response = crate::overlay_window(title)
        .collapsible(false)
        .resizable(false)
        .default_width(260.0)
        .show(ctx, |ui| {
            match editor.kind {
                PromptKind::ArrowText => {
                    ui.add(
                        egui::TextEdit::multiline(&mut editor.text)
                            .desired_rows(2)
                            .desired_width(240.0),
                    );
                    ui.horizontal(|ui| {
                        ui.label(iris_i18n::t("Direction"));
                        ui.selectable_value(&mut editor.follow, true, iris_i18n::t("Follow"));
                        ui.selectable_value(&mut editor.follow, false, iris_i18n::t("Horizontal"));
                    });
                    ui.horizontal(|ui| {
                        ui.toggle_value(&mut editor.bold, "B");
                        ui.toggle_value(&mut editor.italic, "I");
                        ui.add(
                            egui::Slider::new(&mut editor.font_px, 8.0..=120.0)
                                .text(iris_i18n::t("Font size"))
                                .fixed_decimals(0),
                        );
                    });
                }
                PromptKind::NumberLabel => {
                    ui.add(egui::TextEdit::singleline(&mut editor.text).desired_width(220.0));
                }
            }
            ui.horizontal(|ui| {
                if ui.button(iris_i18n::t("OK")).clicked() {
                    action = PromptAction::Commit;
                }
                if ui.button(iris_i18n::t("Cancel")).clicked() {
                    action = PromptAction::Cancel;
                }
            });
        });
    let rect = response.map(|r| r.response.rect);
    (rect, action)
}

/// First-close prompt for the shortcut hint card. `Some(true)` disables the
/// card permanently; `Some(false)` closes it only for this shot.
pub(super) fn shortcut_hints_close_confirmation(ctx: &egui::Context) -> Option<bool> {
    let mut result = None;
    crate::overlay_window(iris_i18n::t("Shortcut hint card"))
        .collapsible(false)
        .resizable(false)
        .default_width(320.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.label(iris_i18n::t(
                "Stop showing the shortcut hint card on future screenshots? You can change this later in Settings → Interaction → Screenshot.",
            ));
            ui.horizontal(|ui| {
                if ui.button(iris_i18n::t("Don't show again")).clicked() {
                    result = Some(true);
                }
                if ui.button(iris_i18n::t("Close this time")).clicked() {
                    result = Some(false);
                }
            });
        });
    result
}

/// Confirmation for the destructive "clear all annotations" action.
pub(super) fn clear_confirmation(ctx: &egui::Context) -> Option<bool> {
    let mut result = None;
    crate::overlay_window(iris_i18n::t("Clear all annotations?"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.label(iris_i18n::t(
                "Clear all annotations? This cannot be undone.",
            ));
            ui.horizontal(|ui| {
                if ui.button(iris_i18n::t("Clear")).clicked() {
                    result = Some(true);
                }
                if ui.button(iris_i18n::t("Cancel")).clicked() {
                    result = Some(false);
                }
            });
        });
    result
}

#[cfg(test)]
mod picker_tests {
    use super::*;

    #[test]
    fn curve_button_and_shortcut_hints_follow_each_capture() {
        use iris_fonts::icons::Icon;

        let ctx = egui::Context::default();
        iris_fonts::install(&ctx);
        let screen = egui::vec2(1280.0, 960.0);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            ..Default::default()
        };
        let shortcuts = ShotShortcuts::default();
        let mut ui = UiState::default();
        let mut panel_open = false;
        let mut draw = |hdr: bool| {
            let mut output = ctx.run_pass(raw.clone(), |ctx| {
                register_preview_layer(ctx, screen);
                toolbar(
                    ctx,
                    &mut ui,
                    Some(RectF::new(20.0, 20.0, 300.0, 180.0)),
                    1.0,
                    screen,
                    hdr.then_some(&mut panel_open),
                    false,
                    false,
                    &mut 1,
                    &shortcuts,
                );
                draw_shortcut_hints(ctx, screen, &shortcuts, hdr);
            });
            output.textures_delta.clear();
            output
        };
        // The first pass measures the toolbar. Reuse its state across shots.
        let _ = draw(false);
        for hdr in [false, true, false] {
            let output = draw(hdr);
            let painted = |label: &str| {
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
                })
            };
            assert!(painted(&Icon::TextRecognition.glyph().to_string()));
            assert_eq!(
                painted(&Icon::AdjustmentsHorizontal.glyph().to_string()),
                hdr
            );
            assert_eq!(painted(iris_i18n::t("HDR curve panel")), hdr);
            assert_eq!(painted(iris_i18n::t("Exposure −/+")), hdr);
        }
    }

    #[test]
    fn foreground_dialog_paints_above_registered_preview_layer() {
        let ctx = egui::Context::default();
        let screen = egui::vec2(400.0, 300.0);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            ..Default::default()
        };
        let preview = Color32::from_rgb(255, 0, 0);
        let dialog = Color32::from_rgb(0, 0, 255);
        let draw = |raw: egui::RawInput| {
            let mut output = ctx.run_pass(raw, |ctx| {
                super::register_preview_layer(ctx, screen);
                ctx.layer_painter(super::preview_layer()).rect_filled(
                    ctx.content_rect(),
                    0.0,
                    preview,
                );
                crate::overlay_window("z-order-test")
                    .fade_in(false)
                    .show(ctx, |ui| {
                        ui.painter()
                            .rect_filled(ui.available_rect_before_wrap(), 0.0, dialog);
                    });
            });
            output.textures_delta.clear();
            output
        };
        // First pass sizes the new window; the second one paints it.
        let _ = draw(raw.clone());
        let output = draw(raw);
        let pos = |color: Color32| {
            output.shapes.iter().position(
                |clipped| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.fill == color),
            )
        };
        let preview_pos = pos(preview).expect("preview shape");
        let dialog_pos = pos(dialog).expect("dialog shape");
        assert!(preview_pos < dialog_pos, "dialog must paint above preview");
    }

    #[test]
    fn card_stays_on_screen_and_relative_to_lens_at_every_edge() {
        let screen = egui::vec2(1512.0, 982.0); // 3024x1964 @2x
        let (side, card_w, card_h) = (120.0, 210.0, 120.0);
        for cursor in [
            egui::pos2(400.0, 300.0),
            egui::pos2(1400.0, 900.0), // bottom-right
            egui::pos2(8.0, 8.0),      // top-left
            egui::pos2(700.0, 970.0),  // bottom edge
        ] {
            let (lens, card) = picker_card_layout(cursor, screen, side, card_w, card_h);
            // Card is directly below the lens with a fixed gap — never drifts.
            assert!((card.min.y - lens.max.y - 6.0).abs() < 0.01);
            assert!((card.min.x - lens.min.x).abs() < 0.01);
            // Everything stays inside the screen.
            assert!(lens.min.x >= 0.0 && lens.max.x <= screen.x);
            assert!(card.min.x >= 0.0 && card.max.x <= screen.x);
            assert!(lens.min.y >= 0.0 && lens.max.y <= screen.y);
            assert!(card.min.y >= 0.0 && card.max.y <= screen.y);
            // Text rows (base_y + 34 + 12) stay within the card height.
            assert!(60.0 + 34.0 + 12.0 <= card_h);
        }
    }
}
