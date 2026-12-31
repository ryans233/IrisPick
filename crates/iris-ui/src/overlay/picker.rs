//! Magnifier / eyedropper sampling and actions.

use super::*;

impl OverlaySession {
    /// Read a cached patch of annotation-free pixels around the cursor.
    /// Readback blocks the GPU, so only re-read when the cursor leaves the
    /// currently cached patch.
    pub(super) fn refresh_picker_patch(&mut self) {
        if !self.picker.active(self.modifiers.alt_key()) {
            self.picker.patch = None;
            return;
        }
        let (cx, cy) = (self.cursor.x.floor() as i32, self.cursor.y.floor() as i32);
        let (w, h) = self.renderer.frame_size();
        if cx < 0 || cy < 0 || cx >= w as i32 || cy >= h as i32 {
            self.picker.patch = None;
            return;
        }
        if let Some(patch) = &self.picker.patch
            && patch.rect.x <= cx
            && cy >= patch.rect.y
            && cx < patch.rect.right()
            && cy < patch.rect.bottom()
        {
            return;
        }
        let half = 64i32;
        let rect = RectI::new(cx - half, cy - half, half * 2 + 1, half * 2 + 1)
            .intersect(&RectI::new(0, 0, w as i32, h as i32));
        if rect.is_empty() {
            return;
        }
        match self.renderer.read_base_crop(rect) {
            Ok((clamped, rgba)) if !clamped.is_empty() => {
                self.picker.patch = Some(PickerPatch {
                    rect: clamped,
                    rgba,
                });
            }
            Ok(_) => self.picker.patch = None,
            Err(err) => {
                log::debug!("picker readback: {err}");
                self.picker.patch = None;
            }
        }
    }

    pub(super) fn sync_cursor_to_platform(&mut self) {
        let Some(position) = self.platform.window.cursor_position() else {
            return;
        };
        let max_x = (self.renderer.frame_size().0 as i32 - 1).max(0) as f32;
        let max_y = (self.renderer.frame_size().1 as i32 - 1).max(0) as f32;
        self.cursor.x = ((position.x - self.monitor_bounds.x) as f32).clamp(0.0, max_x);
        self.cursor.y = ((position.y - self.monitor_bounds.y) as f32).clamp(0.0, max_y);
    }

    pub(super) fn nudge_picker_cursor(&mut self, dx: f32, dy: f32) {
        // A screenshot opened by a global hotkey may never see a CursorMoved
        // event, so self.cursor can still be the (0, 0) default from prepare().
        // Read the live OS position before any warp; otherwise Alt+A (or the
        // trailing A of a Ctrl+Alt+A hotkey) teleports the pointer to the
        // monitor's top-left corner.
        self.sync_cursor_to_platform();
        let (w, h) = self.frame_bounds();
        self.cursor.x = (self.cursor.x + dx).clamp(0.0, (w - 1.0).max(0.0));
        self.cursor.y = (self.cursor.y + dy).clamp(0.0, (h - 1.0).max(0.0));
        // winit's set_cursor_position takes window-relative coordinates. The
        // overlay window sits at monitor_bounds and self.cursor is already
        // frame-relative; adding monitor_bounds double-counts the window
        // origin on secondary monitors and can warp the pointer off-screen.
        if let Err(err) = self.window.set_cursor_position(PhysicalPosition::new(
            self.cursor.x as i32,
            self.cursor.y as i32,
        )) {
            log::debug!("picker cursor warp: {err}");
        }
        // Apply the new position to an in-progress gesture immediately, so
        // holding a selection edge while nudging with WASD resizes live.
        // (set_cursor_position also emits CursorMoved, but relying on that
        // makes the update lag / depend on the OS event ordering.)
        self.on_cursor_moved();
        self.picker.patch = None;
        self.window.request_redraw();
    }

    /// Copy the sampled colour, or apply it to the active annotation tool.
    pub(super) fn pick_color(&mut self) {
        let Some([r, g, b]) = self.picker.rgb(self.cursor) else {
            return;
        };
        if self.ui.tool != Tool::Select {
            self.ui.custom_color = [r, g, b];
            self.ui.custom_active = true;
            self.ui.remember_style();
            if let Some(index) = self.selected {
                self.push_history();
                self.apply_style_to(index);
                self.rebuild_canvas();
            }
            self.picker.status = Some((iris_i18n::t("Color applied").into(), Instant::now()));
        } else {
            let format = self.picker.format();
            let text = iris_core::color_format::format_color(format, r, g, b);
            match self.platform.clipboard.copy_text(&text) {
                Ok(()) => self.ui.close_requested = true,
                Err(err) => log::error!("copy color: {err}"),
            }
        }
        self.window.request_redraw();
    }

    fn picker_hint(&self) -> Option<String> {
        let s = &self.picker.settings;
        if !s.magnifier_hints {
            return None;
        }
        let shortcuts = &self.shortcuts;
        let mut parts = Vec::new();
        let move_keys = [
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
        if !move_keys.is_empty() {
            parts.push(iris_i18n::tf(
                "{keys} move",
                &[("keys", &move_keys.join("/"))],
            ));
        }
        let format = shortcuts.get(ShotShortcutId::CycleColorFormat);
        if format.is_bound() {
            parts.push(iris_i18n::tf("{key} format", &[("key", &format.label())]));
        }
        let pick = shortcuts.get(ShotShortcutId::PickColor);
        if pick.is_bound() {
            parts.push(iris_i18n::tf("{key} pick", &[("key", &pick.label())]));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    pub(super) fn picker_view(&self, element: Option<&ElementDetection>) -> Option<PickerView> {
        if !self.picker.active(self.modifiers.alt_key()) || self.picker.patch.is_none() {
            return None;
        }
        let s = &self.picker.settings;
        let status = self.picker.status.as_ref().and_then(|(text, at)| {
            (at.elapsed() < Duration::from_millis(1600)).then(|| text.clone())
        });
        Some(PickerView {
            rgb: self.picker.rgb(self.cursor),
            patch: self
                .picker
                .patch
                .as_ref()
                .map(|patch| (patch.rect, patch.rgba.clone())),
            coordinate: self.screen_point(),
            coordinates: s.magnifier_coordinates,
            format: self.picker.format(),

            zoom: s.magnifier_zoom,
            grid: s.magnifier_grid,
            crosshair: s.magnifier_crosshair,
            center_box: s.magnifier_center_box,
            selection_outline: s.magnifier_selection.then_some(self.selection).flatten(),
            guide_color: s.magnifier_guide_color,
            smooth: s.magnifier_smooth,
            hint: self.picker_hint(),
            status,
            element: element.map(|info| {
                let el = &info.element;
                PickerElement {
                    title: if el.title.is_empty() {
                        el.class.clone()
                    } else {
                        el.title.clone()
                    },
                    kind_label: el.kind.label().to_string(),
                    size_label: format!("{}×{}", el.rect.w, el.rect.h),
                    process: el.process.clone(),
                    timing: iris_i18n::tf(
                        "queue {queue} ms · detect {detect} ms",
                        &[
                            ("queue", &info.queue_wait_ms.to_string()),
                            ("detect", &info.detection_ms.to_string()),
                        ],
                    ),
                }
            }),
        })
    }
}
