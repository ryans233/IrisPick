//! Per-frame egui pass composition and canvas presentation.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OcrMenuAction {
    None,
    Copy,
    SelectAll,
}

impl OverlaySession {
    pub(super) fn render_frame_with_picker(&mut self) -> std::time::Duration {
        self.picker.always_show = self.selection.is_none();
        if self.picker_defer_sample {
            // First frame after show: skip the blocking GPU readback so the
            // captured image presents immediately. render_frame requests a
            // repaint this frame; sampling happens on the next one.
            return self.render_frame();
        }
        self.refresh_picker_patch();
        self.render_frame()
    }

    fn render_frame(&mut self) -> std::time::Duration {
        let hdr = self.frame_is_hdr();
        if std::mem::take(&mut self.tone_dirty) && hdr {
            if let Err(err) = self.renderer.set_tone(self.tone) {
                log::error!("tone map: {err}");
            }
            // The re-tone replaced the composite; replay the annotations.
            self.rebuild_canvas();
        }
        self.refresh_handle_marks();
        let selection = self.selection;
        let ocr_layer = self
            .ocr_selection
            .filter(|rect| selection.is_some_and(|s| s.to_rect_i() == *rect))
            .and(self.ocr_document.as_ref())
            .map(|document| (document, self.ocr_offset));
        let ocr_text_selection = &self.ocr_text;
        let ocr_menu_pos = self.ocr_menu;
        let ocr_menu_can_copy = ocr_layer.is_some_and(|(document, _)| {
            !ocr_text::selected_text(document, ocr_text_selection).is_empty()
        });
        let preview = if selection.is_some() {
            None
        } else {
            self.element_preview
        };
        let draft = self.draft.clone();
        let selected = self
            .selected
            .and_then(|index| self.annotations.get(index))
            .cloned();
        let handles = self.handle_marks.clone();
        let hot_handle = self.hot_handle;
        let polyline_points = self.polyline_points.clone();
        let scale = self.scale();
        let size = self.window.inner_size();
        let screen_pts = egui::vec2(size.width as f32 / scale, size.height as f32 / scale);
        let element = if selection.is_some() {
            None
        } else {
            self.element_result.as_ref()
        };
        let cursor = self.cursor;
        let hot_edge = self.hot_edge();
        let origin = self.monitor_bounds;
        let show_number_preview = self.ui.tool == Tool::Number
            && self.draft.is_none()
            && self.selected.is_none()
            && self.selection.is_some()
            && !self.pointer_over_ui();
        let number_preview = if show_number_preview {
            Some(Annotation::Number {
                center: self.cursor,
                n: self.number_next,
                color: self.ui.current_color(),
                form: self.ui.number_form,
                style: self.ui.number_style,
                size: self.ui.number_size,
                arrow: None,
                arrow_width: self.ui.number_arrow_width,
                label: None,
            })
        } else {
            None
        };
        // Decide the cursor here (before renderer/ui borrows) and declare it
        // to egui inside the pass. egui then owns cursor output, so it cannot
        // override our resize/grab cursor with Default afterwards.
        let over_ui = self.pointer_over_ui();
        let desired_cursor = self.compute_cursor_icon(over_ui);
        let picker_view = self.picker_view(element);
        let tool_before_ui = self.ui.tool;
        let ui = &mut self.ui;
        let tone = &mut self.tone;
        let tone_default = self.tone_default;
        let mut show_panel = hdr && self.show_tone_panel;
        let mut panel_rect = None;
        let mut tone_changed = false;
        let tone_map = &mut self.tone_map;
        let qr_codes = &self.qr_codes;

        let clipboard = self.platform.clipboard.as_ref();
        let mut popup_rect = None;
        let mut ocr_menu_rect = None;
        let mut ocr_menu_action = OcrMenuAction::None;
        let can_undo = !self.history.is_empty();
        let can_redo = !self.redo.is_empty();
        let number_next = &mut self.number_next;
        let text_editor = &mut self.text_editor;
        let prompt = &mut self.prompt;
        let mut text_editor_rect = None;
        let mut prompt_rect = None;
        let mut prompt_action = PromptAction::None;
        let mut clear_confirm = None;
        let confirm_clear = self.confirm_clear;
        let recognition_pending = self.qr_task.is_ongoing() || self.ocr_task.is_some();
        let mut response = ToolbarResponse::default();
        let self_show_hints = self.show_shortcut_hints;
        let self_hint_prompt = self.hint_close_prompt;
        let defer_repaint = self.picker_defer_sample;
        let renderer = &mut self.renderer;
        let popup = &mut self.popup;
        let mut hint_close_rect = None;
        let mut hint_close_result = None;
        let shortcuts = &self.shortcuts;
        let delay = renderer.render_ui(&self.window, &mut |ctx| {
            panels::register_preview_layer(ctx, screen_pts);
            if defer_repaint {
                ctx.request_repaint();
            }
            if let Some(icon) = desired_cursor {
                ctx.set_cursor_icon(icon);
            }
            if let Some(view) = &picker_view {
                panels::draw_color_picker(ctx, view, cursor, scale, screen_pts);
                if view.status.is_some() {
                    ctx.request_repaint_after(Duration::from_millis(200));
                }
            }
            if recognition_pending {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            if selection.is_some() {
                response = toolbar(
                    ctx,
                    ui,
                    selection,
                    scale,
                    screen_pts,
                    hdr.then_some(&mut show_panel),
                    can_undo,
                    can_redo,
                    number_next,
                    shortcuts,
                );
            }
            if show_panel {
                panel_rect = tone_panel(ctx, tone, &tone_default, tone_map, &mut tone_changed);
            }
            if let Some((document, offset)) = ocr_layer {
                ocr_text::paint(ctx, document, offset, ocr_text_selection, scale);
            }
            draw_preview(
                ctx,
                selected.as_ref(),
                &handles,
                hot_handle,
                &polyline_points,
                draft.as_ref(),
                selection,
                preview,
                number_preview.as_ref(),
                scale,
                screen_pts,
                hot_edge,
                origin,
                qr_codes,
            );
            // Paint the card last on the preview layer so annotations, OCR
            // boxes and selection chrome stay beneath it. The preview layer is
            // registered first, so Foreground dialogs and the toolbar still
            // paint above the card.
            if self_show_hints {
                let (_, close) = panels::draw_shortcut_hints(ctx, screen_pts, shortcuts, hdr);
                hint_close_rect = Some(close);
            }
            if let Some(editor) = text_editor.as_mut() {
                text_editor_rect = Some(panels::draw_text_editor(ctx, editor, scale));
            }
            if let Some(editor) = prompt.as_mut() {
                let (rect, action) = prompt_editor(ctx, editor);
                prompt_rect = rect;
                prompt_action = action;
            }
            if confirm_clear {
                clear_confirm = panels::clear_confirmation(ctx);
            }
            // Registered after the toolbar and panels so it stays on top.
            if self_hint_prompt {
                hint_close_result = panels::shortcut_hints_close_confirmation(ctx);
            }
            popup_rect = recognition::result_popup(ctx, popup, clipboard);
            if let (Some(anchor), Some(_)) = (ocr_menu_pos, ocr_layer) {
                let area = egui::Area::new(egui::Id::unique("iris-ocr-text-menu"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(egui::pos2(anchor.x / scale, anchor.y / scale))
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(Color32::from_rgba_premultiplied(28, 28, 30, 244))
                            .stroke(EguiStroke::new(1.0, Color32::from_gray(70)))
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::same(6))
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
                                    let copy = ui.add_enabled(
                                        ocr_menu_can_copy,
                                        egui::Button::new(
                                            RichText::new(iris_i18n::t("Copy")).size(13.0),
                                        )
                                        .min_size(egui::vec2(132.0, 26.0)),
                                    );
                                    if copy.clicked() {
                                        ocr_menu_action = OcrMenuAction::Copy;
                                    }
                                    let all = ui.add(
                                        egui::Button::new(
                                            RichText::new(iris_i18n::t("Select all")).size(13.0),
                                        )
                                        .min_size(egui::vec2(132.0, 26.0)),
                                    );
                                    if all.clicked() {
                                        ocr_menu_action = OcrMenuAction::SelectAll;
                                    }
                                });
                            });
                    });
                ocr_menu_rect = Some(area.response.rect);
            }
        });
        self.hint_close_rect = hint_close_rect;
        if defer_repaint {
            self.picker_defer_sample = false;
        }
        self.popup_rect = popup_rect;
        self.text_editor_rect = text_editor_rect;
        self.prompt_rect = prompt_rect;
        self.ui.menu_rect = response.menu_rect;
        if ocr_layer.is_some() {
            self.ocr_menu_rect = ocr_menu_rect;
        } else {
            self.ocr_menu = None;
            self.ocr_menu_rect = None;
        }
        if let Some(hide_forever) = hint_close_result {
            self.finish_shortcut_hint_close(hide_forever);
        }
        if ocr_menu_action != OcrMenuAction::None {
            self.ocr_menu = None;
            self.ocr_menu_rect = None;
            match ocr_menu_action {
                OcrMenuAction::Copy => {
                    if let Some(text) = self.selected_ocr_text() {
                        match self.platform.clipboard.copy_text(&text) {
                            Ok(()) => {
                                log::info!("copied OCR selection: {} chars", text.chars().count())
                            }
                            Err(err) => log::error!("copy OCR selection: {err}"),
                        }
                    }
                }
                OcrMenuAction::SelectAll => {
                    let active = self
                        .selection
                        .map(|s| s.to_rect_i())
                        .is_some_and(|rect| self.ocr_selection == Some(rect));
                    if active && let Some(document) = self.ocr_document.as_ref() {
                        self.ocr_text.select_all(document);
                    }
                }
                OcrMenuAction::None => {}
            }
            self.window.request_redraw();
        }
        if tool_before_ui == Tool::Ocr && self.ui.tool != Tool::Ocr {
            self.clear_ocr_result();
        }
        if response.ocr {
            if self.ocr_mode() {
                self.exit_ocr_mode();
            } else {
                self.start_ocr();
            }
        }
        if response.pin {
            self.ui.pin_requested = true;
        }
        if response.close {
            self.ui.close_requested = true;
        }
        if response.copy {
            match self.copy_to_clipboard() {
                Ok(()) => self.ui.close_requested = true,
                Err(err) => log::error!("copy: {err}"),
            }
        }
        if let Some(format) = response.save_format {
            match self.save_image_with_format(format) {
                Ok(true) => self.ui.close_requested = true,
                Ok(false) => {}
                Err(err) => log::error!("save: {err}"),
            }
        } else if response.save {
            match self.save_image() {
                Ok(true) => self.ui.close_requested = true,
                Ok(false) => {}
                Err(err) => log::error!("save: {err}"),
            }
        }
        if response.quick_save {
            match self.quick_save_image() {
                Ok(path) => {
                    log::info!("quick save: {}", path.display());
                    self.ui.close_requested = true;
                }
                Err(err) => log::error!("quick save: {err}"),
            }
        }
        if response.undo {
            self.undo();
        }
        if response.redo {
            self.redo();
        }
        if response.clear {
            self.confirm_clear = true;
        }
        if response.label_request
            && let Some(index) = self.selected
            && let Some(Annotation::Number { label, .. }) = self.annotations.get(index)
        {
            self.prompt = Some(PromptEditor::number_label(
                index,
                label.as_ref().map(|l| l.text.clone()).unwrap_or_default(),
            ));
            self.prompt_rect = None;
        }
        if response.pointer_toggle
            && let Some(index) = self.selected
            && let Some(Annotation::Text {
                origin,
                text,
                style,
                pointer,
                ..
            }) = self.annotations.get(index)
        {
            let origin = *origin;
            let next = match pointer {
                Some(_) => None,
                None => {
                    let (w, h) = iris_core::annotation::rough_text_size(text, style.font_px);
                    Some(PointF {
                        x: origin.x + w + 40.0,
                        y: origin.y + h + 40.0,
                    })
                }
            };
            self.push_history();
            if let Some(Annotation::Text { pointer, .. }) = self.annotations.get_mut(index) {
                *pointer = next;
            }
            self.rebuild_canvas();
            self.refresh_handle_marks();
        }
        if response.style_changed
            && let Some(index) = self.selected
        {
            if !self.style_edit_active {
                self.push_history();
                self.style_edit_active = true;
            }
            self.apply_style_to(index);
            if !self.left_down {
                self.style_edit_active = false;
            }
        }
        match prompt_action {
            PromptAction::None => {}
            PromptAction::Cancel => {
                self.prompt = None;
                self.prompt_rect = None;
            }
            PromptAction::Commit => self.commit_prompt(),
        }
        match clear_confirm {
            Some(true) => {
                self.confirm_clear = false;
                self.clear_all();
            }
            Some(false) => self.confirm_clear = false,
            None => {}
        }
        self.show_tone_panel = show_panel;
        self.tone_panel_rect = panel_rect;
        if tone_changed {
            self.tone_dirty = true;
            self.window.request_redraw();
        }
        if self.ui.close_requested {
            return delay;
        }
        match self.renderer.render(selection) {
            Ok(true) => {
                if !self.revealed {
                    if let Some(requested_at) = self.shot_requested_at.take() {
                        log::info!(
                            "screenshot end-to-end: {} ms (request to presented)",
                            requested_at.elapsed().as_millis()
                        );
                    }
                    log::debug!("overlay first frame presented; revealing window");
                    self.platform.window.reveal_overlay(&self.window);
                    self.revealed = true;
                }
                self.occluded_retries = 0;
            }
            Ok(false) => {
                // Surface not ready yet. Wake the event loop even if no input
                // event arrives; otherwise the first frame waits for a mouse move.
                self.occluded_retries = self.occluded_retries.saturating_add(1);
                return std::time::Duration::from_millis(if self.occluded_retries <= 60 {
                    16
                } else {
                    250
                });
            }
            Err(err) => {
                log::error!("render failed: {err}");
                self.render_failed = true;
                self.ui.close_requested = true;
            }
        }

        if self.element_mode {
            delay.min(Duration::from_millis(33))
        } else {
            delay
        }
    }
}
