//! Overlay event routing: keyboard and mouse handling, selection and drag
//! state transitions, element detection requests and QR/OCR result collection.

use super::annotations::snap_angle;
use super::export::AutoSaveTrigger;
use super::*;

impl OverlaySession {
    pub fn handle_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        event: &WindowEvent,
    ) -> OverlayAction {
        self.renderer.on_event(&self.window, event);
        self.poll_element_results();
        self.poll_recognition();
        if self.ui.pin_requested {
            self.ui.pin_requested = false;
            return OverlayAction::Pin;
        }

        match event {
            WindowEvent::CloseRequested => return OverlayAction::Close,
            WindowEvent::ModifiersChanged(modifiers) => {
                let was_active = self.picker.active(self.modifiers.alt_key());
                self.modifiers = modifiers.state();
                self.modifier_sides.clear_released(self.modifiers);
                if was_active != self.picker.active(self.modifiers.alt_key()) {
                    self.picker.patch = None;
                    self.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    self.modifier_sides
                        .update(code, event.state == ElementState::Pressed);
                }
                if event.state == ElementState::Pressed
                    && self.handle_key(&event.logical_key, event.physical_key, event.repeat)
                {
                    self.window.request_redraw();
                    return OverlayAction::Continue;
                }
                self.window.request_redraw();
            }
            WindowEvent::Focused(false) => {
                self.modifier_sides.clear();
                // A release delivered while the window is unfocused can be
                // lost; drop any in-flight selection gesture so a stale resize
                // or drag cannot keep following the cursor afterwards.
                self.left_down = false;
                self.drag_start = None;
                self.resize_drag = None;
                self.move_drag = None;
                self.extend_drag = None;
                self.hover_edge = None;
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = PointF {
                    x: position.x as f32,
                    y: position.y as f32,
                };
                if self.drag_start.is_some()
                    || self.resize_drag.is_some()
                    || self.move_drag.is_some()
                    || self.extend_drag.is_some()
                {
                    self.clear_qr();
                }
                self.on_cursor_moved();
                self.window.request_redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // With no selection, the wheel steps through UI element
                // hierarchy (parent / child) instead of tool settings.
                if self.element_mode && self.selection.is_none() {
                    let steps = match *delta {
                        MouseScrollDelta::LineDelta(_, y) => y,
                        MouseScrollDelta::PixelDelta(p) => p.y as f32,
                    };
                    if steps != 0.0 {
                        let query = if steps > 0.0 {
                            ElementQuery::Parent(self.screen_point())
                        } else {
                            ElementQuery::Child(self.screen_point())
                        };
                        self.request_element(query);
                        self.window.request_redraw();
                        return OverlayAction::Continue;
                    }
                }
                self.on_wheel(*delta);
                self.window.request_redraw();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                if matches!(state, ElementState::Pressed) {
                    // macOS can deliver a second MouseInput Pressed without an
                    // intervening release (for example while a window is being
                    // re-shown). A second button-down while the left button is
                    // already held must not arm a new handle drag; the pending
                    // release finishes the original press.
                    if self.left_down {
                        log::debug!("left press ignored: left button already down");
                        return OverlayAction::Continue;
                    }
                    self.left_down = true;
                    self.on_left_press();
                } else {
                    self.left_down = false;
                    self.on_left_release();
                    self.style_edit_active = false;
                    if self.style_dirty {
                        self.style_dirty = false;
                        self.editing_effect = None;
                        self.rebuild_canvas();
                    }
                }
                self.update_cursor_icon();
                self.window.request_redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                if self.text_editor.is_some()
                    || self.prompt.is_some()
                    || self.confirm_clear
                    || self.hint_close_prompt
                    || self.pointer_over_ui()
                {
                    return OverlayAction::Continue;
                }
                if self.open_ocr_text_menu() {
                    return OverlayAction::Continue;
                }
                if (self.hot_handle == Some(Handle::ArrowCurve)
                    || self.handle_at(self.cursor) == Some(Handle::ArrowCurve))
                    && let Some(index) = self.selected
                {
                    let is_arrow =
                        matches!(self.annotations.get(index), Some(Annotation::Arrow { .. }));
                    if is_arrow {
                        self.push_history();
                        if let Some(Annotation::Arrow { curve, .. }) =
                            self.annotations.get_mut(index)
                        {
                            *curve = 0.0;
                        }
                        self.rebuild_canvas();
                        self.refresh_handle_marks();
                        self.window.request_redraw();
                        return OverlayAction::Continue;
                    }
                }
                if !self.finish_polyline() {
                    if self.selected.is_some() {
                        self.selected = None;
                        self.handle_marks.clear();
                    } else {
                        return self.cancel_or_close();
                    }
                }
                self.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                // A parked overlay keeps a 1x1 egui target after `trim_parked`.
                // A queued redraw must not render into it: egui emits a full-size
                // scissor rect and wgpu rejects it as a fatal validation error.
                // `restart()` restores the target before the next real frame.
                if self.trimmed && !self.active {
                    return OverlayAction::Continue;
                }
                let delay = self.render_frame_with_picker();
                if let Some(action) = self.pending_action.take() {
                    return action;
                }
                if self.ui.close_requested {
                    return OverlayAction::Close;
                }
                let now = Instant::now();
                if delay.is_zero() {
                    self.deadline = None;
                    self.window.request_redraw();
                } else {
                    let deadline = now + delay;
                    self.deadline = Some(deadline);
                    event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
                }
            }
            _ => {}
        }
        OverlayAction::Continue
    }

    /// Returns `true` when the key was fully consumed.
    fn handle_key(&mut self, key: &Key, physical: PhysicalKey, repeat: bool) -> bool {
        let command = command_modifier(self.modifiers);
        let editing = self.text_editor.is_some() || self.prompt.is_some();
        let egui_wants = self.renderer.egui_ctx().egui_wants_keyboard_input();

        if editing && matches!(key, Key::Named(NamedKey::Escape)) {
            if self.text_editor.is_some() {
                self.commit_text_editor();
                return true;
            }
            if self.prompt.is_some() {
                self.prompt = None;
                self.prompt_rect = None;
                return true;
            }
        }

        if !editing && self.matches_shortcut_id(key, physical, ShotShortcutId::Cancel) {
            return self.dispatch_shortcut(ShotShortcutId::Cancel, repeat);
        }

        if self.confirm_clear || self.hint_close_prompt {
            return false;
        }

        if editing {
            if command && let Key::Character(text) = key {
                let lower = text.to_ascii_lowercase();
                if lower == "v" {
                    if let Some(editor) = self.text_editor.as_mut()
                        && let Ok(paste) = self.platform.clipboard.read_text()
                    {
                        editor.text.push_str(&paste);
                        editor.focus = true;
                    }
                    return true;
                }
            }
            return false;
        }

        if let Some(id) = self.match_shortcut(key, physical, true) {
            return self.dispatch_shortcut(id, repeat);
        }

        if egui_wants {
            return false;
        }
        if let Some(id) = self.match_shortcut(key, physical, false) {
            return self.dispatch_shortcut(id, repeat);
        }
        if matches!(key, Key::Named(NamedKey::Enter)) && !self.popup.open {
            match self.copy_to_clipboard() {
                Ok(()) => self.ui.close_requested = true,
                Err(err) => log::error!("copy: {err}"),
            }
            return true;
        }

        match key {
            Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) => {
                self.delete_selected();
                return true;
            }
            Key::Named(NamedKey::ArrowLeft) => {
                self.nudge_selected(-1.0, 0.0);
                return true;
            }
            Key::Named(NamedKey::ArrowRight) => {
                self.nudge_selected(1.0, 0.0);
                return true;
            }
            Key::Named(NamedKey::ArrowUp) => {
                self.nudge_selected(0.0, -1.0);
                return true;
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.nudge_selected(0.0, 1.0);
                return true;
            }
            Key::Character(text) => {
                let lower = text.to_ascii_lowercase();
                match lower.as_str() {
                    "z" if self.ui.tool == Tool::Number => {
                        self.number_next = self.number_next.saturating_add(1);
                    }
                    "x" if self.ui.tool == Tool::Number => {
                        self.number_next = self.number_next.max(2) - 1;
                    }
                    "a" if self.ui.tool == Tool::Number => {
                        if let Some(index) = self.selected
                            && let Some(Annotation::Number { label, .. }) =
                                self.annotations.get(index)
                        {
                            self.prompt = Some(PromptEditor::number_label(
                                index,
                                label.as_ref().map(|l| l.text.clone()).unwrap_or_default(),
                            ));
                            self.prompt_rect = None;
                        }
                    }
                    _ => return false,
                }
                return true;
            }
            _ => {}
        }
        false
    }

    fn activate_tool(&mut self, tool: Tool) {
        let was_ocr = self.ocr_mode();
        self.ui.select_tool(tool);
        if was_ocr && !self.ocr_mode() {
            self.clear_ocr_result();
        }
    }

    fn activate_shortcut_tool(&mut self, tool: Tool) {
        match tool {
            Tool::Mosaic => self.ui.mosaic_mode = MosaicMode::Mosaic,
            Tool::Blur => self.ui.mosaic_mode = MosaicMode::Blur,
            _ => {}
        }
        self.activate_tool(tool);
    }

    fn cycle_tool_group(&mut self, group: &[Tool]) {
        let next = next_group_tool(self.ui.tool, group);
        self.activate_shortcut_tool(next);
    }

    fn matches_shortcut_id(&self, key: &Key, physical: PhysicalKey, id: ShotShortcutId) -> bool {
        let binding = self.shortcuts.get(id);
        binding.is_bound()
            && hotkey_matches_with_sides(
                binding,
                key,
                physical,
                self.modifiers,
                &self.modifier_sides,
            )
    }

    /// Find a configured shortcut for this key. Modified and unmodified
    /// bindings are separated so the picker can claim bare navigation keys
    /// before plain tool shortcuts run.
    fn match_shortcut(
        &self,
        key: &Key,
        physical: PhysicalKey,
        modified: bool,
    ) -> Option<ShotShortcutId> {
        let picker_active = self.picker.active(self.modifiers.alt_key());
        let hdr = self.frame_is_hdr();
        let physical_name = physical_key_canonical(physical);
        self.shortcuts
            .entries()
            .into_iter()
            .find_map(|(id, binding)| {
                if !binding.is_bound() || binding.modifiers.is_none() == modified {
                    return None;
                }
                if !frame_allows_shortcut(id, hdr) || (id.requires_picker() && !picker_active) {
                    return None;
                }
                hotkey_matches_resolved(
                    binding,
                    key,
                    physical_name.as_deref(),
                    self.modifiers,
                    &self.modifier_sides,
                )
                .then_some(id)
            })
    }

    fn dispatch_shortcut(&mut self, id: ShotShortcutId, repeat: bool) -> bool {
        match id {
            ShotShortcutId::Select => self.activate_tool(Tool::Select),
            ShotShortcutId::GeometryCycle => {
                self.cycle_tool_group(&[Tool::Rect, Tool::Ellipse, Tool::Spotlight])
            }
            ShotShortcutId::Rect => self.activate_shortcut_tool(Tool::Rect),
            ShotShortcutId::Ellipse => self.activate_shortcut_tool(Tool::Ellipse),
            ShotShortcutId::Spotlight => self.activate_shortcut_tool(Tool::Spotlight),
            ShotShortcutId::ArrowCycle => self.cycle_tool_group(&[Tool::Arrow, Tool::Polyline]),
            ShotShortcutId::Arrow => self.activate_shortcut_tool(Tool::Arrow),
            ShotShortcutId::Polyline => self.activate_shortcut_tool(Tool::Polyline),
            ShotShortcutId::PencilCycle => self.cycle_tool_group(&[Tool::Pen, Tool::Highlighter]),
            ShotShortcutId::Pen => self.activate_shortcut_tool(Tool::Pen),
            ShotShortcutId::Highlighter => self.activate_shortcut_tool(Tool::Highlighter),
            ShotShortcutId::Text => self.activate_shortcut_tool(Tool::Text),
            ShotShortcutId::Number => self.activate_shortcut_tool(Tool::Number),
            ShotShortcutId::PrivacyCycle => self.cycle_tool_group(&[Tool::Mosaic, Tool::Blur]),
            ShotShortcutId::Mosaic => self.activate_shortcut_tool(Tool::Mosaic),
            ShotShortcutId::Blur => self.activate_shortcut_tool(Tool::Blur),
            ShotShortcutId::Eraser => self.activate_shortcut_tool(Tool::Eraser),
            ShotShortcutId::Undo => self.undo(),
            ShotShortcutId::Redo => self.redo(),
            ShotShortcutId::Clear => {
                self.confirm_clear = true;
            }
            ShotShortcutId::HdrCurve => {
                self.show_tone_panel = !self.show_tone_panel;
            }
            ShotShortcutId::Ocr => {
                if self.ocr_mode() {
                    self.exit_ocr_mode();
                } else {
                    self.start_ocr();
                }
            }
            ShotShortcutId::Pin => {
                self.ui.pin_requested = true;
            }
            ShotShortcutId::Copy => {
                if self.popup.open {
                    return false;
                }
                match self.copy_to_clipboard() {
                    Ok(()) => self.ui.close_requested = true,
                    Err(err) => log::error!("copy: {err}"),
                }
            }
            ShotShortcutId::Save => match self.save_image() {
                Ok(true) => self.ui.close_requested = true,
                Ok(false) => {}
                Err(err) => log::error!("save: {err}"),
            },
            ShotShortcutId::QuickSave => match self.quick_save_image() {
                Ok(path) => {
                    log::info!("quick save: {}", path.display());
                    self.ui.close_requested = true;
                }
                Err(err) => log::error!("quick save: {err}"),
            },
            ShotShortcutId::PickColor => {
                if !self.picker.active(self.modifiers.alt_key()) {
                    return false;
                }
                if !repeat {
                    self.pick_color();
                }
            }
            ShotShortcutId::CycleColorFormat => {
                if !self.picker.active(self.modifiers.alt_key()) {
                    return false;
                }
                if !repeat {
                    self.picker.cycle_format();
                    self.window.request_redraw();
                }
            }
            ShotShortcutId::PickerUp => {
                if !self.picker.active(self.modifiers.alt_key()) {
                    return false;
                }
                if !repeat {
                    self.nudge_picker_cursor(0.0, -1.0);
                }
            }
            ShotShortcutId::PickerDown => {
                if !self.picker.active(self.modifiers.alt_key()) {
                    return false;
                }
                if !repeat {
                    self.nudge_picker_cursor(0.0, 1.0);
                }
            }
            ShotShortcutId::PickerLeft => {
                if !self.picker.active(self.modifiers.alt_key()) {
                    return false;
                }
                if !repeat {
                    self.nudge_picker_cursor(-1.0, 0.0);
                }
            }
            ShotShortcutId::PickerRight => {
                if !self.picker.active(self.modifiers.alt_key()) {
                    return false;
                }
                if !repeat {
                    self.nudge_picker_cursor(1.0, 0.0);
                }
            }
            ShotShortcutId::ExposureDown => {
                self.tone.exposure = (self.tone.exposure / 1.125).clamp(0.1, 4.0);
                self.tone_dirty = true;
            }
            ShotShortcutId::ExposureUp => {
                self.tone.exposure = (self.tone.exposure * 1.125).clamp(0.1, 4.0);
                self.tone_dirty = true;
            }
            ShotShortcutId::ToggleElements => {
                return self.toggle_element_shortcut(false);
            }
            ShotShortcutId::WindowOnlyElements => {
                return self.toggle_element_shortcut(true);
            }
            ShotShortcutId::Cancel => {
                return self.cancel_action();
            }
        }
        true
    }

    fn toggle_element_shortcut(&mut self, only_window: bool) -> bool {
        if self.selection.is_none() {
            self.toggle_element_mode(only_window);
            return true;
        }
        if !only_window && matches!(self.ui.tool, Tool::Rect | Tool::Ellipse) {
            self.ui.tool = if self.ui.tool == Tool::Rect {
                Tool::Ellipse
            } else {
                Tool::Rect
            };
            if let Some(index) = self.selected
                && matches!(
                    self.annotations.get(index),
                    Some(Annotation::Geometry { .. })
                )
            {
                self.push_history();
                if let Some(Annotation::Geometry { shape, .. }) = self.annotations.get_mut(index) {
                    *shape = if self.ui.tool == Tool::Rect {
                        GeometryShape::Rect
                    } else {
                        GeometryShape::Ellipse
                    };
                }
                self.rebuild_canvas();
                self.refresh_handle_marks();
            }
            return true;
        }
        false
    }

    fn cancel_action(&mut self) -> bool {
        if self.hint_close_prompt {
            self.hint_close_prompt = false;
            return true;
        }
        if self.confirm_clear {
            self.confirm_clear = false;
            return true;
        }
        if self.ocr_menu.is_some() {
            self.ocr_menu = None;
            self.ocr_menu_rect = None;
            return true;
        }
        if self.ocr_text.is_active() {
            self.ocr_text.clear();
            self.ocr_last_press = None;
            return true;
        }
        if self.ocr_mode() {
            self.exit_ocr_mode();
            return true;
        }
        if !self.polyline_points.is_empty() {
            self.cancel_polyline();
            return true;
        }
        if self.selected.is_some() {
            self.selected = None;
            self.handle_marks.clear();
            return true;
        }
        if self.selection.is_some() {
            self.selection = None;
            self.resize_drag = None;
            self.move_drag = None;
            self.extend_drag = None;
            self.hover_edge = None;
            self.last_click = None;
            self.ui.toolbar_rect = None;
            self.discard_annotations();
            self.ocr_text.clear();
            self.ocr_menu = None;
            self.ocr_menu_rect = None;
            self.element_preview = None;
            self.element_result = None;
            if self.element_detection_available() {
                self.element_mode = true;
                self.element_configured = false;
                self.configure_detector();
                self.request_element(ElementQuery::Hit(self.screen_point()));
            }
            return true;
        }
        self.ui.close_requested = true;
        true
    }

    /// Cursor in physical screen pixels (the overlay covers one monitor 1:1).
    pub(super) fn screen_point(&self) -> PointI {
        PointI {
            x: self.monitor_bounds.x + self.cursor.x as i32,
            y: self.monitor_bounds.y + self.cursor.y as i32,
        }
    }

    /// Frame dimensions in physical pixels (same space as `selection`).
    pub(super) fn frame_bounds(&self) -> (f32, f32) {
        let (w, h) = self.renderer.frame_size();
        (w as f32, h as f32)
    }

    pub(super) fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    pub(super) fn on_cursor_moved(&mut self) {
        if self.ocr_text.is_dragging() {
            let hit = self
                .active_ocr_text()
                .and_then(|(doc, offset)| ocr_text::nearest_atom(doc, offset, self.cursor));
            if let Some(pos) = hit {
                self.ocr_text.update(pos);
            }
            self.update_cursor_icon();
            return;
        }
        if let Some(drag) = self.drag.clone() {
            self.update_drag(drag);
            self.update_cursor_icon();
            return;
        }
        if !self.polyline_points.is_empty() {
            self.update_polyline_preview();
        } else if self.draft_start.is_some() {
            self.update_draft();
        } else if let Some(start) = self.drag_start {
            self.selection = Some(rect_between(start, self.cursor));
        } else if let Some(edge) = self.resize_drag {
            let coord = match edge {
                RectEdge::Top | RectEdge::Bottom => self.cursor.y,
                RectEdge::Left | RectEdge::Right => self.cursor.x,
            };
            let bounds = self.frame_bounds();
            self.selection = self
                .selection
                .map(|rect| rect.with_edge(edge, coord, bounds, MIN_SELECTION));
        } else if let Some((anchor, original)) = self.move_drag {
            if (self.cursor.x - anchor.x).abs() > DOUBLE_CLICK_PX
                || (self.cursor.y - anchor.y).abs() > DOUBLE_CLICK_PX
            {
                self.last_click = None;
            }
            let bounds = self.frame_bounds();
            self.selection =
                Some(original.moved_by(self.cursor.x - anchor.x, self.cursor.y - anchor.y, bounds));
        } else if let Some((press, original)) = self.extend_drag {
            // The press expanded the box; further movement resizes the
            // grabbed edge(s) against the original opposite edge(s).
            self.selection = Some(original.resized_from_press(press, self.cursor));
        }
        if self.resize_drag.is_some() {
            // Keep the grabbed edge highlighted until release.
        } else if self.drag_start.is_some()
            || self.move_drag.is_some()
            || self.extend_drag.is_some()
            || self.ocr_mode()
        {
            self.hover_edge = None;
        } else {
            self.hover_edge = self.edge_at(self.cursor);
        }
        self.update_cursor_icon();
        if self.element_mode && self.selection.is_none() {
            self.request_element(ElementQuery::Hit(self.screen_point()));
        }
    }

    fn on_left_press(&mut self) {
        if self.ocr_menu.is_some() {
            let point = egui::pos2(self.cursor.x / self.scale(), self.cursor.y / self.scale());
            if self.ocr_menu_rect.is_some_and(|rect| rect.contains(point)) {
                return;
            }
            self.ocr_menu = None;
            self.ocr_menu_rect = None;
            self.window.request_redraw();
            return;
        }
        if self.confirm_clear || self.hint_close_prompt {
            return;
        }
        if self.text_editor.is_some() {
            if self.text_editor_rect.is_some_and(|rect| {
                rect.contains(egui::pos2(
                    self.cursor.x / self.scale(),
                    self.cursor.y / self.scale(),
                ))
            }) {
                return;
            }
            self.commit_text_editor();
            return;
        }
        if self.prompt.is_some() {
            if self.prompt_rect.is_some_and(|rect| {
                rect.contains(egui::pos2(
                    self.cursor.x / self.scale(),
                    self.cursor.y / self.scale(),
                ))
            }) {
                return;
            }
            return;
        }
        if self.ui.menu_rect.is_some() {
            // Dismissing an open tool menu consumes the click.
            self.ui.menu_rect = None;
            return;
        }
        // The hint card is drawn on the preview layer; close via hit-test.
        if self.hint_close_rect.is_some_and(|rect| {
            rect.contains(egui::pos2(
                self.cursor.x / self.scale(),
                self.cursor.y / self.scale(),
            ))
        }) {
            if self.picker.settings.shortcut_hints_close_asked {
                self.show_shortcut_hints = false;
                self.hint_close_rect = None;
            } else {
                self.hint_close_prompt = true;
            }
            self.window.request_redraw();
            return;
        }
        if self.pointer_over_ui() {
            return;
        }
        let ocr_hit = self
            .active_ocr_text()
            .and_then(|(doc, offset)| ocr_text::hit_line(doc, offset, self.cursor));
        if let Some(pos) = ocr_hit {
            self.press_ocr_text(pos);
            self.update_cursor_icon();
            self.window.request_redraw();
            return;
        }
        if self.ocr_mode() {
            if self
                .selection
                .is_some_and(|rect| rect.contains_point(self.cursor))
            {
                self.ocr_text.clear();
                self.ocr_last_press = None;
                self.window.request_redraw();
            } else {
                self.exit_ocr_mode();
            }
            return;
        }
        if self.ocr_text.is_active() {
            self.ocr_text.clear();
            self.ocr_last_press = None;
            self.window.request_redraw();
        }
        if let Some(index) = self.qr_dot_at(self.cursor) {
            let all = if self.qr_codes.len() > 1 {
                self.qr_codes
                    .iter()
                    .map(|code| code.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                String::new()
            };
            self.popup.show(
                iris_i18n::t("QR code"),
                self.qr_codes[index].text.clone(),
                all,
            );
            return;
        }
        self.clear_qr();
        let double_press = self.is_double_press(self.cursor);
        self.last_press = Some((Instant::now(), self.cursor));

        // 1. Handles of the selected annotation.
        if let Some(handle) = self.handle_at(self.cursor) {
            if let Some(index) = self.selected {
                self.begin_drag_preview(index);
                self.drag = Some(DragState::Handle {
                    handle,
                    start: self.cursor,
                    original: self.annotations[index].clone(),
                    dirty: false,
                });
            }
            return;
        }

        // 2. Screenshot selection handles (kept available while annotating).
        if let Some(edge) = self.edge_at(self.cursor) {
            self.resize_drag = Some(edge);
            return;
        }
        if let Some(rect) = self.selection
            && !rect.contains_point(self.cursor)
        {
            // Outside the selection: expand it instead of starting a new box.
            // Applies to every tool, including Select, so a click/drag outside
            // grows or shrinks the current selection rather than discarding it.
            self.extend_drag = Some((self.cursor, rect));
            self.selection = Some(rect.united_point(self.cursor));
            return;
        }

        // 3. Continue an in-progress polyline: each click fixes a node, a
        // double click ends the line (and copies when the line has no segment
        // yet, matching the other tools' double-click-to-copy).
        if self.ui.tool == Tool::Polyline && !self.polyline_points.is_empty() {
            if double_press {
                let no_segment = self.selection.is_some() && self.polyline_points.len() <= 1;
                self.finish_polyline();
                if no_segment {
                    self.double_click_copy();
                }
                return;
            }
            let last = *self.polyline_points.last().unwrap_or(&self.cursor);
            self.polyline_points
                .push(snap_angle(self.modifiers.shift_key(), last, self.cursor));
            self.polyline_press = None;
            self.update_polyline_preview();
            return;
        }

        // 4. Existing annotation under the cursor.
        if self.ui.tool == Tool::Text {
            if let Some(index) = self.annotation_at(self.cursor) {
                // A drag moves the box; a click without movement opens the
                // inline editor on release.
                self.selected = Some(index);
                self.load_style_from(index);
                self.refresh_handle_marks();
                self.last_drag_rebuild = None;
                self.drag = Some(DragState::Move {
                    start: self.cursor,
                    original: self.annotations[index].clone(),
                    dirty: false,
                });
                self.pending_text_edit = Some(index);
                return;
            }
            self.pending_text_edit = None;
            self.begin_text_edit(None);
            return;
        }

        if let Some(index) = self.annotation_at(self.cursor) {
            // A number placed by the first click of a double-click is still
            // under the cursor: drop it and copy instead of re-selecting it.
            if double_press
                && self.click_commit.is_some_and(|(at, committed)| {
                    committed == index && at.elapsed() < Duration::from_millis(DOUBLE_CLICK_MS)
                })
            {
                self.double_click_copy();
                return;
            }
            if double_press
                && matches!(self.ui.tool, Tool::Arrow)
                && let Annotation::Arrow { text, .. } = &self.annotations[index]
            {
                let mut prompt = PromptEditor::arrow_text(
                    index,
                    text.as_ref().map(|t| t.text.clone()).unwrap_or_default(),
                    text.as_ref().map(|t| t.follow).unwrap_or(true),
                );
                if let Some(text) = text {
                    prompt.font_px = text.font_px;
                    prompt.bold = text.bold;
                    prompt.italic = text.italic;
                } else if let Annotation::Arrow { stroke, .. } = &self.annotations[index] {
                    prompt.font_px = (stroke.width * 5.0).max(14.0);
                }
                self.prompt = Some(prompt);
                self.prompt_rect = None;
                return;
            }
            self.selected = Some(index);
            self.load_style_from(index);
            self.refresh_handle_marks();
            let alt = self.modifiers.alt_key();
            if alt {
                self.push_history();
                let mut copy = self.annotations[index].clone();
                if let Annotation::Number { n, form, .. } = &mut copy {
                    let max = self
                        .annotations
                        .iter()
                        .filter_map(|ann| match ann {
                            Annotation::Number { n, form: f, .. } if f == form => Some(*n),
                            _ => None,
                        })
                        .max()
                        .unwrap_or(0);
                    *n = max + 1;
                    self.number_next = self.number_next.max(*n + 1);
                }
                self.annotations.push(copy);
                let new_index = self.annotations.len() - 1;
                self.selected = Some(new_index);
            }
            let index = self.selected.unwrap_or(index);
            self.begin_drag_preview(index);
            self.drag = Some(DragState::Move {
                start: self.cursor,
                original: self.annotations[index].clone(),
                dirty: alt,
            });
            return;
        }

        // 4. Inside the screenshot selection.
        if let Some(rect) = self.selection {
            if !rect.contains_point(self.cursor) {
                self.discard_annotations();
                self.drag_start = Some(self.cursor);
                self.selection = None;
                return;
            }
            // Double-clicking empty canvas inside the selection copies with
            // every tool, not just Select (Text keeps click-to-edit and
            // returns above). A stray dot / number placed by the first click
            // is dropped before the copy.
            if self.is_double_click(self.cursor) {
                self.double_click_copy();
                return;
            }
            self.last_click = Some((Instant::now(), self.cursor));
            if self.ui.tool == Tool::Select {
                self.move_drag = Some((self.cursor, rect));
                return;
            }
            self.begin_annotation();
        } else {
            self.selected = None;
            self.handle_marks.clear();
            self.drag_start = Some(self.cursor);
            self.selection = None;
        }
    }

    fn on_left_release(&mut self) {
        // Every left release ends all selection gestures. Taking all of them
        // up front guarantees no mode can survive if two were armed (for
        // example by a repeated press before the release).
        let drag_start = self.drag_start.take();
        let resize_drag = self.resize_drag.take();
        let move_drag = self.move_drag.take();
        let extend_drag = self.extend_drag.take();
        if self.ocr_text.finish_drag() {
            self.update_cursor_icon();
            self.window.request_redraw();
            return;
        }
        if self.ocr_menu.is_some() {
            self.update_cursor_icon();
            return;
        }
        if let Some(drag) = self.drag.take() {
            let dirty = match &drag {
                DragState::Move { dirty, .. } | DragState::Handle { dirty, .. } => *dirty,
            };
            if !dirty {
                if let Some(index) = self.pending_text_edit.take() {
                    self.begin_text_edit(Some(index));
                    return;
                }
            } else {
                self.pending_text_edit = None;
            }
            let effect_preview = self.editing_effect.take().is_some();
            self.last_drag_rebuild = None;
            if dirty {
                self.rebuild_canvas();
            } else if effect_preview {
                self.renderer.preview_effect(None);
                self.last_effect_preview = None;
            }
            self.refresh_handle_marks();
            return;
        }
        if !self.polyline_points.is_empty() {
            if let Some(press) = self.polyline_press.take() {
                let far = (self.cursor.x - press.x).abs() + (self.cursor.y - press.y).abs() > 4.0;
                if far {
                    self.polyline_points
                        .push(self.snap_angle(press, self.cursor));
                    self.finish_polyline();
                }
            }
            return;
        }
        if self.draft_start.is_some() {
            let before = self.annotations.len();
            self.finish_annotation();
            // Remember a click that placed exactly one annotation (pen dot,
            // brush dab, number…): `double_click_copy` undoes it so the copy
            // has no stray mark. The commit pushed the pre-click snapshot, so
            // `undo` restores the state from before the click.
            let click_only = self.last_press.is_some_and(|(_, p)| {
                (self.cursor.x - p.x).abs() <= DOUBLE_CLICK_PX
                    && (self.cursor.y - p.y).abs() <= DOUBLE_CLICK_PX
            });
            self.click_commit = if click_only && self.annotations.len() == before + 1 {
                Some((Instant::now(), self.annotations.len() - 1))
            } else {
                None
            };
        }
        if let Some(start) = drag_start {
            let rect = rect_between(start, self.cursor);
            let dragged = rect.w >= MIN_SELECTION && rect.h >= MIN_SELECTION;
            self.selection = if dragged {
                Some(rect)
            } else {
                log::debug!("element selection confirmed: {:?}", self.element_preview);
                self.element_preview
            };
            if self.selection.is_some() {
                self.release_control_detection();
                self.element_mode = false;
                self.element_preview = None;
                self.element_result = None;
                if !dragged {
                    // A click that confirms the hovered element also counts as
                    // the first click of a double-click, so the next press
                    // inside the fresh selection copies without a wasted click.
                    self.last_click = self.last_press.or(Some((Instant::now(), self.cursor)));
                }
            }
        } else {
            let _ = (extend_drag, move_drag, resize_drag);
        }
        self.start_qr_detection();
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        if self.ocr_mode() {
            return;
        }
        if self.pointer_over_ui()
            || self.text_editor.is_some()
            || self.prompt.is_some()
            || self.confirm_clear
            || self.hint_close_prompt
        {
            return;
        }
        let (up, steps) = match delta {
            MouseScrollDelta::LineDelta(_, y) => (y > 0.0, y),
            MouseScrollDelta::PixelDelta(p) => (p.y < 0.0, p.y as f32 / 40.0),
        };
        if !up && steps == 0.0 {
            return;
        }
        if self.modifiers.control_key() || self.modifiers.super_key() {
            let step = if up { 0.05 } else { -0.05 };
            if let Some(index) = self.selected
                && let Some(Annotation::Text { style, .. }) = self.annotations.get_mut(index)
                && let Some(bg) = style.background.as_mut()
            {
                bg.opacity = (bg.opacity + step).clamp(0.05, 1.0);
                self.ui.text_bg_opacity = bg.opacity;
                self.rebuild_canvas();
                return;
            }
            self.ui.opacity = (self.ui.opacity + step).clamp(0.05, 1.0);
            if let Some(index) = self.selected {
                self.annotations[index].set_opacity(self.ui.opacity);
                self.rebuild_canvas();
            }
            return;
        }
        let step = if up { 1.0 } else { -1.0 };
        let mut changed = false;
        match self.ui.tool {
            Tool::Pen => {
                self.ui.stroke_px = (self.ui.stroke_px + step).clamp(1.0, 64.0);
                changed = true;
            }
            Tool::Highlighter => {
                self.ui.stroke_px = (self.ui.stroke_px + step * 2.0).clamp(2.0, 96.0);
                changed = true;
            }
            Tool::Eraser => {
                if self.ui.eraser_rect {
                    self.ui.opacity = (self.ui.opacity + step * 0.02).clamp(0.05, 1.0);
                } else {
                    self.ui.eraser_px = (self.ui.eraser_px + step).clamp(2.0, 96.0);
                    changed = true;
                }
            }
            Tool::Mosaic | Tool::Blur => {
                if self.ui.mosaic_brush {
                    self.ui.mosaic_brush_px = (self.ui.mosaic_brush_px + step).clamp(4.0, 128.0);
                } else {
                    self.ui.mosaic_strength = (self.ui.mosaic_strength + step).clamp(2.0, 48.0);
                }
                changed = true;
            }
            Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Polyline => {
                self.ui.stroke_px = (self.ui.stroke_px + step).clamp(1.0, 64.0);
                changed = true;
            }
            Tool::Spotlight => {
                self.ui.spotlight_opacity =
                    (self.ui.spotlight_opacity + step * 0.02).clamp(0.0, 1.0);
                changed = true;
            }
            Tool::Text => {
                self.ui.font_px = (self.ui.font_px + step * 2.0).clamp(8.0, 200.0);
                changed = true;
            }
            Tool::Number => {
                self.ui.number_size = (self.ui.number_size + step * 2.0).clamp(16.0, 200.0);
                changed = true;
            }
            _ => {
                if let Some(rect) = self.selection {
                    let next = if up {
                        rect.expanded_by(1.0, self.frame_bounds(), MIN_SELECTION)
                    } else {
                        rect.expanded_by(-1.0, self.frame_bounds(), MIN_SELECTION)
                    };
                    if let Some(next) = next {
                        self.selection = Some(next);
                        self.clear_qr();
                    }
                }
            }
        }
        if changed && let Some(index) = self.selected {
            self.apply_style_to(index);
        }
    }

    /// Drop every annotation, its undo history and in-progress gesture.
    fn discard_annotations(&mut self) {
        self.annotations.clear();
        self.raster_cache.clear();
        self.history.clear();
        self.redo.clear();
        self.draft = None;
        self.draft_start = None;
        self.shift_anchor = None;
        self.polyline_points.clear();
        self.polyline_press = None;
        self.selected = None;
        self.drag = None;
        self.editing_effect = None;
        self.last_drag_rebuild = None;
        self.style_dirty = false;
        self.pending_text_edit = None;
        self.handle_marks.clear();
        self.hot_handle = None;
        self.number_next = 1;
        self.click_commit = None;
        self.element_preview = None;
        self.element_result = None;
        self.clear_qr();
        self.rebuild_canvas();
    }

    /// Esc / right click: clear a selection first, then close the overlay.
    fn cancel_or_close(&mut self) -> OverlayAction {
        if self.ocr_mode() {
            self.exit_ocr_mode();
            return OverlayAction::Continue;
        }
        if self.selection.is_some() {
            self.selection = None;
            self.resize_drag = None;
            self.move_drag = None;
            self.extend_drag = None;
            self.hover_edge = None;
            self.last_click = None;
            self.ui.toolbar_rect = None;
            self.discard_annotations();
            self.ocr_text.clear();
            self.ocr_menu = None;
            self.ocr_menu_rect = None;
            self.element_preview = None;
            self.element_result = None;
            if self.element_detection_available() {
                self.element_mode = true;
                self.element_configured = false;
                self.configure_detector();
                self.request_element(ElementQuery::Hit(self.screen_point()));
            }
            self.window.request_redraw();
            return OverlayAction::Continue;
        }
        OverlayAction::Close
    }

    /// Edge handle under the cursor, if the selection is close enough.
    fn edge_at(&self, p: PointF) -> Option<RectEdge> {
        let rect = self.selection?;
        let hit = HANDLE_HIT_PT * self.scale();
        let mid_x = rect.x + rect.w * 0.5;
        let mid_y = rect.y + rect.h * 0.5;
        let candidates = [
            (
                RectEdge::Top,
                PointF {
                    x: mid_x,
                    y: rect.y,
                },
            ),
            (
                RectEdge::Bottom,
                PointF {
                    x: mid_x,
                    y: rect.bottom(),
                },
            ),
            (
                RectEdge::Left,
                PointF {
                    x: rect.x,
                    y: mid_y,
                },
            ),
            (
                RectEdge::Right,
                PointF {
                    x: rect.right(),
                    y: mid_y,
                },
            ),
        ];
        let mut nearest: Option<(RectEdge, f32)> = None;
        for (edge, point) in candidates {
            let dist = (p.x - point.x).powi(2) + (p.y - point.y).powi(2);
            if dist <= hit * hit && nearest.is_none_or(|(_, best)| dist < best) {
                nearest = Some((edge, dist));
            }
        }
        nearest.map(|(edge, _)| edge)
    }

    /// Handle to highlight: the one being dragged wins over the hovered one.
    pub(super) fn hot_edge(&self) -> Option<RectEdge> {
        self.resize_drag.or(self.hover_edge)
    }

    /// Copy the selection and close; drops the annotation placed by the first
    /// click of a double-click so the copy has no stray dot / number.
    fn double_click_copy(&mut self) {
        if let Some((at, index)) = self.click_commit
            && at.elapsed() < Duration::from_millis(DOUBLE_CLICK_MS)
            && index + 1 == self.annotations.len()
        {
            self.undo();
        }
        self.click_commit = None;
        self.last_click = None;
        match self.copy_to_clipboard() {
            Ok(()) => self.ui.close_requested = true,
            Err(err) => log::error!("copy: {err}"),
        }
    }

    /// Second left press close enough in time and space to the first one.
    fn is_double_click(&self, p: PointF) -> bool {
        self.last_click.is_some_and(|(at, q)| {
            at.elapsed() < Duration::from_millis(DOUBLE_CLICK_MS)
                && (p.x - q.x).abs() <= DOUBLE_CLICK_PX
                && (p.y - q.y).abs() <= DOUBLE_CLICK_PX
        })
    }

    fn is_double_press(&self, p: PointF) -> bool {
        self.last_press.is_some_and(|(at, q)| {
            at.elapsed() < Duration::from_millis(DOUBLE_CLICK_MS)
                && (p.x - q.x).abs() <= DOUBLE_CLICK_PX
                && (p.y - q.y).abs() <= DOUBLE_CLICK_PX
        })
    }

    /// Resize / move cursors while a selection interaction is active; egui
    /// owns the cursor over its own widgets.
    fn update_cursor_icon(&self) {
        // Route through egui so cursor output is owned solely by the egui
        // pass; a direct window.set_cursor would be overridden on the next
        // frame by handle_platform_output.
        if let Some(icon) = self.compute_cursor_icon(self.pointer_over_ui()) {
            self.renderer.egui_ctx().set_cursor_icon(icon);
        }
    }

    /// Decide the overlay cursor. `over_ui` is computed separately so this
    /// can run inside the egui pass (where we must call set_cursor_icon).
    pub(super) fn compute_cursor_icon(&self, over_ui: bool) -> Option<egui::CursorIcon> {
        if over_ui {
            return None;
        }
        if !self.hint_close_prompt
            && self.show_shortcut_hints
            && self.hint_close_rect.is_some_and(|rect| {
                rect.contains(egui::pos2(
                    self.cursor.x / self.scale(),
                    self.cursor.y / self.scale(),
                ))
            })
        {
            return Some(egui::CursorIcon::PointingHand);
        }
        if self.ocr_text.is_dragging()
            || self
                .active_ocr_text()
                .is_some_and(|(doc, offset)| ocr_text::hit_line(doc, offset, self.cursor).is_some())
        {
            return Some(egui::CursorIcon::Text);
        }
        if self.ocr_mode() {
            return Some(egui::CursorIcon::Default);
        }
        let icon = if self.hot_handle.is_some() {
            CursorIcon::Grab
        } else if let Some(handle) = self.drag.as_ref().map(|drag| match drag {
            DragState::Handle { handle, .. } => *handle,
            DragState::Move { .. } => Handle::Move,
        }) {
            handle_cursor(handle)
        } else if let Some(edge) = self.hot_edge() {
            match edge {
                RectEdge::Top | RectEdge::Bottom => CursorIcon::NsResize,
                RectEdge::Left | RectEdge::Right => CursorIcon::EwResize,
            }
        } else if self.move_drag.is_some() {
            CursorIcon::Grabbing
        } else {
            match self.selection {
                Some(rect) if rect.contains_point(self.cursor) => {
                    if self.ui.tool == Tool::Select {
                        CursorIcon::Grab
                    } else {
                        CursorIcon::Crosshair
                    }
                }
                Some(rect) => outside_resize_icon(rect, self.cursor),
                None => CursorIcon::Crosshair,
            }
        };
        Some(match icon {
            CursorIcon::Default => egui::CursorIcon::Default,
            CursorIcon::Grab => egui::CursorIcon::Grab,
            CursorIcon::Grabbing => egui::CursorIcon::Grabbing,
            CursorIcon::Crosshair => egui::CursorIcon::Crosshair,
            CursorIcon::NsResize => egui::CursorIcon::ResizeVertical,
            CursorIcon::EwResize => egui::CursorIcon::ResizeHorizontal,
            CursorIcon::NwseResize => egui::CursorIcon::ResizeNwSe,
            CursorIcon::NeswResize => egui::CursorIcon::ResizeNeSw,
            CursorIcon::Pointer => egui::CursorIcon::PointingHand,
            CursorIcon::Text => egui::CursorIcon::Text,
            CursorIcon::Move => egui::CursorIcon::Move,
            _ => egui::CursorIcon::Default,
        })
    }

    /// Apply the user's answer to the hint card's first-close prompt and
    /// surface the persisted setting change as an action on the next event.
    pub(super) fn finish_shortcut_hint_close(&mut self, hide_forever: bool) {
        self.hint_close_prompt = false;
        self.show_shortcut_hints = false;
        self.hint_close_rect = None;
        self.picker.settings.shortcut_hints_close_asked = true;
        if hide_forever {
            self.picker.settings.show_shortcut_hints = false;
        }
        self.pending_action = Some(OverlayAction::ShortcutHintsClosed { hide_forever });
        self.window.request_redraw();
    }

    pub(super) fn element_detection_available(&self) -> bool {
        self.elements_enabled && self.platform.element_detector.is_some()
    }

    /// Element detection toggle; `only_window` switches to window-only.
    fn toggle_element_mode(&mut self, only_window: bool) {
        if !self.element_detection_available() {
            return;
        }
        if only_window {
            self.element_only_window = !self.element_only_window;
            self.element_configured = false;
            self.element_preview = None;
            self.element_result = None;
            if self.element_mode {
                self.configure_detector();
                self.request_element(ElementQuery::Hit(self.screen_point()));
            }
            log::info!("element mode: window only = {}", self.element_only_window);
            return;
        }
        self.element_mode = !self.element_mode;
        if self.element_mode {
            self.element_configured = false;
            self.configure_detector();
            self.request_element(ElementQuery::Hit(self.screen_point()));
        } else {
            self.release_control_detection();
            self.element_preview = None;
            if let Some(detector) = self.platform.element_detector.as_deref() {
                detector.reset_cache();
                self.element_result = None;
            }
        }
        log::info!(
            "element mode: {}",
            if self.element_mode { "on" } else { "off" }
        );
    }

    pub(super) fn configure_detector(&mut self) {
        if self.element_configured || !self.element_detection_available() {
            return;
        }
        let Some(detector) = self.platform.element_detector.clone() else {
            return;
        };
        let excluded = self
            .platform
            .window
            .native_handle(&self.window)
            .into_iter()
            .collect();
        detector.configure(DetectorConfig {
            only_window: self.element_only_window,
            win_uia: self.win_uia,
            linux_elements: self.elements_enabled,
            excluded,
        });
        self.element_configured = true;
    }

    pub(super) fn request_initial_control(&mut self) {
        // A hotkey capture can start without any CursorMoved event.
        if self.active && self.atspi_enabled && self.element_configured && self.element_mode {
            self.request_element(ElementQuery::Hit(self.screen_point()));
        }
    }

    pub(super) fn release_control_detection(&mut self) {
        if cfg!(target_os = "linux")
            && self.element_configured
            && !self.element_only_window
            && let Some(detector) = self.platform.element_detector.as_deref()
        {
            // Reconfigure on the worker so queued hits cannot reopen AT-SPI.
            detector.configure(DetectorConfig {
                linux_elements: false,
                only_window: true,
                ..Default::default()
            });
            self.element_configured = false;
        }
    }

    fn request_element(&mut self, kind: ElementQuery) {
        let Some(detector) = self.platform.element_detector.as_deref() else {
            return;
        };
        self.element_point = kind.point();
        detector.request(kind);
    }

    /// Apply only the newest result for the current cursor position.
    fn poll_element_results(&mut self) {
        let Some(detector) = self.platform.element_detector.as_deref() else {
            return;
        };
        for result in detector.take_results() {
            if !self.element_mode
                || self.selection.is_some()
                || (self.element_only_window
                    && result.element.kind == iris_element::ElementKind::Accessible)
                || is_stale(&result, self.element_point, self.element_sequence)
            {
                continue;
            }
            self.element_sequence = result.sequence;
            let rect = result.element.rect;
            let point = result.query.point();
            self.element_result = Some(result);
            if rect.w >= 2
                && rect.h >= 2
                && self.drag_start.is_none()
                && self.resize_drag.is_none()
                && self.move_drag.is_none()
                && self.extend_drag.is_none()
                && self.draft_start.is_none()
                && self.polyline_points.is_empty()
                && !self.pointer_over_ui()
            {
                self.element_preview = Some(RectF::new(
                    (rect.x - self.monitor_bounds.x) as f32,
                    (rect.y - self.monitor_bounds.y) as f32,
                    rect.w as f32,
                    rect.h as f32,
                ));
                log::debug!("element preview: {rect:?} at {point:?}");
            }
            self.window.request_redraw();
        }
    }

    /// Drop QR markers and cancel any in-flight scan.
    pub(super) fn clear_qr(&mut self) {
        self.qr_codes.clear();
        self.qr_task.clear();
        self.qr_selection = None;
    }

    /// Text selected over the active OCR line boxes, in reading order.
    pub(super) fn selected_ocr_text(&self) -> Option<String> {
        let (doc, _) = self.active_ocr_text()?;
        let text = ocr_text::selected_text(doc, &self.ocr_text);
        (!text.is_empty()).then_some(text)
    }

    /// Open the OCR text context menu at the cursor when right-clicking an
    /// active OCR line box or an existing text selection.
    fn open_ocr_text_menu(&mut self) -> bool {
        let Some(selection) = self.selection else {
            return false;
        };
        if !selection.contains_point(self.cursor) {
            return false;
        }
        let Some((doc, offset)) = self.active_ocr_text() else {
            return false;
        };
        let on_text = ocr_text::hit_line(doc, offset, self.cursor).is_some();
        if !on_text && !self.ocr_text.is_active() && !self.ocr_mode() {
            return false;
        }
        self.ocr_menu = Some(self.cursor);
        self.ocr_menu_rect = None;
        self.window.request_redraw();
        true
    }

    /// Collect finished background recognition work.
    fn poll_recognition(&mut self) {
        if let Some(codes) = self.qr_task.take() {
            if self.qr_selection == self.selection.map(|rect| rect.to_rect_i()) {
                if !codes.is_empty() {
                    log::info!("QR scan: {} code(s) in selection", codes.len());
                }
                self.qr_codes = codes;
            }
            self.window.request_redraw();
        }
        let ocr_result = match self.ocr_task.as_mut() {
            Some(handle) => handle.try_take(),
            None => None,
        };
        if let Some(result) = ocr_result {
            self.ocr_task = None;
            self.popup.busy = false;
            self.ocr_text.clear();
            let selection_matches =
                self.ocr_selection == self.selection.map(|rect| rect.to_rect_i());
            if selection_matches {
                match result {
                    Ok(document) if !document.lines.is_empty() => {
                        let text = document.plain_text();
                        self.popup
                            .show(iris_i18n::t("OCR result"), text.clone(), text);
                        self.ocr_document = Some(document);
                    }
                    Ok(_) => {
                        self.ocr_document = None;
                        self.popup.show(
                            iris_i18n::t("OCR result"),
                            iris_i18n::t("(No text recognized)").into(),
                            String::new(),
                        );
                    }
                    Err(iris_ocr::OcrError::Cancelled) => {
                        // A newer request superseded this one.
                        self.ocr_document = None;
                    }
                    Err(err) => {
                        self.ocr_document = None;
                        self.popup
                            .show(iris_i18n::t("OCR failed"), err.to_string(), String::new());
                    }
                }
            } else {
                // The selection changed while OCR was running; do not show a
                // stale result for a different crop.
                self.ocr_document = None;
                self.popup.open = false;
            }
            self.window.request_redraw();
        }
    }

    /// Scan the annotation-free selection for QR codes on a worker thread.
    fn start_qr_detection(&mut self) {
        self.clear_qr();
        let Some(selection) = self.selection else {
            return;
        };
        let rect = selection.to_rect_i();
        let (clamped, rgba) = match self.renderer.read_base_crop(rect) {
            Ok(value) => value,
            Err(err) => {
                log::error!("QR crop failed: {err}");
                return;
            }
        };
        if clamped.is_empty() {
            return;
        }
        let origin_x = clamped.x as f32;
        let origin_y = clamped.y as f32;
        let width = clamped.width_u32();
        let height = clamped.height_u32();
        self.qr_selection = Some(rect);
        self.qr_task = AsyncResult::spawn(move || {
            let mut codes = recognition::detect_qr_codes(&rgba, width, height);
            for code in &mut codes {
                code.center.x += origin_x;
                code.center.y += origin_y;
            }
            codes
        });
        self.window.request_redraw();
    }

    /// Run OCR on the annotation-free selection through the shared worker and
    /// enter OCR text mode.
    pub(super) fn start_ocr(&mut self) {
        let Some(selection) = self.selection else {
            return;
        };
        self.ui.select_tool(Tool::Ocr);
        let rect = selection.to_rect_i();
        let (clamped, rgba) = match self.renderer.read_base_crop(rect) {
            Ok(value) => value,
            Err(err) => {
                self.popup
                    .show(iris_i18n::t("OCR failed"), err, String::new());
                self.window.request_redraw();
                return;
            }
        };
        if clamped.is_empty() {
            self.ui.select_tool(Tool::Select);
            return;
        }
        let width = clamped.width_u32();
        let height = clamped.height_u32();
        let crop = Crop {
            width,
            height,
            rgba: rgba.clone(),
        };
        self.auto_save(AutoSaveTrigger::Ocr, &crop);
        self.ocr_task = None;
        self.ocr_selection = Some(rect);
        self.ocr_offset = PointI {
            x: clamped.x,
            y: clamped.y,
        };
        self.ocr_document = None;
        self.ocr_text.clear();
        self.ocr_last_press = None;
        self.ocr_menu = None;
        self.ocr_menu_rect = None;
        self.popup
            .show(iris_i18n::t("OCR result"), String::new(), String::new());
        self.popup.busy = true;
        self.ocr_task = Some(self.ocr.submit(Arc::from(rgba), width, height));
        self.window.request_redraw();
    }
    /// Handle a left press on an OCR text atom: single click starts a drag
    /// selection, double click selects the word, triple click the whole line.
    fn press_ocr_text(&mut self, pos: ocr_text::OcrTextPos) {
        let now = Instant::now();
        let count = match self.ocr_last_press {
            Some((at, p, prev))
                if prev < 3
                    && at.elapsed() < Duration::from_millis(DOUBLE_CLICK_MS)
                    && (self.cursor.x - p.x).abs() <= DOUBLE_CLICK_PX
                    && (self.cursor.y - p.y).abs() <= DOUBLE_CLICK_PX =>
            {
                prev + 1
            }
            _ => 1,
        };
        self.ocr_last_press = Some((now, self.cursor, count));
        let active = self
            .selection
            .map(|rect| rect.to_rect_i())
            .is_some_and(|rect| self.ocr_selection == Some(rect));
        if !active {
            return;
        }
        let Some(doc) = self.ocr_document.as_ref() else {
            return;
        };
        match count {
            2 => {
                self.ocr_text.select_word(doc, pos);
            }
            3 => {
                self.ocr_text.select_line(doc, pos);
            }
            _ => self.ocr_text.begin(pos),
        }
    }

    /// Remove OCR boxes, highlighted text, context menu and result window while
    /// leaving the screenshot selection intact.
    pub(super) fn clear_ocr_result(&mut self) {
        self.ocr.cancel();
        self.ocr_task = None;
        self.ocr_selection = None;
        self.ocr_document = None;
        self.ocr_text.clear();
        self.ocr_last_press = None;
        self.ocr_menu = None;
        self.ocr_menu_rect = None;
        self.popup = ResultPopup::default();
        self.popup_rect = None;
        self.window.request_redraw();
    }

    /// Leave OCR text mode: cancel recognition, close the result window and
    /// drop the screenshot selection so nothing from the OCR flow remains.
    pub(super) fn exit_ocr_mode(&mut self) {
        if !self.ocr_mode() {
            return;
        }
        self.ui.select_tool(Tool::Select);
        self.clear_ocr_result();
        if self.selection.is_some() {
            self.selection = None;
            self.resize_drag = None;
            self.move_drag = None;
            self.extend_drag = None;
            self.hover_edge = None;
            self.last_click = None;
            self.ui.toolbar_rect = None;
            self.discard_annotations();
            self.clear_qr();
            self.element_preview = None;
            self.element_result = None;
            if self.element_detection_available() {
                self.element_mode = true;
                self.element_configured = false;
                self.configure_detector();
                self.request_element(ElementQuery::Hit(self.screen_point()));
            }
        }
        self.window.request_redraw();
    }

    /// Index of the QR marker under `cursor`, if any.
    fn qr_dot_at(&self, cursor: PointF) -> Option<usize> {
        let hit = 12.0 * self.scale();
        self.qr_codes.iter().position(|code| {
            let dx = code.center.x - cursor.x;
            let dy = code.center.y - cursor.y;
            dx * dx + dy * dy <= hit * hit
        })
    }
}

pub(super) fn next_group_tool(current: Tool, group: &[Tool]) -> Tool {
    match group.iter().position(|tool| *tool == current) {
        Some(index) => group[(index + 1) % group.len()],
        None => group[0],
    }
}

#[cfg(test)]
pub(super) fn hotkey_matches(
    binding: &Hotkey,
    key: &Key,
    physical: PhysicalKey,
    modifiers: ModifiersState,
) -> bool {
    hotkey_matches_with_sides(
        binding,
        key,
        physical,
        modifiers,
        &HeldModifierSides::default(),
    )
}

pub(super) fn hotkey_matches_with_sides(
    binding: &Hotkey,
    key: &Key,
    physical: PhysicalKey,
    modifiers: ModifiersState,
    sides: &HeldModifierSides,
) -> bool {
    let physical_name = physical_key_canonical(physical);
    hotkey_matches_resolved(binding, key, physical_name.as_deref(), modifiers, sides)
}

fn hotkey_matches_resolved(
    binding: &Hotkey,
    key: &Key,
    physical_name: Option<&str>,
    modifiers: ModifiersState,
    sides: &HeldModifierSides,
) -> bool {
    if !binding.is_bound() {
        return false;
    }
    let required: &Modifier = &binding.modifiers;
    let expected = binding.key.as_str();
    let key_matches = if expected.eq_ignore_ascii_case("Shift") {
        matches!(physical_name, Some("ShiftLeft" | "ShiftRight"))
            || matches!(key, Key::Named(NamedKey::Shift))
    } else if expected.eq_ignore_ascii_case("Control") {
        matches!(physical_name, Some("ControlLeft" | "ControlRight"))
    } else if expected.eq_ignore_ascii_case("Alt") {
        matches!(physical_name, Some("AltLeft" | "AltRight"))
    } else if expected.eq_ignore_ascii_case("Super") {
        matches!(physical_name, Some("SuperLeft" | "SuperRight"))
    } else if let Some(name) = physical_name {
        name.eq_ignore_ascii_case(expected)
    } else {
        logical_key_matches(expected, key)
    };
    if !key_matches {
        return false;
    }
    let standalone_family = match expected.to_ascii_lowercase().as_str() {
        "shift" | "shiftleft" | "shiftright" => Some(0),
        "control" | "controlleft" | "controlright" => Some(1),
        "alt" | "altleft" | "altright" => Some(2),
        "super" | "superleft" | "superright" => Some(3),
        _ => None,
    };
    if let Some(family) = standalone_family {
        return match family {
            0 => !modifiers.control_key() && !modifiers.alt_key() && !modifiers.super_key(),
            1 => !modifiers.shift_key() && !modifiers.alt_key() && !modifiers.super_key(),
            2 => !modifiers.shift_key() && !modifiers.control_key() && !modifiers.super_key(),
            _ => !modifiers.shift_key() && !modifiers.control_key() && !modifiers.alt_key(),
        };
    }
    if required.control != modifiers.control_key()
        || required.alt != modifiers.alt_key()
        || required.shift != modifiers.shift_key()
        || required.command != modifiers.super_key()
    {
        return false;
    }
    let side_ok =
        |required: iris_config::ModifierSide, actual: iris_config::ModifierSide| match required {
            iris_config::ModifierSide::Any => true,
            iris_config::ModifierSide::Left => actual == iris_config::ModifierSide::Left,
            iris_config::ModifierSide::Right => actual == iris_config::ModifierSide::Right,
        };
    if required.control && !side_ok(required.control_side, sides.control_side(true)) {
        return false;
    }
    if required.alt && !side_ok(required.alt_side, sides.alt_side(true)) {
        return false;
    }
    if required.shift && !side_ok(required.shift_side, sides.shift_side(true)) {
        return false;
    }
    if required.command && !side_ok(required.command_side, sides.super_side(true)) {
        return false;
    }
    true
}

fn physical_key_canonical(physical: PhysicalKey) -> Option<String> {
    let PhysicalKey::Code(code) = physical else {
        return None;
    };
    Some(match code {
        KeyCode::Escape => "Esc".into(),
        KeyCode::BracketLeft => "[".into(),
        KeyCode::BracketRight => "]".into(),
        other => {
            let debug = format!("{other:?}");
            if let Some(rest) = debug.strip_prefix("Key") {
                rest.to_string()
            } else if let Some(rest) = debug.strip_prefix("Digit") {
                rest.to_string()
            } else {
                debug
            }
        }
    })
}

fn logical_key_matches(expected: &str, key: &Key) -> bool {
    match key {
        Key::Character(text) => {
            let mut chars = text.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                return false;
            };
            let canonical = match ch {
                ' ' => "Space",
                ',' => "Comma",
                '.' => "Period",
                '/' => "Slash",
                '\\' => "Backslash",
                ';' => "Semicolon",
                '\'' => "Quote",
                '`' => "Backquote",
                '-' => "Minus",
                '=' => "Equal",
                '[' | '{' => "[",
                ']' | '}' => "]",
                _ => "",
            };
            if !canonical.is_empty() {
                canonical.eq_ignore_ascii_case(expected)
            } else {
                ch.is_ascii_alphanumeric()
                    && expected.len() == 1
                    && expected.eq_ignore_ascii_case(&ch.to_string())
            }
        }
        Key::Named(named) => {
            let canonical = match named {
                NamedKey::Tab => "Tab",
                NamedKey::Escape => "Esc",
                NamedKey::Space => "Space",
                NamedKey::Enter => "Enter",
                NamedKey::Backspace => "Backspace",
                NamedKey::Delete => "Delete",
                NamedKey::Insert => "Insert",
                NamedKey::Home => "Home",
                NamedKey::End => "End",
                NamedKey::PageUp => "PageUp",
                NamedKey::PageDown => "PageDown",
                NamedKey::ArrowUp => "ArrowUp",
                NamedKey::ArrowDown => "ArrowDown",
                NamedKey::ArrowLeft => "ArrowLeft",
                NamedKey::ArrowRight => "ArrowRight",
                NamedKey::Shift => "Shift",
                _ => return false,
            };
            canonical.eq_ignore_ascii_case(expected)
        }
        _ => false,
    }
}

fn handle_cursor(handle: Handle) -> CursorIcon {
    match handle {
        Handle::Corner(0) | Handle::Corner(2) => CursorIcon::NwseResize,
        Handle::Corner(1) | Handle::Corner(3) => CursorIcon::NeswResize,
        Handle::Edge(0) | Handle::Edge(2) => CursorIcon::NsResize,
        Handle::Edge(1) | Handle::Edge(3) => CursorIcon::EwResize,
        Handle::Rotate => CursorIcon::Crosshair,
        _ => CursorIcon::Grab,
    }
}

fn command_modifier(modifiers: ModifiersState) -> bool {
    #[cfg(target_os = "macos")]
    {
        modifiers.super_key()
    }
    #[cfg(not(target_os = "macos"))]
    {
        modifiers.control_key()
    }
}

/// Eight-way resize cursor for a point outside the selection: the eight
/// regions around the box (split by its edges, not its centre) pick the
/// horizontal, vertical or diagonal arrow pair.
pub(super) fn outside_resize_icon(rect: RectF, p: PointF) -> CursorIcon {
    let left = p.x < rect.x;
    let right = p.x > rect.right();
    let above = p.y < rect.y;
    let below = p.y > rect.bottom();
    match (left, right, above, below) {
        (true, _, true, _) | (_, true, _, true) => CursorIcon::NwseResize,
        (_, true, true, _) | (true, _, _, true) => CursorIcon::NeswResize,
        (_, _, true, _) | (_, _, _, true) => CursorIcon::NsResize,
        _ => CursorIcon::EwResize,
    }
}
