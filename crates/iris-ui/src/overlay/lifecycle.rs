//! Overlay window lifecycle: prepare, attach, restart, park and pointer
//! ownership helpers.

use super::*;

impl Drop for OverlaySession {
    fn drop(&mut self) {
        // The resident backend and existing pins can outlive this overlay.
        self.release_control_detection();
    }
}

impl OverlaySession {
    pub fn window(&self) -> &Window {
        &self.window
    }

    /// Override runtime settings (including save policy). Call before attach.
    pub fn set_runtime_settings(&mut self, settings: iris_config::RuntimeSettings) {
        self.save = settings.save.clone();
        self.ui.apply_defaults(&settings.tool_defaults);
        self.shortcuts = settings.shot_shortcuts.clone();
        self.picker.settings = settings.clone();
        self.show_shortcut_hints = settings.show_shortcut_hints;
        self.win_uia = settings.win_uia;
        // Linux-only preferences: ignore them on other platforms so a shared
        // settings file or `IRISPICK_LINUX_*` env never alters macOS/Windows
        // element detection.
        let linux = cfg!(target_os = "linux");
        let enabled = !linux || settings.linux_elements;
        if !enabled || self.selection.is_some() {
            self.release_control_detection();
        } else if !self.elements_enabled {
            self.element_mode = true;
        }
        self.elements_enabled = enabled;
        self.atspi_enabled = linux && settings.linux_atspi;
        self.element_only_window = linux && !self.atspi_enabled;
        self.element_configured = false;
        if !self.elements_enabled {
            self.element_mode = false;
            self.element_preview = None;
            self.element_result = None;
        }
        if self.element_mode && self.selection.is_none() {
            self.configure_detector();
            self.request_initial_control();
        }
    }

    /// Mark when the user requested this shot. The overlay logs the elapsed
    /// time from here to the first presented frame, not just its own setup.
    pub fn set_shot_requested_at(&mut self, requested_at: Instant) {
        self.shot_requested_at = Some(requested_at);
    }

    /// Keep the magnifier visible without holding Alt/Option.
    pub fn set_picker_always_visible(&mut self, always: bool) {
        self.picker.always_show = always;
        self.window.request_redraw();
    }

    /// Renderer used by this overlay.
    pub fn renderer(&self) -> &dyn OverlayRenderer {
        self.renderer.as_ref()
    }

    /// Mutable renderer access for diagnostic preview parity checks.
    pub fn renderer_mut(&mut self) -> &mut dyn OverlayRenderer {
        self.renderer.as_mut()
    }

    /// Monitor this overlay was prepared for.
    pub fn monitor_handle(&self) -> isize {
        self.monitor
    }

    /// True when a render failed (device/surface lost); the GPU must not be
    /// retained for reuse.
    pub fn render_failed(&self) -> bool {
        self.render_failed
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Hide the window and drop per-annotation resources. The frozen-frame
    /// textures stay allocated so a repeat inside the park window only writes
    /// new pixels into them.
    pub fn park(&mut self) {
        self.release_control_detection();
        self.window.set_visible(false);
        self.renderer.park();
        self.reset_transient();
    }

    /// Warm backend resources that are only created on demand (wgpu effect
    /// pipelines) while the overlay window is hidden in its park window.
    pub fn prewarm_effects(&mut self) {
        self.renderer.prewarm_effects();
    }

    /// Second park stage: release the swapchain and egui target while keeping
    /// the frozen frame textures for a zero-allocation warm restart.
    pub fn trim_parked(&mut self) {
        if self.trimmed || self.active {
            return;
        }
        self.renderer.trim();
        self.trimmed = true;
        log::info!("park: swapchain and egui target trimmed to 1x1");
    }

    /// Clear the per-shot UI state without touching GPU allocations.
    fn reset_transient(&mut self) {
        self.active = false;
        self.deadline = None;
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
        self.last_effect_preview = None;
        self.style_edit_active = false;
        self.style_dirty = false;
        self.left_down = false;
        self.pending_text_edit = None;
        self.handle_marks.clear();
        self.hot_handle = None;
        self.number_next = 1;
        self.text_editor = None;
        self.prompt = None;
        self.confirm_clear = false;
        self.text_editor_rect = None;
        self.prompt_rect = None;
        self.drag_start = None;
        self.selection = None;
        self.resize_drag = None;
        self.move_drag = None;
        self.extend_drag = None;
        self.hover_edge = None;
        self.last_click = None;
        self.last_press = None;
        self.click_commit = None;
        self.auto_saved = false;
        // Element detection is part of the screenshot mode from the start;
        // `W` only turns it off/on again (e.g. to draw a manual selection).
        self.element_mode = self.elements_enabled && self.platform.element_detector.is_some();
        self.element_only_window = cfg!(target_os = "linux") && !self.atspi_enabled;
        self.element_configured = false;
        self.element_preview = None;
        self.element_result = None;
        self.element_sequence = 0;
        if let Some(detector) = self.platform.element_detector.as_deref() {
            detector.reset_cache();
        }
        self.ui.close_requested = false;
        self.ui.toolbar_rect = None;
        self.ui.menu_rect = None;
        self.show_tone_panel = false;
        self.tone_dirty = false;
        self.tone_panel_rect = None;
        self.tone_map = ToneMapUi::default();
        self.clear_qr();
        self.ocr.cancel();
        self.ocr_task = None;
        self.ocr_selection = None;
        self.ocr_document = None;
        self.ocr_offset = PointI { x: 0, y: 0 };
        self.ocr_text.clear();
        self.ocr_last_press = None;
        self.ocr_menu = None;
        self.ocr_menu_rect = None;
        self.popup = ResultPopup::default();
        self.popup_rect = None;
        self.picker.patch = None;
        self.picker.status = None;
        self.picker_defer_sample = true;
        self.show_shortcut_hints = self.picker.settings.show_shortcut_hints;
        self.hint_close_rect = None;
        self.hint_close_prompt = false;
        self.pending_action = None;
        self.ui.select_tool(Tool::Select);
    }

    /// Reuse the parked window for a new frame. The monitor, frame format and
    /// surface encode mode must all match; otherwise the caller must rebuild.
    pub fn restart(&mut self, frame: &mut CapturedFrame) -> Result<(), String> {
        if frame.monitor.native_handle != self.monitor {
            return Err("monitor changed".into());
        }
        if !self.renderer.accepts_frame(frame) {
            return Err("display mode changed".into());
        }
        if self.trimmed {
            self.renderer.restore()?;
            self.trimmed = false;
        }
        // The window is already hidden. Drop only the previous scRGB source and
        // reset state; the base/composite pair is overwritten in place, so the
        // repeat path allocates no 4K textures and takes no GPU wait.
        self.renderer.release_source();
        self.reset_transient();
        self.configure_detector();
        self.sync_cursor_to_platform();
        self.renderer.upload_frame(frame)?;
        // Present a clean, annotation-free frame while the window is still
        // hidden so DWM cannot flash the previous shot's surface on reveal.
        if self.platform.window.can_present_before_show()
            && let Err(err) = self.renderer.render(None)
        {
            log::debug!("pre-show render failed: {err}");
        }
        self.tone = *self.renderer.tone();
        self.tone_default = iris_core::color::load_app_tonemap(&frame.color_state);
        self.active = true;
        self.revealed = false;
        self.occluded_retries = 0;
        let preview = self.snapshot_preview(frame);
        self.platform
            .window
            .show_overlay_snapshot(&self.window, frame, preview.as_ref());
        self.window.set_visible(true);
        self.window.focus_window();
        self.platform.window.overlay_shown(&self.window);
        self.request_initial_control();
        self.window.request_redraw();
        // Winit may not deliver the first RedrawRequested until an input event
        // on some macOS window states. Keep a short retry deadline so the
        // first frame cannot depend on the user moving the mouse.
        self.deadline = Some(Instant::now() + std::time::Duration::from_millis(16));
        Ok(())
    }

    /// Create the window/surface/device/pipelines without a captured frame.
    /// The caller can capture meanwhile and then call [`Self::attach`].
    pub fn prepare(
        event_loop: &ActiveEventLoop,
        monitor: MonitorInfo,
        owner: Option<isize>,
        platform: Platform,
        ocr: Arc<OcrService>,
        host: &mut dyn RendererHost,
    ) -> Result<Self, String> {
        log::debug!("overlay: creating window");
        let t_init = std::time::Instant::now();
        let bounds = monitor.bounds_phys;
        let native_handle = monitor.native_handle;
        let frame_size = (bounds.w.max(0) as u32, bounds.h.max(0) as u32);
        let color_state = monitor
            .hdr
            .map(|h| h.color_state())
            .unwrap_or(ColorState::SDR);
        let attrs = Window::default_attributes()
            .with_title("IrisPick Overlay")
            .with_decorations(false)
            .with_resizable(false)
            .with_position(PhysicalPosition::new(bounds.x, bounds.y))
            .with_inner_size(PhysicalSize::new(frame_size.0, frame_size.1))
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_active(true)
            .with_visible(false);
        let attrs = platform.window.overlay_attributes(attrs, owner, &monitor);
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|e| format!("create_window: {e}"))?,
        );
        window.set_cursor(CursorIcon::Crosshair);
        platform.window.prepare_overlay(&window);
        // macOS: correct for winit's mixed-DPI window creation bug by setting
        // the frame natively in point space (all other platforms no-op).
        platform.window.place_overlay(&window, &monitor);

        let t_window = t_init.elapsed();

        let size = (frame_size.0.max(1), frame_size.1.max(1));
        let win_scale = window.scale_factor() as f32;
        // The monitor's scale matches `bounds_phys` and is authoritative for
        // the frame: winit can report another display's scale for newly
        // created hidden windows on mixed-DPI desktops (and an integer output
        // scale on fractional Wayland).
        let scale = if monitor.scale > 0.0 && (win_scale - monitor.scale).abs() > 0.01 {
            log::debug!(
                "overlay scale: winit={win_scale} monitor={} — using monitor scale",
                monitor.scale
            );
            monitor.scale
        } else {
            win_scale
        };
        let renderer = host.create(RendererInit {
            window: window.clone(),
            size,
            scale,
            color_state,
            monitor_handle: native_handle,
            adapter_luid: monitor.adapter_luid,
            window_handle: platform.window.native_handle(&window),
            display_handle: Some(event_loop.owned_display_handle()),
        })?;
        let tone_default = iris_core::color::load_app_tonemap(&color_state);
        let tone = *renderer.tone();
        log::info!(
            "overlay init: window={} ms total={} ms",
            t_window.as_millis(),
            t_init.elapsed().as_millis()
        );

        let state = Self {
            window,
            renderer,
            platform,
            ocr,
            ui: UiState::default(),
            picker: ColorPicker::new(iris_config::RuntimeSettings::default()),
            save: iris_config::SaveSettings::default(),
            shortcuts: ShotShortcuts::default(),
            auto_saved: false,
            show_shortcut_hints: true,
            picker_defer_sample: true,
            hint_close_rect: None,
            hint_close_prompt: false,
            pending_action: None,
            raster: MaskRasterizer::new(),
            raster_cache: Vec::new(),
            win_uia: false,
            // Detector setup needs the user's runtime preferences first.
            elements_enabled: false,
            annotations: Vec::new(),
            history: Vec::new(),
            redo: Vec::new(),
            draft: None,
            draft_start: None,
            shift_anchor: None,
            polyline_points: Vec::new(),
            polyline_press: None,
            selected: None,
            drag: None,
            editing_effect: None,
            last_drag_rebuild: None,
            last_effect_preview: None,
            style_edit_active: false,
            style_dirty: false,
            left_down: false,
            pending_text_edit: None,
            handle_marks: Vec::new(),
            hot_handle: None,
            number_next: 1,
            text_editor: None,
            prompt: None,
            confirm_clear: false,
            tone,
            tone_default,
            tone_map: ToneMapUi::default(),
            show_tone_panel: false,
            tone_dirty: false,
            tone_panel_rect: None,
            text_editor_rect: None,
            prompt_rect: None,
            monitor: native_handle,
            monitor_bounds: bounds,
            atspi_enabled: false,
            element_mode: true,
            element_configured: false,
            element_preview: None,
            element_only_window: false,
            element_result: None,
            element_sequence: 0,
            element_point: PointI { x: 0, y: 0 },
            active: false,
            revealed: false,
            shot_requested_at: None,
            occluded_retries: 0,
            render_failed: false,
            trimmed: false,
            cursor: PointF::default(),
            modifiers: ModifiersState::empty(),
            modifier_sides: HeldModifierSides::default(),
            drag_start: None,
            selection: None,
            resize_drag: None,
            move_drag: None,
            extend_drag: None,
            hover_edge: None,
            last_click: None,
            last_press: None,
            click_commit: None,
            qr_codes: Vec::new(),
            qr_task: AsyncResult::default(),
            qr_selection: None,
            ocr_task: None,
            ocr_selection: None,
            ocr_document: None,
            ocr_offset: PointI { x: 0, y: 0 },
            ocr_text: ocr_text::OcrTextSelection::default(),
            ocr_last_press: None,
            ocr_menu: None,
            ocr_menu_rect: None,
            popup: ResultPopup::default(),
            popup_rect: None,
            deadline: None,
        };

        Ok(state)
    }

    /// Replace the annotation stack from a diagnostic harness and rebuild the
    /// canvas. Used by `--renderer-diff`; user input never calls this.
    pub fn set_test_annotations(&mut self, annotations: Vec<Annotation>) {
        self.annotations = annotations;
        self.selected = None;
        self.handle_marks.clear();
        self.rebuild_canvas();
    }

    /// Upload the captured frame and show the prepared overlay.
    pub fn attach(&mut self, frame: &mut CapturedFrame) -> Result<(), String> {
        if !self.renderer.accepts_frame(frame) {
            return Err("frame size changed".into());
        }
        let started = Instant::now();
        // Hotkey-triggered shots never generate a CursorMoved event, so keep
        // the picker/crosshair at the real pointer instead of (0, 0). The warm
        // restart path already does the same sync.
        self.sync_cursor_to_platform();
        self.renderer.upload_frame(frame)?;
        // Clear any stale swapchain content (including the previous shot's
        // annotations) before the window becomes visible.
        if self.platform.window.can_present_before_show()
            && let Err(err) = self.renderer.render(None)
        {
            log::debug!("pre-show render failed: {err}");
        }
        let t_upload = started.elapsed();
        self.tone = *self.renderer.tone();
        self.tone_default = iris_core::color::load_app_tonemap(&frame.color_state);
        self.active = true;
        self.revealed = false;
        self.occluded_retries = 0;
        let preview = self.snapshot_preview(frame);
        self.platform
            .window
            .show_overlay_snapshot(&self.window, frame, preview.as_ref());
        self.window.set_visible(true);
        let t_show = started.elapsed();
        self.window.focus_window();
        let t_focus = started.elapsed();
        self.platform.window.overlay_shown(&self.window);
        self.configure_detector();
        self.request_initial_control();
        self.window.request_redraw();
        self.deadline = Some(Instant::now() + std::time::Duration::from_millis(16));
        log::info!(
            "attach: upload={} ms show={} ms focus={} ms shown={} ms total={} ms",
            t_upload.as_millis(),
            (t_show - t_upload).as_millis(),
            (t_focus - t_show).as_millis(),
            (started.elapsed() - t_focus).as_millis(),
            started.elapsed().as_millis()
        );
        Ok(())
    }

    pub fn new(
        event_loop: &ActiveEventLoop,
        mut frame: CapturedFrame,
        demo: bool,
        owner: Option<isize>,
        platform: Platform,
        ocr: Arc<OcrService>,
        host: &mut dyn RendererHost,
    ) -> Result<Self, String> {
        let mut state = Self::prepare(
            event_loop,
            frame.monitor.clone(),
            owner,
            platform.clone(),
            ocr.clone(),
            host,
        )?;
        let can_recapture = frame.shared.as_ref().is_some_and(|s| s.allows_recapture());
        if let Err(error) = state.attach(&mut frame) {
            // Import consumes the shared handle. Other failures (e.g. window
            // placement or size) must not start another capture or picker.
            if !can_recapture || frame.shared.is_some() || !frame.bytes.is_empty() {
                return Err(error);
            }
            log::warn!("shared frame import failed ({error}), retrying with CPU pixels");
            drop(state);
            host.expire();
            let result = platform.capture.capture(&frame.monitor, false);
            platform.capture.end_capture();
            frame = result.map_err(|e| format!("CPU recapture after import failure: {e}"))?;
            state = Self::prepare(
                event_loop,
                frame.monitor.clone(),
                owner,
                platform,
                ocr,
                host,
            )?;
            state.attach(&mut frame)?;
        }
        if demo {
            state.selection = Some(RectF::new(
                0.0,
                0.0,
                frame.width as f32,
                frame.height as f32,
            ));
            state.annotations.push(Annotation::Geometry {
                rect: RectF::new(400.0, 400.0, 400.0, 300.0),
                shape: GeometryShape::Rect,
                corner: 12.0,
                start_deg: 0.0,
                sweep_deg: 360.0,
                inner: 0.0,
                stroke: Stroke::new(LinearRgba::opaque(1.0, 0.0382, 0.0265), 8.0),
                fill: None,
                rotation: 0.0,
            });
            state.annotations.push(Annotation::Effect {
                area: EffectArea::Rect(RectF::new(1000.0, 400.0, 300.0, 200.0)),
                mode: MosaicMode::Mosaic,
                strength: 16.0,
                color: LinearRgba::opaque(0.0, 0.0, 0.0),
                corner: 0.0,
                rotation: 0.0,
            });
            // Covers the rectangle's bottom stroke: the blur bleeds it upward.
            state.annotations.push(Annotation::Effect {
                area: EffectArea::Rect(RectF::new(400.0, 640.0, 400.0, 120.0)),
                mode: MosaicMode::Blur,
                strength: 12.0,
                color: LinearRgba::opaque(0.0, 0.0, 0.0),
                corner: 0.0,
                rotation: 0.0,
            });
            state.rebuild_canvas();
        }
        Ok(state)
    }

    fn pointer_over_toolbar(&self) -> bool {
        let Some(rect) = self.ui.toolbar_rect else {
            return false;
        };
        let scale = self.scale();
        rect.contains(egui::pos2(self.cursor.x / scale, self.cursor.y / scale))
    }

    /// Toolbar, popups, editors or the live curve panel own the pointer.
    ///
    /// The preview layer is a full-screen egui layer, so a raw
    /// `egui_wants_pointer_input()` check would make the whole canvas
    /// un-clickable. Ignore that layer and only defer to real UI layers.
    pub(super) fn pointer_over_ui(&self) -> bool {
        let scale = self.scale();
        let point = egui::pos2(self.cursor.x / scale, self.cursor.y / scale);
        if let Some(layer) = self.renderer.egui_ctx().layer_id_at(point) {
            let preview =
                layer.id == panels::preview_layer().id || layer.id == panels::picker_layer().id;
            if layer.order != egui::Order::Background && !preview {
                return true;
            }
        }
        if self.pointer_over_toolbar() {
            return true;
        }
        if self.ui.menu_rect.is_some_and(|rect| {
            rect.contains(egui::pos2(
                self.cursor.x / self.scale(),
                self.cursor.y / self.scale(),
            ))
        }) {
            return true;
        }
        let scale = self.scale();
        let point = egui::pos2(self.cursor.x / scale, self.cursor.y / scale);
        if self.popup_rect.is_some_and(|rect| rect.contains(point)) {
            return true;
        }
        if self
            .tone_panel_rect
            .is_some_and(|rect| rect.contains(point))
        {
            return true;
        }
        if self
            .text_editor_rect
            .is_some_and(|rect| rect.contains(point))
        {
            return true;
        }
        self.prompt_rect.is_some_and(|rect| rect.contains(point))
    }
}
