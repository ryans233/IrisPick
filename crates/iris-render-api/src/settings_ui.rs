//! Backend-neutral settings window content.
//!
//! The panel edits the same config structs the app uses at runtime. It knows
//! nothing about GPU APIs or the OS: the host supplies egui input/output and
//! the app owns the optional apply callback.

use egui::{Color32, ComboBox, DragValue, RichText, Sense, TextureHandle, TextureOptions, Ui};
use iris_config::{
    CapabilityItem, CapabilityState, Hotkey, HotkeySettings, LanguageSetting, Modifier,
    ModifierSide, RuntimeSettings, ShotShortcutId, SystemAction, SystemDiagnostics, ToolDefaults,
    export_json, import_json, load_settings_file, save_settings_file,
};
use iris_core::ColorFormat;
use iris_core::color::{self, ANNOTATION_PALETTE, ToneMapSettings};
use iris_core::color_format::format_color;
use iris_core::export::SaveFormat;
use iris_core::hdr_preview::{HdrPreviewImage, builtin_previews};
use winit::event::{ElementState as WinitElementState, WindowEvent};
use winit::keyboard::{KeyCode, ModifiersState as WinitModifiersState, PhysicalKey};
use winit::window::Window;

use crate::simple_window::SimpleUi;

type ApplyFn =
    Box<dyn FnMut(&RuntimeSettings, &HotkeySettings, &ToneMapSettings) -> Result<(), String>>;

const BG: Color32 = Color32::from_rgb(21, 21, 24);
const NAV_BG: Color32 = Color32::from_rgb(16, 16, 19);
const CARD: Color32 = Color32::from_rgb(29, 29, 34);
const CARD_BORDER: Color32 = Color32::from_rgb(46, 46, 54);
const FIELD_BG: Color32 = Color32::from_rgb(21, 21, 25);
const FIELD_BORDER: Color32 = Color32::from_rgb(62, 62, 73);
const TEXT: Color32 = Color32::from_rgb(230, 230, 236);
const MUTED: Color32 = Color32::from_rgb(145, 145, 156);
const ACCENT: Color32 = Color32::from_rgb(124, 140, 248);
const ACCENT_DIM: Color32 = Color32::from_rgb(53, 59, 104);
const ERROR: Color32 = Color32::from_rgb(240, 122, 122);
const WARN: Color32 = Color32::from_rgb(235, 190, 110);
const OK: Color32 = Color32::from_rgb(140, 215, 155);

/// Width of the label column in a settings row.
const LABEL_W: f32 = 150.0;
/// Width of the control column for compact controls.
const CONTROL_W: f32 = 200.0;
/// Below this content width the annotations page collapses to one column.
const TWO_COLUMN_MIN: f32 = 800.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Hotkeys,
    Capture,
    Annotations,
    Pin,
    Save,
    Hdr,
    Advanced,
    Diagnostics,
    Manage,
}

impl Tab {
    /// Sidebar groups, in display order.
    const GROUPS: [(&'static str, &'static [Tab]); 3] = [
        (
            "Interaction",
            &[Tab::Hotkeys, Tab::Capture, Tab::Annotations, Tab::Pin],
        ),
        ("Output", &[Tab::Save, Tab::Hdr]),
        ("System", &[Tab::Advanced, Tab::Diagnostics, Tab::Manage]),
    ];

    fn label(self) -> &'static str {
        match self {
            Tab::Hotkeys => iris_i18n::t("Hotkeys"),
            Tab::Capture => iris_i18n::t("Screenshot"),
            Tab::Annotations => iris_i18n::t("Annotations"),
            Tab::Pin => iris_i18n::t("Pin"),
            Tab::Save => iris_i18n::t("Save"),
            Tab::Hdr => "HDR",
            Tab::Advanced => iris_i18n::t("Advanced"),
            Tab::Diagnostics => iris_i18n::t("Diagnostics"),
            Tab::Manage => iris_i18n::t("Manage"),
        }
    }

    fn title(self) -> &'static str {
        match self {
            Tab::Hotkeys => iris_i18n::t("Hotkeys & Screenshot Shortcuts"),
            Tab::Capture => iris_i18n::t("Screenshot & Picker"),
            Tab::Annotations => iris_i18n::t("Annotation Defaults"),
            Tab::Pin => iris_i18n::t("Pin Windows"),
            Tab::Save => iris_i18n::t("Save Policy"),
            Tab::Hdr => "HDR → SDR",
            Tab::Advanced => iris_i18n::t("Advanced"),
            Tab::Diagnostics => iris_i18n::t("System Diagnostics"),
            Tab::Manage => iris_i18n::t("Settings Document"),
        }
    }

    fn description(self) -> &'static str {
        match self {
            Tab::Hotkeys => iris_i18n::t(
                "Global hotkeys start a screenshot or pin at any time; screenshot shortcuts work inside the overlay and apply immediately.",
            ),
            Tab::Capture => iris_i18n::t(
                "Magnifier, color picker and interface hints while framing a screenshot.",
            ),
            Tab::Annotations => iris_i18n::t(
                "Initial style for new annotations; existing annotations are unchanged.",
            ),
            Tab::Pin => iris_i18n::t("Default appearance and text layout for pin windows."),
            Tab::Save => iris_i18n::t("File name templates, image formats and auto-save."),
            Tab::Hdr => iris_i18n::t("HDR to SDR mapping curve and preview."),
            Tab::Advanced => iris_i18n::t(
                "Language, updates, render backend, keep-warm cache and element detection.",
            ),
            Tab::Diagnostics => {
                iris_i18n::t("Detected platform capabilities, permissions and runtime features.")
            }
            Tab::Manage => iris_i18n::t("Import, export and back up the complete settings."),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordTarget {
    Global(usize),
    Shot(ShotShortcutId),
}

#[derive(Debug, Clone, Copy, Default)]
struct HeldModifierSides {
    shift_left: bool,
    shift_right: bool,
    control_left: bool,
    control_right: bool,
    alt_left: bool,
    alt_right: bool,
    super_left: bool,
    super_right: bool,
}

impl HeldModifierSides {
    fn update(&mut self, code: KeyCode, pressed: bool) -> bool {
        match code {
            KeyCode::ShiftLeft => self.shift_left = pressed,
            KeyCode::ShiftRight => self.shift_right = pressed,
            KeyCode::ControlLeft => self.control_left = pressed,
            KeyCode::ControlRight => self.control_right = pressed,
            KeyCode::AltLeft => self.alt_left = pressed,
            KeyCode::AltRight => self.alt_right = pressed,
            KeyCode::SuperLeft => self.super_left = pressed,
            KeyCode::SuperRight => self.super_right = pressed,
            _ => return false,
        }
        true
    }

    fn clear_released(&mut self, modifiers: WinitModifiersState) {
        if !modifiers.shift_key() {
            self.shift_left = false;
            self.shift_right = false;
        }
        if !modifiers.control_key() {
            self.control_left = false;
            self.control_right = false;
        }
        if !modifiers.alt_key() {
            self.alt_left = false;
            self.alt_right = false;
        }
        if !modifiers.super_key() {
            self.super_left = false;
            self.super_right = false;
        }
    }

    fn resolve(left: bool, right: bool) -> ModifierSide {
        match (left, right) {
            (true, false) => ModifierSide::Left,
            (false, true) => ModifierSide::Right,
            _ => ModifierSide::Any,
        }
    }
}

fn canonical_key_name(code: KeyCode) -> String {
    match code {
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
    }
}

fn alt_key_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Option"
    } else {
        "Alt"
    }
}

fn global_key_supported(key: &str) -> bool {
    if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return true;
    }
    key.strip_prefix('F')
        .and_then(|digits| digits.parse::<u8>().ok())
        .is_some_and(|number| (1..=12).contains(&number))
}

/// Editable application settings, presented as a single egui window body.
pub struct SettingsUi {
    runtime: RuntimeSettings,
    hotkeys: HotkeySettings,
    tone: ToneMapSettings,
    /// Display-derived defaults for the current monitor (`ToneMapSettings::for_frame`);
    /// HDR-tab reset and preset loads fall back to these instead of hardcoded 203/1000.
    tone_defaults: ToneMapSettings,
    apply: Option<ApplyFn>,
    /// False in Windows D3D11-only builds; hides the wgpu backend option.
    wgpu_available: bool,
    /// Which platform-specific settings cards to show.
    settings_platform: iris_config::SettingsPlatform,
    /// Detected platform/session capabilities for the Diagnostics page.
    system_diagnostics: Option<SystemDiagnostics>,
    diagnostics_provider: Option<Box<dyn Fn() -> SystemDiagnostics>>,
    /// Interface language the cached diagnostics snapshot was collected in.
    diagnostics_language: Option<iris_i18n::Language>,
    system_action_handler: Option<Box<dyn Fn(SystemAction)>>,
    /// Last applied document, used for dirty/restart indicators.
    baseline_runtime: RuntimeSettings,
    baseline_hotkeys: HotkeySettings,
    baseline_tone: ToneMapSettings,
    confirm_close: bool,
    /// Snapshot of the current page before 「恢复默认」, for one-click undo.
    tab_reset_backup: Option<(Tab, RuntimeSettings, HotkeySettings, ToneMapSettings)>,

    tab: Tab,
    recording: Option<RecordTarget>,
    pending_modifier: Option<(RecordTarget, String)>,
    held_sides: HeldModifierSides,
    native_modifiers: WinitModifiersState,
    swallow_recorded_key: bool,
    text_family: String,
    cleanup_enabled: bool,
    cleanup_days: u32,
    json_text: String,
    status: String,
    status_error: bool,

    presets: Vec<(String, std::path::PathBuf)>,
    preset_index: usize,
    preset_name: String,

    previews: Vec<HdrPreviewImage>,
    preview_index: usize,
    preview: Option<TextureHandle>,
    preview_sig: Option<(usize, [u32; 7])>,
}

impl SettingsUi {
    pub fn new(runtime: RuntimeSettings, hotkeys: HotkeySettings, tone: ToneMapSettings) -> Self {
        let baseline_runtime = runtime.clone();
        let baseline_hotkeys = hotkeys.clone();
        let baseline_tone = tone;
        let mut this = Self {
            runtime,
            hotkeys,
            tone,
            tone_defaults: ToneMapSettings::default(),
            apply: None,
            wgpu_available: true,
            settings_platform: iris_config::SettingsPlatform::default(),
            system_diagnostics: None,
            diagnostics_provider: None,
            diagnostics_language: None,
            system_action_handler: None,
            baseline_runtime,
            baseline_hotkeys,
            baseline_tone,
            confirm_close: false,
            tab_reset_backup: None,
            tab: Tab::Hotkeys,
            recording: None,
            pending_modifier: None,
            held_sides: HeldModifierSides::default(),
            native_modifiers: WinitModifiersState::empty(),
            swallow_recorded_key: false,
            text_family: String::new(),
            cleanup_enabled: false,
            cleanup_days: 7,
            json_text: String::new(),
            presets: Vec::new(),
            preset_index: 0,
            preset_name: String::new(),
            status: iris_i18n::t("Click Apply to activate settings changes.").into(),
            status_error: false,
            previews: builtin_previews(),
            preview_index: 0,
            preview: None,
            preview_sig: None,
        };
        this.sync_buffers();
        this.refresh_presets();
        this
    }

    /// Register a callback invoked with the edited values when 「应用」 is
    /// clicked. The app decides how to persist, activate, and validate them;
    /// an error is shown in the footer and leaves the edited values in place.
    pub fn with_apply(
        mut self,
        apply: impl FnMut(&RuntimeSettings, &HotkeySettings, &ToneMapSettings) -> Result<(), String>
        + 'static,
    ) -> Self {
        self.apply = Some(Box::new(apply));
        self
    }

    /// Hide the wgpu backend option and device-retention toggle in builds
    /// that do not include the wgpu backend (Windows D3D11-only releases).
    pub fn with_wgpu_available(mut self, available: bool) -> Self {
        self.wgpu_available = available;
        self
    }

    /// Choose which platform-specific element-detection cards to show.
    pub fn with_platform_settings(mut self, platform: iris_config::SettingsPlatform) -> Self {
        self.settings_platform = platform;
        self
    }

    /// Supply live platform/session diagnostics for the Diagnostics page.
    pub fn with_diagnostics_provider(
        mut self,
        provider: impl Fn() -> SystemDiagnostics + 'static,
    ) -> Self {
        self.system_diagnostics = Some(provider());
        self.diagnostics_provider = Some(Box::new(provider));
        self.diagnostics_language = Some(iris_i18n::current());
        self
    }

    /// Handle OS actions offered by the Diagnostics page (e.g. requesting a
    /// macOS permission prompt).
    pub fn with_system_action(mut self, handler: impl Fn(SystemAction) + 'static) -> Self {
        self.system_action_handler = Some(Box::new(handler));
        self
    }

    /// Refresh all edit buffers from the underlying structs (after import).
    fn sync_buffers(&mut self) {
        self.recording = None;
        self.text_family = self
            .runtime
            .tool_defaults
            .text_family
            .clone()
            .unwrap_or_default();
        self.cleanup_days = self.runtime.save.auto_cleanup_days.unwrap_or(7);
        self.cleanup_enabled = self.runtime.save.auto_cleanup_days.is_some();
        self.preview_sig = None;
    }

    fn is_dirty(&self) -> bool {
        self.runtime != self.baseline_runtime
            || self.hotkeys != self.baseline_hotkeys
            || self.tone != self.baseline_tone
    }

    fn restart_pending(&self) -> bool {
        self.runtime.win_backend != self.baseline_runtime.win_backend
            || self.hotkeys != self.baseline_hotkeys
    }

    fn mark_applied(&mut self) {
        self.baseline_runtime = self.runtime.clone();
        self.baseline_hotkeys = self.hotkeys.clone();
        self.baseline_tone = self.tone;
        self.confirm_close = false;
        self.tab_reset_backup = None;
    }

    fn validate_edits(&self) -> Result<(), String> {
        self.hotkeys.validate()?;
        self.runtime.shot_shortcuts.validate()?;
        self.runtime.save.validate()?;
        if !color_formats_valid(&self.runtime.color_formats) {
            return Err(iris_i18n::t("Select at least one color format.").into());
        }
        Ok(())
    }

    fn undo_tab_reset(&mut self) {
        let Some((tab, runtime, hotkeys, tone)) = self.tab_reset_backup.take() else {
            return;
        };
        if tab != self.tab {
            self.tab_reset_backup = Some((tab, runtime, hotkeys, tone));
            return;
        }
        self.runtime = runtime;
        self.hotkeys = hotkeys;
        self.tone = tone;
        self.sync_buffers();
        self.set_status(iris_i18n::t("Undid the reset on this page."), false);
    }

    /// Reload the tone-map preset list from the app data directory.
    fn refresh_presets(&mut self) {
        let mut presets: Vec<(String, std::path::PathBuf)> = color::list_tone_maps()
            .into_iter()
            .filter_map(|path| {
                let name = path.file_stem()?.to_string_lossy().into_owned();
                Some((name, path))
            })
            .collect();
        presets.sort_by(|a, b| a.0.cmp(&b.0));
        let keep = self
            .presets
            .get(self.preset_index)
            .map(|(name, _)| name.clone());
        self.preset_index = match keep {
            Some(name) => presets
                .iter()
                .position(|(candidate, _)| *candidate == name)
                .unwrap_or(0),
            None => presets
                .iter()
                .position(|(name, _)| name == color::APP_TONEMAP_FILE.trim_end_matches(".json"))
                .unwrap_or(0),
        };
        self.presets = presets;
    }

    /// Supply the display-derived tone defaults (paper white / peak) so the
    /// HDR tab resets to the current monitor rather than hardcoded values.
    pub fn with_tone_defaults(mut self, tone_defaults: ToneMapSettings) -> Self {
        self.tone_defaults = tone_defaults;
        self
    }

    /// Restore the current tab's fields to defaults; other tabs are untouched
    /// until 应用 is clicked.
    fn reset_current_tab(&mut self) {
        if !matches!(self.tab, Tab::Manage | Tab::Diagnostics) {
            self.tab_reset_backup = Some((
                self.tab,
                self.runtime.clone(),
                self.hotkeys.clone(),
                self.tone,
            ));
        }
        match self.tab {
            Tab::Hotkeys => {
                self.hotkeys = HotkeySettings::default();
                self.runtime.shot_shortcuts = Default::default();
            }
            Tab::Annotations => self.runtime.tool_defaults = Default::default(),
            Tab::Save => self.runtime.save = Default::default(),
            Tab::Hdr => self.tone = self.tone_defaults,
            Tab::Capture => {
                let defaults = RuntimeSettings::default();
                let r = &mut self.runtime;
                r.color_picker_on_alt = defaults.color_picker_on_alt;
                r.magnifier_zoom = defaults.magnifier_zoom;
                r.magnifier_grid = defaults.magnifier_grid;
                r.magnifier_crosshair = defaults.magnifier_crosshair;
                r.magnifier_center_box = defaults.magnifier_center_box;
                r.magnifier_selection = defaults.magnifier_selection;
                r.magnifier_coordinates = defaults.magnifier_coordinates;
                r.magnifier_guide_color = defaults.magnifier_guide_color;
                r.magnifier_smooth = defaults.magnifier_smooth;
                r.magnifier_hints = defaults.magnifier_hints;
                r.show_shortcut_hints = defaults.show_shortcut_hints;
                r.color_formats = defaults.color_formats;
            }
            Tab::Advanced => {
                let defaults = RuntimeSettings::default();
                let r = &mut self.runtime;
                r.win_backend = defaults.win_backend;
                r.language = defaults.language;
                r.park_secs = defaults.park_secs;
                r.wgpu_keep_gpu = defaults.wgpu_keep_gpu;
                r.d3d11_keep_gpu = defaults.d3d11_keep_gpu;
                r.zero_copy = defaults.zero_copy;
                r.win_uia = defaults.win_uia;
                r.linux_elements = defaults.linux_elements;
                r.linux_atspi = defaults.linux_atspi;
                r.launch_at_login = defaults.launch_at_login;
                r.check_updates_on_startup = defaults.check_updates_on_startup;
            }
            Tab::Pin => {
                let defaults = RuntimeSettings::default();
                let r = &mut self.runtime;
                r.pin_opacity = defaults.pin_opacity;
                r.pin_passthrough_opacity = defaults.pin_passthrough_opacity;
                r.pin_text_max_width = defaults.pin_text_max_width;
                r.pin_long_text_confirm = defaults.pin_long_text_confirm;
            }
            Tab::Diagnostics => {}
            Tab::Manage => {
                self.json_text.clear();
                self.set_status(iris_i18n::t("Cleared the Manage text box."), false);
                return;
            }
        }
        self.sync_buffers();
        let name = self.tab.label();
        self.set_status(
            iris_i18n::tf(
                "Reset {name} to defaults; click Apply to take effect.",
                &[("name", name)],
            ),
            false,
        );
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.status_error = error;
    }

    fn set_binding(&mut self, target: RecordTarget, binding: Hotkey) {
        match target {
            RecordTarget::Global(0) => self.hotkeys.screenshot = binding,
            RecordTarget::Global(1) => self.hotkeys.pin_clipboard = binding,
            RecordTarget::Global(_) => self.hotkeys.restore_pin = binding,
            RecordTarget::Shot(id) => self.runtime.shot_shortcuts.set(id, binding),
        }
    }

    fn current_record_modifiers(&self, overlay: bool) -> Modifier {
        let control = self.held_sides.control_left
            || self.held_sides.control_right
            || self.native_modifiers.control_key();
        let alt = self.held_sides.alt_left
            || self.held_sides.alt_right
            || self.native_modifiers.alt_key();
        let shift = self.held_sides.shift_left
            || self.held_sides.shift_right
            || self.native_modifiers.shift_key();
        let command = self.held_sides.super_left
            || self.held_sides.super_right
            || self.native_modifiers.super_key();
        let mut modifiers = Modifier {
            control,
            alt,
            shift,
            command,
            ..Modifier::NONE
        };
        if overlay {
            modifiers.control_side = HeldModifierSides::resolve(
                self.held_sides.control_left,
                self.held_sides.control_right,
            );
            modifiers.alt_side =
                HeldModifierSides::resolve(self.held_sides.alt_left, self.held_sides.alt_right);
            modifiers.shift_side =
                HeldModifierSides::resolve(self.held_sides.shift_left, self.held_sides.shift_right);
            modifiers.command_side =
                HeldModifierSides::resolve(self.held_sides.super_left, self.held_sides.super_right);
        }
        modifiers
    }

    fn accept_recorded_binding(&mut self, target: RecordTarget, binding: Hotkey) {
        if matches!(target, RecordTarget::Global(_)) && !global_key_supported(&binding.key) {
            self.set_status(
                iris_i18n::t(
                    "Global hotkeys support letters, digits, F1–F12 and generic modifiers.",
                ),
                true,
            );
            return;
        }
        let label = binding.label();
        self.set_binding(target, binding);
        self.recording = None;
        self.pending_modifier = None;
        self.set_status(
            iris_i18n::tf("Recorded {label}", &[("label", &label)]),
            false,
        );
    }

    fn clear_binding(&mut self, target: RecordTarget) {
        self.set_binding(
            target,
            Hotkey {
                modifiers: Modifier::NONE,
                key: String::new(),
            },
        );
        self.recording = None;
        self.pending_modifier = None;
        self.set_status(iris_i18n::t("Cleared this shortcut."), false);
    }

    fn handle_native_key(&mut self, event: &winit::event::KeyEvent) {
        let PhysicalKey::Code(code) = event.physical_key else {
            return;
        };
        self.handle_native_key_code(
            code,
            event.state == WinitElementState::Pressed,
            event.repeat,
        );
    }

    fn handle_native_key_code(&mut self, code: KeyCode, pressed: bool, repeat: bool) {
        let canonical = canonical_key_name(code);
        if self.held_sides.update(code, pressed) {
            if pressed && !repeat {
                if let Some(target) = self.recording {
                    self.swallow_recorded_key = true;
                    self.pending_modifier = Some((target, canonical));
                }
            } else if !pressed
                && let Some((target, key)) = self.pending_modifier.take()
                && self.recording == Some(target)
                && key == canonical
            {
                self.accept_recorded_binding(
                    target,
                    Hotkey {
                        modifiers: Modifier::NONE,
                        key,
                    },
                );
            }
            return;
        }
        if !pressed || repeat {
            return;
        }
        let Some(target) = self.recording else {
            return;
        };
        self.swallow_recorded_key = true;
        self.pending_modifier = None;
        let overlay = matches!(target, RecordTarget::Shot(_));
        let binding = Hotkey {
            modifiers: self.current_record_modifiers(overlay),
            key: canonical,
        };
        self.accept_recorded_binding(target, binding);
    }

    fn ui_sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(2.0);
        ui.label(RichText::new("IrisPick").size(19.0).strong().color(TEXT));
        ui.add_space(1.0);
        ui.label(
            RichText::new(iris_i18n::t("Settings"))
                .size(12.0)
                .color(MUTED),
        );
        ui.add_space(18.0);

        for (group, tabs) in Tab::GROUPS {
            ui.label(RichText::new(iris_i18n::t(group)).size(11.0).color(MUTED));
            ui.add_space(3.0);
            for tab in tabs {
                let response = nav_item(ui, tab.label(), self.tab == *tab);
                let confirm = response.has_focus()
                    && ui.input(|i| {
                        i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)
                    });
                if response.clicked() || confirm {
                    self.tab = *tab;
                }
            }
            ui.add_space(14.0);
        }
    }

    fn binding_row(&mut self, ui: &mut Ui, label: &str, target: RecordTarget, binding: Hotkey) {
        ui.horizontal(|ui| {
            let label_w = 132.0_f32.min((ui.available_width() * 0.4).max(88.0));
            ui.add_sized(
                [label_w, 28.0],
                egui::Label::new(RichText::new(label).size(13.0).color(TEXT)).truncate(),
            );
            let recording = self.recording == Some(target);
            let text = if recording {
                iris_i18n::t("Press a key (click to cancel)").to_string()
            } else if binding.is_bound() {
                binding.label()
            } else {
                iris_i18n::t("Unbound (click to record)").into()
            };
            let button = egui::Button::new(RichText::new(text).size(13.0).color(if recording {
                ACCENT
            } else {
                TEXT
            }))
            .min_size(egui::vec2(184.0, 28.0));
            if ui.add(button).clicked() {
                if recording {
                    self.recording = None;
                    self.pending_modifier = None;
                    self.set_status(iris_i18n::t("Recording cancelled."), false);
                } else {
                    self.recording = Some(target);
                    self.pending_modifier = None;
                    self.set_status(
                        iris_i18n::t(
                            "Recording: press any key or combination; click the key box again to cancel.",
                        ),
                        false,
                    );
                }
            }
            let clear = ui.add_enabled(
                binding.is_bound(),
                egui::Button::new(RichText::new(iris_i18n::t("Clear")).size(12.0))
                    .min_size(egui::vec2(42.0, 28.0)),
            );
            if clear.clicked() {
                self.clear_binding(target);
            }
        });
    }

    fn ui_hotkeys(&mut self, ui: &mut Ui) {
        card(
            ui,
            iris_i18n::t("Global Hotkeys"),
            Some(iris_i18n::t(
                "Always available; click a key box and press a combination, click it again to cancel, or click Clear to unbind.",
            )),
            |ui| {
                let names = [
                    iris_i18n::t("Screenshot"),
                    iris_i18n::t("Pin Clipboard"),
                    iris_i18n::t("Restore Last Pin"),
                ];
                for (index, name) in names.iter().enumerate() {
                    let binding = self.hotkeys.entries()[index].1.clone();
                    self.binding_row(ui, name, RecordTarget::Global(index), binding);
                }
                if let Err(err) = self.hotkeys.validate() {
                    ui.colored_label(ERROR, RichText::new(err).size(11.0));
                }
            },
        );

        ui.columns(2, |columns| {
            card(
                &mut columns[0],
                iris_i18n::t("Annotation Tools & Recognition"),
                Some(iris_i18n::t(
                    "Applies immediately inside the screenshot overlay. Digits default to the main number row; pressing the same key again cycles multi-mode tools, and you can assign direct keys below.",
                )),
                |ui| {
                    for id in ShotShortcutId::ALL
                        .into_iter()
                        .filter(|id| id.is_primary_column())
                    {
                        let binding = self.runtime.shot_shortcuts.get(id).clone();
                        self.binding_row(ui, id.label(), RecordTarget::Shot(id), binding);
                    }
                },
            );
            card(
                &mut columns[1],
                iris_i18n::t("Output & Auxiliary Shortcuts"),
                Some(iris_i18n::t(
                    "Copy, pin, save and the previously hardcoded color picker, magnifier, exposure, element detection and cancel shortcuts.",
                )),
                |ui| {
                    for id in ShotShortcutId::ALL
                        .into_iter()
                        .filter(|id| !id.is_primary_column())
                    {
                        let binding = self.runtime.shot_shortcuts.get(id).clone();
                        self.binding_row(ui, id.label(), RecordTarget::Shot(id), binding);
                    }
                },
            );
        });
        if let Err(err) = self.runtime.shot_shortcuts.validate() {
            ui.colored_label(ERROR, RichText::new(err).size(11.0));
        }

        card(ui, iris_i18n::t("Supported keys"), None, |ui| {
            hint(
                ui,
                iris_i18n::t(
                    "Screenshot shortcuts support all keys and distinguish left/right modifiers.",
                ),
            );
            hint(
                ui,
                iris_i18n::t(
                    "Global hotkeys support letters, digits, F1–F12 and generic modifiers; restart to re-register.",
                ),
            );
            hint(
                ui,
                iris_i18n::t(
                    "Screenshot shortcuts apply immediately after Apply; wheel actions stay fixed.",
                ),
            );
            hint(
                ui,
                iris_i18n::t("If a global hotkey is already taken, choose another combination."),
            );
        });
    }

    fn ui_capture(&mut self, ui: &mut Ui) {
        let alt = alt_key_name();
        let description = iris_i18n::tf(
            "Hold {alt} during a screenshot to pick colors. Select one or more formats; the sample shows the copied text, and enabled formats cycle in the order below.",
            &[("alt", alt)],
        );
        let toggle_label = iris_i18n::tf("{alt} Color Picker", &[("alt", alt)]);
        card(ui, iris_i18n::t("Color Picker"), Some(&description), |ui| {
            toggle(ui, &toggle_label, &mut self.runtime.color_picker_on_alt);
            ui.add_space(3.0);
            ui.label(
                RichText::new(iris_i18n::t("Color formats"))
                    .size(13.0)
                    .color(TEXT),
            );
            color_format_choices(ui, &mut self.runtime.color_formats);
            let order = color_format_order(&self.runtime.color_formats);
            if !order.is_empty() {
                field_row(ui, iris_i18n::t("Cycle order"), |ui| {
                    ui.label(RichText::new(&order).size(11.5).monospace().color(MUTED));
                });
            }
            if !color_formats_valid(&self.runtime.color_formats) {
                ui.colored_label(
                    ERROR,
                    RichText::new(iris_i18n::t("Select at least one color format.")).size(11.0),
                );
            }
        });

        card(
            ui,
            iris_i18n::t("Magnifier"),
            Some(iris_i18n::t(
                "Follows the cursor and magnifies the capture; coordinates and guides help pinpoint pixels.",
            )),
            |ui| {
                drag_u32(
                    ui,
                    iris_i18n::t("Zoom"),
                    &mut self.runtime.magnifier_zoom,
                    1,
                    100,
                );
                toggle(
                    ui,
                    iris_i18n::t("Pixel grid"),
                    &mut self.runtime.magnifier_grid,
                );
                toggle(
                    ui,
                    iris_i18n::t("Crosshair"),
                    &mut self.runtime.magnifier_crosshair,
                );
                toggle(
                    ui,
                    iris_i18n::t("Center pixel box"),
                    &mut self.runtime.magnifier_center_box,
                );
                toggle(
                    ui,
                    iris_i18n::t("Selection outline"),
                    &mut self.runtime.magnifier_selection,
                );
                toggle(
                    ui,
                    iris_i18n::t("Coordinate readout"),
                    &mut self.runtime.magnifier_coordinates,
                );
                toggle(
                    ui,
                    iris_i18n::t("Smooth sampling"),
                    &mut self.runtime.magnifier_smooth,
                );
                toggle(
                    ui,
                    iris_i18n::t("Operation hints"),
                    &mut self.runtime.magnifier_hints,
                );
                field_row(ui, iris_i18n::t("Guide color"), |ui| {
                    ui.color_edit_button_srgb(&mut self.runtime.magnifier_guide_color);
                });
            },
        );

        card(ui, iris_i18n::t("Interface"), None, |ui| {
            toggle(
                ui,
                iris_i18n::t("Shortcut hint card"),
                &mut self.runtime.show_shortcut_hints,
            );
            hint(
                ui,
                iris_i18n::t("Show available shortcuts near the screenshot toolbar."),
            );
        });
    }

    fn ui_annotations(&mut self, ui: &mut Ui) {
        let text_family = &mut self.text_family;
        let tools = &mut self.runtime.tool_defaults;

        if ui.available_width() >= TWO_COLUMN_MIN {
            ui.columns(2, |columns| {
                annotation_left_column(&mut columns[0], tools, text_family);
                annotation_right_column(&mut columns[1], tools);
            });
        } else {
            annotation_left_column(ui, tools, text_family);
            annotation_right_column(ui, tools);
        }

        tools.text_family = if text_family.trim().is_empty() {
            None
        } else {
            Some(text_family.trim().to_string())
        };
    }

    fn ui_save(&mut self, ui: &mut Ui) {
        card(
            ui,
            iris_i18n::t("Manual Save"),
            Some(iris_i18n::t(
                "Default file name in the save dialog; changing the format also updates the extension.",
            )),
            |ui| {
                text_field(
                    ui,
                    iris_i18n::t("File name template"),
                    &mut self.runtime.save.manual_template,
                );
                let s = &mut self.runtime.save;
                let mut format = s.format;
                combo(
                    ui,
                    "save_format",
                    iris_i18n::t("Format"),
                    &mut format,
                    &SaveFormat::ALL,
                    |f| f.extension().to_uppercase(),
                );
                if format != s.format {
                    s.set_format(format);
                }
                field_row(ui, iris_i18n::t("JPG quality"), |ui| {
                    ui.add(DragValue::new(&mut s.quality).range(0u8..=100));
                });
                combo(
                    ui,
                    "save_conflict",
                    iris_i18n::t("Name conflict"),
                    &mut s.on_conflict,
                    &[
                        iris_config::OnConflict::Suffix,
                        iris_config::OnConflict::Overwrite,
                    ],
                    |v| match v {
                        iris_config::OnConflict::Suffix => iris_i18n::t("Add suffix").into(),
                        iris_config::OnConflict::Overwrite => iris_i18n::t("Overwrite").into(),
                    },
                );
                combo(
                    ui,
                    "save_after",
                    iris_i18n::t("Action after saving"),
                    &mut s.after,
                    &[
                        iris_config::SaveAfter::None,
                        iris_config::SaveAfter::CopyFile,
                        iris_config::SaveAfter::CopyPath,
                    ],
                    |v| match v {
                        iris_config::SaveAfter::None => iris_i18n::t("None").into(),
                        iris_config::SaveAfter::CopyFile => iris_i18n::t("Copy file").into(),
                        iris_config::SaveAfter::CopyPath => iris_i18n::t("Copy path").into(),
                    },
                );
                match s.validate() {
                    Ok(()) => {
                        ui.add_space(2.0);
                        ui.colored_label(
                            OK,
                            RichText::new(iris_i18n::t("Template is valid")).size(11.0),
                        );
                    }
                    Err(err) => {
                        ui.add_space(2.0);
                        ui.colored_label(
                            ERROR,
                            RichText::new(iris_i18n::tf(
                                "Template validation failed: {err}",
                                &[("err", &err)],
                            ))
                            .size(11.0),
                        );
                    }
                }
            },
        );

        card(
            ui,
            iris_i18n::t("Quick Save"),
            Some(iris_i18n::t(
                "Full path template used when skipping the dialog; also supports $time$ and %variables%.",
            )),
            |ui| {
                text_field(
                    ui,
                    iris_i18n::t("Quick save path"),
                    &mut self.runtime.save.quick_path,
                );
                let s = &mut self.runtime.save;
                let mut format = s.quick_format;
                combo(
                    ui,
                    "quick_save_format",
                    iris_i18n::t("Format"),
                    &mut format,
                    &SaveFormat::ALL,
                    |f| f.extension().to_uppercase(),
                );
                if format != s.quick_format {
                    s.set_quick_format(format);
                }
            },
        );

        card(
            ui,
            iris_i18n::t("Auto Save"),
            Some(iris_i18n::t(
                "Write in the background after the selected actions; path template and triggers are configured separately.",
            )),
            |ui| {
                toggle(
                    ui,
                    iris_i18n::t("Enable auto save"),
                    &mut self.runtime.save.auto_save,
                );
                text_field(
                    ui,
                    iris_i18n::t("Auto save path"),
                    &mut self.runtime.save.auto_path,
                );
                let s = &mut self.runtime.save;
                let mut format = s.auto_format;
                combo(
                    ui,
                    "auto_save_format",
                    iris_i18n::t("Format"),
                    &mut format,
                    &SaveFormat::ALL,
                    |f| f.extension().to_uppercase(),
                );
                if format != s.auto_format {
                    s.set_auto_format(format);
                }
                field_row(ui, iris_i18n::t("Triggers"), |ui| {
                    let triggers = &mut self.runtime.save.auto_triggers;
                    ui.checkbox(&mut triggers.copy, iris_i18n::t("Copy"));
                    ui.checkbox(&mut triggers.pin, iris_i18n::t("Pin"));
                    ui.checkbox(&mut triggers.save, iris_i18n::t("Save"));
                    ui.checkbox(&mut triggers.ocr, "OCR");
                });
                toggle(
                    ui,
                    iris_i18n::t("Clean up old backups"),
                    &mut self.cleanup_enabled,
                );
                if self.cleanup_enabled {
                    drag_u32(
                        ui,
                        iris_i18n::t("Keep for days"),
                        &mut self.cleanup_days,
                        1,
                        365,
                    );
                }
            },
        );

        self.runtime.save.auto_cleanup_days = self.cleanup_enabled.then_some(self.cleanup_days);
    }

    fn ui_hdr(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        card(
            ui,
            iris_i18n::t("Presets"),
            Some(iris_i18n::t(
                "Presets are stored in the tonemap directory; app.json is the default curve and cannot be deleted.",
            )),
            |ui| {
                field_row(ui, iris_i18n::t("Curve"), |ui| {
                    let names: Vec<String> =
                        self.presets.iter().map(|(name, _)| name.clone()).collect();
                    let selected = names
                        .get(self.preset_index)
                        .cloned()
                        .unwrap_or_else(|| iris_i18n::t("Default").into());
                    ComboBox::from_id_salt("hdr_preset")
                        .width(160.0)
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for (index, name) in names.iter().enumerate() {
                                if ui
                                    .selectable_label(self.preset_index == index, name)
                                    .clicked()
                                {
                                    self.preset_index = index;
                                }
                            }
                        });
                    if ui.button(iris_i18n::t("Load")).clicked()
                        && let Some((_, path)) = self.presets.get(self.preset_index).cloned()
                    {
                        match color::load_tone_map(&path, self.tone_defaults) {
                            Ok(tone) => {
                                self.tone = tone;
                                self.preview_sig = None;
                                self.set_status(
                                    iris_i18n::tf(
                                        "Loaded {path}",
                                        &[("path", &path.display().to_string())],
                                    ),
                                    false,
                                );
                            }
                            Err(err) => self.set_status(err, true),
                        }
                    }
                    if ui.button(iris_i18n::t("Save")).clicked()
                        && let Some((name, _)) = self.presets.get(self.preset_index).cloned()
                    {
                        match color::save_tone_map(&name, &self.tone) {
                            Ok(path) => {
                                self.refresh_presets();
                                self.set_status(
                                    iris_i18n::tf(
                                        "Saved {path}",
                                        &[("path", &path.display().to_string())],
                                    ),
                                    false,
                                );
                            }
                            Err(err) => self.set_status(err, true),
                        }
                    }
                    if ui.button(iris_i18n::t("Delete")).clicked()
                        && let Some((name, path)) = self.presets.get(self.preset_index).cloned()
                    {
                        if name == "app" {
                            self.set_status(
                                iris_i18n::t(
                                    "app.json is the default curve and cannot be deleted.",
                                ),
                                true,
                            );
                        } else {
                            match std::fs::remove_file(&path) {
                                Ok(()) => {
                                    self.refresh_presets();
                                    self.set_status(
                                        iris_i18n::tf("Deleted {name}", &[("name", &name)]),
                                        false,
                                    );
                                }
                                Err(err) => {
                                    self.set_status(
                                        iris_i18n::tf(
                                            "Delete failed: {err}",
                                            &[("err", &err.to_string())],
                                        ),
                                        true,
                                    );
                                }
                            }
                        }
                    }
                });
                field_row(ui, iris_i18n::t("Save as"), |ui| {
                    ui.add(singleline_text(&mut self.preset_name, 200.0));
                    if ui.button(iris_i18n::t("Save as new preset")).clicked() {
                        let name = self.preset_name.trim().to_string();
                        if name.is_empty() {
                            self.set_status(iris_i18n::t("Enter a preset name."), true);
                        } else {
                            match color::save_tone_map(&name, &self.tone) {
                                Ok(path) => {
                                    self.refresh_presets();
                                    self.preset_name.clear();
                                    self.set_status(
                                        iris_i18n::tf(
                                            "Saved {path}",
                                            &[("path", &path.display().to_string())],
                                        ),
                                        false,
                                    );
                                }
                                Err(err) => self.set_status(err, true),
                            }
                        }
                    }
                });
            },
        );

        card(
            ui,
            iris_i18n::t("Curve"),
            Some(iris_i18n::t(
                "Paper white and peak define the mapping range; the other parameters shape the SDR transition.",
            )),
            |ui| {
                let available = ui.available_width();
                if available < 700.0 {
                    self.ui_hdr_sliders(ui);
                    ui.add_space(10.0);
                    self.ui_hdr_preview(ui, ctx, available.min(320.0));
                } else {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let preview_w = 320.0;
                        let gap = 20.0;
                        let slider_w = (ui.available_width() - preview_w - gap).max(300.0);
                        ui.vertical(|ui| {
                            ui.set_width(slider_w);
                            self.ui_hdr_sliders(ui);
                        });
                        ui.add_space(gap);
                        ui.vertical(|ui| {
                            ui.set_width(preview_w);
                            self.ui_hdr_preview(ui, ctx, preview_w);
                        });
                    });
                }

                ui.add_space(8.0);
                ui.colored_label(
                    WARN,
                    RichText::new(iris_i18n::t(
                        "The curve is still stored in the tone panel of app.json; only exporting the settings JSON stores it in the settings document.",
                    ))
                    .size(11.0),
                );
            },
        );
    }

    fn ui_hdr_sliders(&mut self, ui: &mut Ui) {
        let tone = &mut self.tone;
        ui.add(
            egui::Slider::new(&mut tone.paper_white_nits, 80.0..=1000.0)
                .text(iris_i18n::t("Paper white (nits)")),
        );
        let peak_min = (tone.paper_white_nits * 1.005).max(80.0);
        if tone.peak_nits < peak_min {
            tone.peak_nits = peak_min;
        }
        ui.add(
            egui::Slider::new(&mut tone.peak_nits, peak_min..=10000.0)
                .text(iris_i18n::t("Peak (nits)")),
        );
        ui.add(egui::Slider::new(&mut tone.exposure, 0.05..=8.0).text(iris_i18n::t("Exposure")));
        ui.add(egui::Slider::new(&mut tone.knee, 0.3..=1.0).text(iris_i18n::t("Knee")));
        ui.add(
            egui::Slider::new(&mut tone.shoulder, 0.05..=2.0)
                .text(iris_i18n::t("Shoulder softness")),
        );
        ui.add(egui::Slider::new(&mut tone.toe, -0.5..=1.0).text(iris_i18n::t("Shadow (toe)")));
        ui.add(egui::Slider::new(&mut tone.contrast, -1.0..=1.0).text(iris_i18n::t("Contrast")));
    }

    fn ui_hdr_preview(&mut self, ui: &mut Ui, ctx: &egui::Context, width: f32) {
        ui.label(
            RichText::new(iris_i18n::t("Preview scene"))
                .size(11.0)
                .color(MUTED),
        );
        let names: Vec<String> = self.previews.iter().map(|p| p.name.to_string()).collect();
        ComboBox::from_id_salt("hdr_preview_scene")
            .width(width)
            .selected_text(names.get(self.preview_index).cloned().unwrap_or_default())
            .show_ui(ui, |ui| {
                for (index, name) in names.iter().enumerate() {
                    if ui
                        .selectable_label(self.preview_index == index, name)
                        .clicked()
                    {
                        self.preview_index = index;
                    }
                }
            });
        ui.add_space(6.0);

        self.preview_index = self
            .preview_index
            .min(self.previews.len().saturating_sub(1));
        let signature = (self.preview_index, tone_signature(&self.tone));
        if self.preview_sig != Some(signature) {
            let image = self.previews[self.preview_index].tonemap_rgba(&self.tone);
            let color = egui::ColorImage::from_rgba_unmultiplied([320, 180], &image);
            self.preview =
                Some(ctx.load_texture("settings_hdr_preview", color, TextureOptions::LINEAR));
            self.preview_sig = Some(signature);
        }
        if let Some(texture) = &self.preview {
            let height = width * 180.0 / 320.0;
            ui.add(
                egui::Image::new((texture.id(), texture.size_vec2()))
                    .fit_to_exact_size(egui::vec2(width, height)),
            );
        }
        hint(
            ui,
            iris_i18n::t(
                "The preview is generated by the CPU reference curve and may differ slightly from GPU output.",
            ),
        );
    }

    fn ui_pin(&mut self, ui: &mut Ui) {
        card(
            ui,
            iris_i18n::t("Appearance"),
            Some(iris_i18n::t(
                "Default opacity for pin windows; mouse passthrough uses a separate opacity.",
            )),
            |ui| {
                drag_f32(
                    ui,
                    iris_i18n::t("Window opacity"),
                    &mut self.runtime.pin_opacity,
                    0.1,
                    1.0,
                );
                drag_f32(
                    ui,
                    iris_i18n::t("Passthrough opacity"),
                    &mut self.runtime.pin_passthrough_opacity,
                    0.1,
                    1.0,
                );
            },
        );

        card(
            ui,
            iris_i18n::t("Text pins"),
            Some(iris_i18n::t(
                "Controls the width and confirmation behavior for long text pins.",
            )),
            |ui| {
                drag_u32(
                    ui,
                    iris_i18n::t("Max width (0 = unlimited)"),
                    &mut self.runtime.pin_text_max_width,
                    0,
                    4096,
                );
                toggle(
                    ui,
                    iris_i18n::t("Confirm long text"),
                    &mut self.runtime.pin_long_text_confirm,
                );
            },
        );
    }

    fn ui_diagnostics(&mut self, ui: &mut Ui) {
        let mut refresh = false;
        let mut copy_report: Option<String> = None;
        let system_action = self
            .system_diagnostics
            .as_ref()
            .and_then(|diag| diag.system_action);
        let can_trigger_action = self.system_action_handler.is_some();
        let mut requested_action = None;
        card(
            ui,
            iris_i18n::t("System & Capabilities"),
            Some(iris_i18n::t(
                "Detected platform, session and runtime features on this system.",
            )),
            |ui| {
                if let Some(diag) = self.system_diagnostics.as_ref() {
                    field_row(ui, iris_i18n::t("IrisPick version"), |ui| {
                        ui.label(RichText::new(&diag.version).size(13.0).strong().color(TEXT));
                    });
                    field_row(ui, iris_i18n::t("Platform"), |ui| {
                        ui.label(
                            RichText::new(&diag.platform)
                                .size(13.0)
                                .strong()
                                .color(TEXT),
                        );
                    });
                    field_row(ui, iris_i18n::t("Session"), |ui| {
                        ui.label(
                            RichText::new(&diag.session)
                                .size(13.0)
                                .monospace()
                                .color(TEXT),
                        );
                    });
                    field_row(ui, iris_i18n::t("Desktop / compositor"), |ui| {
                        ui.label(
                            RichText::new(&diag.compositor)
                                .size(13.0)
                                .strong()
                                .color(TEXT),
                        );
                    });
                    field_row(ui, iris_i18n::t("Detection source"), |ui| {
                        ui.label(
                            RichText::new(&diag.detection_source)
                                .size(12.0)
                                .monospace()
                                .color(MUTED),
                        );
                    });
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    if diag.capabilities.is_empty() {
                        hint(ui, iris_i18n::t("No system capabilities reported."));
                    } else {
                        let avail = ui.available_width();
                        let label_w = (LABEL_W + 30.0).min((avail * 0.42).max(120.0));
                        let badge_w = (avail * 0.16).clamp(72.0, 104.0);
                        let detail_w = (avail - label_w - badge_w - 20.0).max(40.0);
                        for item in &diag.capabilities {
                            capability_row(ui, item, avail, label_w, badge_w, detail_w);
                            ui.add_space(4.0);
                        }
                    }
                    ui.add_space(6.0);
                } else {
                    hint(ui, iris_i18n::t("No system diagnostics available."));
                }
                ui.horizontal(|ui| {
                    if self.diagnostics_provider.is_some()
                        && ui.button(iris_i18n::t("Refresh detection")).clicked()
                    {
                        refresh = true;
                    }
                    if let Some(diag) = self.system_diagnostics.as_ref()
                        && ui.button(iris_i18n::t("Copy debug info")).clicked()
                    {
                        copy_report = Some(diag.format_report());
                    }
                });
            },
        );
        if let Some(action) = system_action {
            let (title, intro) = match action {
                SystemAction::RequestAccessibility => (
                    iris_i18n::t("Enable Element Framing (Accessibility)"),
                    iris_i18n::t(
                        "Currently falling back to window-only framing. Follow the steps below to grant Accessibility permission and enable element framing; screenshots, OCR and pin windows work without it.",
                    ),
                ),
                SystemAction::GrantSystemAppProtectionOverride => (
                    iris_i18n::t("Enable Element Framing (System & App Protection Override)"),
                    iris_i18n::t(
                        "Currently falling back to window-only framing. Follow the steps below to grant System & App Protection Override on macOS 27.3+ and enable element framing; screenshots, OCR and pin windows work without it.",
                    ),
                ),
            };
            card(ui, title, Some(intro), |ui| {
                match action {
                    SystemAction::RequestAccessibility => {
                        permission_step(
                            ui,
                            "1",
                            iris_i18n::t(
                                "Click Open Permission Settings. In System Settings, go to Privacy & Security → Accessibility.",
                            ),
                        );
                        permission_step(
                            ui,
                            "2",
                            iris_i18n::t(
                                "Click + and choose IrisPick (/Applications/IrisPick.app), then turn on its switch.",
                            ),
                        );
                        permission_step(
                            ui,
                            "3",
                            iris_i18n::t(
                                "Return here and click Refresh detection. Element auto-detection should become Enabled.",
                            ),
                        );
                    }
                    SystemAction::GrantSystemAppProtectionOverride => {
                        permission_step(
                            ui,
                            "1",
                            iris_i18n::t(
                                "Click Open Permission Settings. In System Settings, go to Privacy & Security → System & App Protection Override (near the bottom of the list).",
                            ),
                        );
                        permission_step(
                            ui,
                            "2",
                            iris_i18n::t(
                                "Click + at the bottom of the list and choose IrisPick (/Applications/IrisPick.app). If IrisPick is already listed with only per-app choices, remove it with − and add it again.",
                            ),
                        );
                        permission_step(
                            ui,
                            "3",
                            iris_i18n::t(
                                "In the dialog choose “Override System Protections”, click the red OK button for every item, then click “Allow System & App Protection Override” and enter your password.",
                            ),
                        );
                        permission_step(
                            ui,
                            "4",
                            iris_i18n::t(
                                "Return here and click Refresh detection. Element auto-detection should become Enabled.",
                            ),
                        );
                        hint(
                            ui,
                            iris_i18n::t(
                                "“Choose Apps” also works, but only grants access to the selected apps; IrisPick recommends Override System Protections so any app under the cursor can be inspected.",
                            ),
                        );
                    }
                }
                if can_trigger_action
                    && ui
                        .button(iris_i18n::t("Open Permission Settings"))
                        .clicked()
                {
                    requested_action = Some(action);
                }
            });
        }
        if let Some(action) = requested_action
            && let Some(handler) = self.system_action_handler.as_ref()
        {
            handler(action);
            self.set_status(
                iris_i18n::t(
                    "Opened System Settings. Follow the steps above, then click Refresh detection.",
                ),
                false,
            );
        }
        if refresh && let Some(provider) = self.diagnostics_provider.as_ref() {
            self.system_diagnostics = Some(provider());
            self.diagnostics_language = Some(iris_i18n::current());
            self.set_status(iris_i18n::t("Refreshed diagnostics."), false);
        }
        if let Some(report) = copy_report {
            ui.ctx().copy_text(report);
            self.set_status(iris_i18n::t("Copied diagnostics to clipboard."), false);
        }
    }

    fn ui_advanced(&mut self, ui: &mut Ui) {
        card(
            ui,
            iris_i18n::t("Language"),
            Some(iris_i18n::t(
                "Interface language. System follows the OS language and falls back to English when unsupported.",
            )),
            |ui| {
                combo(
                    ui,
                    "advanced_language",
                    iris_i18n::t("Language"),
                    &mut self.runtime.language,
                    &LanguageSetting::ALL,
                    |language| language.label().to_string(),
                );
            },
        );

        card(
            ui,
            iris_i18n::t("Launch at Login"),
            Some(iris_i18n::t(
                "Start IrisPick automatically after logging in so global hotkeys and the tray are always available.",
            )),
            |ui| {
                toggle(
                    ui,
                    iris_i18n::t("Launch at login"),
                    &mut self.runtime.launch_at_login,
                );
                hint(
                    ui,
                    iris_i18n::t(
                        "Applied through system startup items. On macOS, allow IrisPick in Login Items if prompted.",
                    ),
                );
            },
        );

        card(
            ui,
            iris_i18n::t("Updates"),
            Some(iris_i18n::t("Check GitHub releases for a newer version.")),
            |ui| {
                toggle(
                    ui,
                    iris_i18n::t("Check for updates on startup"),
                    &mut self.runtime.check_updates_on_startup,
                );
                hint(
                    ui,
                    iris_i18n::t(
                        "When enabled, IrisPick checks GitHub after startup and notifies you when a newer version is available. Use Check for updates in About to check on demand and open the GitHub release.",
                    ),
                );
            },
        );

        card(
            ui,
            iris_i18n::t("Render Backend"),
            Some(iris_i18n::t(
                "auto selects by platform; changes take effect after restarting the app.",
            )),
            |ui| {
                let current = self.runtime.win_backend.clone();
                let mut backend: &str = match current.as_str() {
                    "d3d11" => "d3d11",
                    "wgpu" if self.wgpu_available => "wgpu",
                    _ => "auto",
                };
                let options: &[&str] = if self.wgpu_available {
                    &["auto", "d3d11", "wgpu"]
                } else {
                    &["auto", "d3d11"]
                };
                combo(
                    ui,
                    "advanced_backend",
                    iris_i18n::t("Backend"),
                    &mut backend,
                    options,
                    |name| name.to_string(),
                );
                self.runtime.win_backend = backend.to_string();
            },
        );

        card(
            ui,
            iris_i18n::t("Keep Warm & Cache"),
            Some(iris_i18n::t(
                "How long windows, GPU and capture resources are kept after closing a screenshot.",
            )),
            |ui| {
                drag_u64(
                    ui,
                    iris_i18n::t("Keep window (seconds)"),
                    &mut self.runtime.park_secs,
                    0,
                    3600,
                );
                if self.wgpu_available {
                    toggle(
                        ui,
                        iris_i18n::t("Keep wgpu device"),
                        &mut self.runtime.wgpu_keep_gpu,
                    );
                }
                toggle(
                    ui,
                    iris_i18n::t("Keep D3D11 device"),
                    &mut self.runtime.d3d11_keep_gpu,
                );
                toggle(
                    ui,
                    iris_i18n::t("Zero-copy shared texture"),
                    &mut self.runtime.zero_copy,
                );
                hint(
                    ui,
                    iris_i18n::t(
                        "Keeping the device saves about 30 ms on a cold open at the cost of driver-resident VRAM (measured about 243 MB on an RX 9070 XT). Machines with little VRAM can disable it; the device is recreated on the next screenshot.",
                    ),
                );
                hint(
                    ui,
                    iris_i18n::t(
                        "With keep seconds at 0, closing releases all resources immediately; anything above 3 seconds retains frame textures for warm reuse.",
                    ),
                );
            },
        );

        if self.settings_platform.linux_elements {
            card(
                ui,
                iris_i18n::t("Element Detection"),
                Some(iris_i18n::t(
                    "Window and accessibility element detection on Linux.",
                )),
                |ui| {
                    toggle(
                        ui,
                        iris_i18n::t("Enable element detection"),
                        &mut self.runtime.linux_elements,
                    );
                    toggle(
                        ui,
                        iris_i18n::t("Use AT-SPI controls"),
                        &mut self.runtime.linux_atspi,
                    );
                    hint(
                        ui,
                        iris_i18n::t(
                            "Window detection is enabled by default. On X11 IrisPick reads the window list. GNOME Wayland requires the IrisPick Shell extension, installed in your user's extension directory (administrator authentication is requested only as a fallback if that directory is not writable). Other Wayland compositors use their native window IPC. AT-SPI control detection is off by default. Enable it here or press Shift+Tab during a capture. It can temporarily activate accessibility for other apps in this desktop session.",
                        ),
                    );
                },
            );
        }
        if self.settings_platform.windows_uia {
            card(
                ui,
                iris_i18n::t("Element Detection"),
                Some(iris_i18n::t(
                    "Windows-only UI Automation refinement; off by default.",
                )),
                |ui| {
                    toggle(
                        ui,
                        iris_i18n::t("Windows UIA refinement"),
                        &mut self.runtime.win_uia,
                    );
                },
            );
        }
    }

    fn ui_manage(&mut self, ui: &mut Ui) {
        card(
            ui,
            "JSON",
            Some(iris_i18n::t(
                "Export the current fields to the text box, or import from it; importing replaces all settings.",
            )),
            |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.json_text)
                        .desired_width(f32::INFINITY)
                        .desired_rows(12)
                        .font(egui::TextStyle::Monospace)
                        .text_color(TEXT)
                        .frame(field_frame()),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(iris_i18n::t("Export to text box")).clicked() {
                        match export_json(&self.runtime, &self.hotkeys, &self.tone) {
                            Ok(json) => {
                                self.json_text = json;
                                self.set_status(
                                    iris_i18n::t("Exported current settings to the text box."),
                                    false,
                                );
                            }
                            Err(err) => self.set_status(err, true),
                        }
                    }
                    if ui.button(iris_i18n::t("Import from text box")).clicked() {
                        match import_json(&self.json_text) {
                            Ok(doc) => {
                                self.runtime = doc.runtime;
                                self.hotkeys = doc.hotkeys;
                                self.tone = doc.tone;
                                self.tab_reset_backup = None;
                                self.sync_buffers();
                                self.set_status(
                                    iris_i18n::t(
                                        "Imported settings from the text box (not yet applied).",
                                    ),
                                    false,
                                );
                            }
                            Err(err) => self.set_status(err, true),
                        }
                    }
                });
            },
        );

        card(
            ui,
            iris_i18n::t("File"),
            Some(iris_i18n::t(
                "Save to the app data directory or restore from the last saved settings file.",
            )),
            |ui| {
                ui.horizontal(|ui| {
                    if ui.button(iris_i18n::t("Save to file")).clicked() {
                        match save_settings_file(&self.runtime, &self.hotkeys, &self.tone) {
                            Ok(path) => {
                                self.set_status(
                                    iris_i18n::tf(
                                        "Saved: {path}",
                                        &[("path", &path.display().to_string())],
                                    ),
                                    false,
                                );
                            }
                            Err(err) => self.set_status(err, true),
                        }
                    }
                    if ui.button(iris_i18n::t("Load from file")).clicked() {
                        match load_settings_file() {
                            Ok(Some(doc)) => {
                                self.runtime = doc.runtime;
                                self.hotkeys = doc.hotkeys;
                                self.tone = doc.tone;
                                self.tab_reset_backup = None;
                                self.sync_buffers();
                                self.set_status(
                                    iris_i18n::t("Loaded from settings file (not yet applied)."),
                                    false,
                                );
                            }
                            Ok(None) => {
                                self.set_status(iris_i18n::t("No settings file to load yet."), true)
                            }
                            Err(err) => self.set_status(err, true),
                        }
                    }
                });
                hint(
                    ui,
                    iris_i18n::t(
                        "After importing, review the fields on each page before clicking Apply.",
                    ),
                );
            },
        );
    }
}

impl SimpleUi for SettingsUi {
    fn allow_close(&mut self) -> bool {
        if self.is_dirty() {
            self.confirm_close = true;
            false
        } else {
            true
        }
    }

    fn on_window_event(&mut self, window: &Window, event: &WindowEvent) {
        let capture_active = self.recording.is_some() || self.pending_modifier.is_some();
        match event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.native_modifiers = modifiers.state();
                self.held_sides.clear_released(self.native_modifiers);
            }
            WindowEvent::KeyboardInput { event, .. } => self.handle_native_key(event),
            WindowEvent::Focused(false) => {
                self.held_sides = HeldModifierSides::default();
                self.native_modifiers = WinitModifiersState::empty();
                self.pending_modifier = None;
            }
            _ => {}
        }
        if capture_active || self.recording.is_some() || self.pending_modifier.is_some() {
            window.request_redraw();
        }
    }

    fn show(&mut self, ctx: &egui::Context, mut raw: egui::RawInput) -> (egui::FullOutput, bool) {
        if let Some(provider) = self.diagnostics_provider.as_ref() {
            let language = iris_i18n::current();
            if self.diagnostics_language != Some(language) {
                self.system_diagnostics = Some(provider());
                self.diagnostics_language = Some(language);
            }
        }
        let mut close = false;
        let mut apply_requested = false;
        let mut close_requested = false;
        let mut discard_close = false;
        let mut apply_close = false;
        let mut modal_action = false;
        if self.swallow_recorded_key {
            self.swallow_recorded_key = false;
            raw.events
                .retain(|event| !matches!(event, egui::Event::Key { .. } | egui::Event::Text(_)));
        }
        let wants_keyboard = ctx.egui_wants_keyboard_input();
        for event in &raw.events {
            let egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                repeat: false,
                ..
            } = event
            else {
                continue;
            };
            if self.recording.is_some() {
                continue;
            }
            if wants_keyboard {
                // Leave Escape to the focused text field.
            } else if self.confirm_close {
                self.confirm_close = false;
            } else if self.is_dirty() {
                self.confirm_close = true;
            } else {
                close = true;
            }
        }

        let output = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(BG))
                .show(ui, |ui| {
                    egui::Panel::left("settings_nav")
                        .exact_size(188.0)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(
                            egui::Frame::NONE
                                .fill(NAV_BG)
                                .inner_margin(egui::Margin::symmetric(12, 16)),
                        )
                        .show(ui, |ui| self.ui_sidebar(ui));

                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.fill(BG))
                        .show(ui, |ui| {
                            egui::Panel::top("settings_header")
                                .resizable(false)
                                .show_separator_line(false)
                                .frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin {
                                    left: 20,
                                    right: 20,
                                    top: 14,
                                    bottom: 10,
                                }))
                                .show(ui, |ui| {
                                    let show_reset =
                                        !matches!(self.tab, Tab::Manage | Tab::Diagnostics);
                                    if page_header(
                                        ui,
                                        self.tab.title(),
                                        self.tab.description(),
                                        show_reset,
                                    ) {
                                        self.reset_current_tab();
                                    }
                                });

                            egui::Panel::bottom("settings_footer")
                                .resizable(false)
                                .show_separator_line(false)
                                .frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin {
                                    left: 20,
                                    right: 20,
                                    top: 10,
                                    bottom: 14,
                                }))
                                .show(ui, |ui| {
                                    ui.separator();
                                    ui.add_space(6.0);
                                    let color = if self.status_error { ERROR } else { MUTED };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&self.status).size(12.0).color(color),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&self.status);
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        if self.is_dirty() {
                                            ui.label(
                                                RichText::new(iris_i18n::t(
                                                    "● Unapplied changes",
                                                ))
                                                .size(11.0)
                                                .color(WARN),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new(iris_i18n::t(
                                                    "No unapplied changes",
                                                ))
                                                .size(11.0)
                                                .color(MUTED),
                                            );
                                        }
                                        if self.restart_pending() {
                                            ui.label(
                                                RichText::new(iris_i18n::t(
                                                    "· Backend/hotkeys restart required",
                                                ))
                                                .size(11.0)
                                                .color(WARN),
                                            );
                                        }
                                    });
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        let apply = egui::Button::new(
                                            RichText::new(iris_i18n::t("Apply"))
                                                .size(13.0)
                                                .strong()
                                                .color(Color32::from_rgb(17, 17, 20)),
                                        )
                                        .fill(ACCENT)
                                        .corner_radius(6)
                                        .min_size(egui::vec2(92.0, 30.0));
                                        if ui.add_enabled(self.is_dirty(), apply).clicked() {
                                            apply_requested = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(iris_i18n::t("Close"))
                                                        .size(13.0),
                                                )
                                                    .corner_radius(6)
                                                    .min_size(egui::vec2(92.0, 30.0)),
                                            )
                                            .clicked()
                                        {
                                            close_requested = true;
                                        }
                                        let can_undo_reset = self
                                            .tab_reset_backup
                                            .as_ref()
                                            .is_some_and(|(tab, ..)| *tab == self.tab);
                                        if can_undo_reset
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(iris_i18n::t(
                                                            "Undo page reset",
                                                        ))
                                                        .size(12.0),
                                                    )
                                                    .corner_radius(6)
                                                    .min_size(egui::vec2(104.0, 30.0)),
                                                )
                                                .clicked()
                                        {
                                            self.undo_tab_reset();
                                        }
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(
                                                iris_i18n::t(
                                                    "Esc to close; click Apply to save changes, closing with unapplied changes asks for confirmation",
                                                ),
                                            )
                                            .size(11.0)
                                            .color(Color32::from_gray(110)),
                                        );
                                    });
                                });

                            egui::CentralPanel::default()
                                .frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin {
                                    left: 20,
                                    right: 20,
                                    top: 4,
                                    bottom: 12,
                                }))
                                .show(ui, |ui| {
                                    let mut scroll = egui::style::ScrollStyle::thin();
                                    scroll.foreground_color = true;
                                    scroll.dormant_handle_opacity = 0.35;
                                    scroll.active_handle_opacity = 0.55;
                                    scroll.interact_handle_opacity = 0.8;
                                    scroll.dormant_background_opacity = 0.35;
                                    scroll.active_background_opacity = 0.5;
                                    ui.spacing_mut().scroll = scroll;
                                    egui::ScrollArea::vertical()
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            match self.tab {
                                                Tab::Hotkeys => self.ui_hotkeys(ui),
                                                Tab::Capture => self.ui_capture(ui),
                                                Tab::Annotations => self.ui_annotations(ui),
                                                Tab::Pin => self.ui_pin(ui),
                                                Tab::Save => self.ui_save(ui),
                                                Tab::Hdr => self.ui_hdr(ui, ctx),
                                                Tab::Advanced => self.ui_advanced(ui),
                                                Tab::Diagnostics => self.ui_diagnostics(ui),
                                                Tab::Manage => self.ui_manage(ui),
                                            }
                                            ui.add_space(4.0);
                                        });
                                });
                        });
                });
            if close_requested && self.is_dirty() {
                self.confirm_close = true;
            }
            if self.confirm_close {
                let modal_ctx = ui.ctx().clone();
                egui::Window::new(iris_i18n::t("Unapplied Changes"))
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .order(egui::Order::Foreground)
                    .show(&modal_ctx, |ui| {
                        ui.label(iris_i18n::t(
                            "The settings page has unapplied changes.",
                        ));
                        if self.restart_pending() {
                            ui.colored_label(
                                WARN,
                                iris_i18n::t(
                                    "The render backend and global hotkeys only take effect after restarting the app.",
                                ),
                            );
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button(iris_i18n::t("Keep editing")).clicked() {
                                self.confirm_close = false;
                                modal_action = true;
                            }
                            if ui
                                .button(iris_i18n::t("Discard changes and close"))
                                .clicked()
                            {
                                discard_close = true;
                                self.confirm_close = false;
                                modal_action = true;
                            }
                            if ui
                                .add_enabled(
                                    self.is_dirty(),
                                    egui::Button::new(iris_i18n::t("Apply and close")),
                                )
                                .clicked()
                            {
                                apply_close = true;
                                self.confirm_close = false;
                                modal_action = true;
                            }
                        });
                    });
            }
        });

        if discard_close {
            close = true;
        }
        if apply_close {
            apply_requested = true;
        }
        if close_requested && !self.confirm_close && !self.is_dirty() {
            close = true;
        }
        if apply_requested {
            if let Err(err) = self.validate_edits() {
                self.set_status(err, true);
                close = false;
            } else {
                let result = {
                    let Self {
                        runtime,
                        hotkeys,
                        tone,
                        apply,
                        ..
                    } = self;
                    apply.as_mut().map(|apply| apply(runtime, hotkeys, tone))
                };
                match result {
                    Some(Ok(())) => {
                        let restart = self.restart_pending();
                        self.mark_applied();
                        if restart {
                            self.set_status(
                                iris_i18n::t(
                                    "Settings applied (render backend/global hotkeys take effect after restart).",
                                ),
                                false,
                            );
                        } else {
                            self.set_status(iris_i18n::t("Settings applied."), false);
                        }
                        if apply_close {
                            close = true;
                        }
                    }
                    Some(Err(err)) => {
                        self.set_status(
                            iris_i18n::tf("Apply failed: {err}", &[("err", &err)]),
                            true,
                        );
                        close = false;
                    }
                    None => self.set_status(
                        iris_i18n::t("This settings window has no apply callback."),
                        true,
                    ),
                }
            }
        }
        if (self.confirm_close || modal_action) && !discard_close {
            ctx.request_repaint();
        }
        (output, close)
    }
}

/// Page title block with an optional per-page reset button.
fn page_header(ui: &mut Ui, title: &str, description: &str, show_reset: bool) -> bool {
    let mut reset = false;
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(20.0).strong().color(TEXT));
            ui.add_space(3.0);
            ui.label(RichText::new(description).size(12.0).color(MUTED));
        });
        if show_reset {
            let row = ui.max_rect();
            let rect = egui::Rect::from_min_size(
                egui::pos2(row.right() - 84.0, row.top()),
                egui::vec2(84.0, 26.0),
            );
            reset = ui
                .put(
                    rect,
                    egui::Button::new(
                        RichText::new(iris_i18n::t("Restore Defaults"))
                            .size(12.0)
                            .color(MUTED),
                    )
                    .corner_radius(6)
                    .min_size(egui::vec2(84.0, 26.0)),
                )
                .on_hover_text(iris_i18n::t(
                    "Restore the fields on this page to defaults; click Apply to take effect",
                ))
                .clicked();
        }
    });
    reset
}

/// Sidebar navigation row: full-width hit area, left-aligned label and a
/// quiet hover fill so the active page stays the only strong accent.
fn nav_item(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
    });
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            ACCENT_DIM
        } else if response.hovered() {
            Color32::from_rgb(27, 27, 32)
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 6.0, fill);
        }
        ui.painter().text(
            egui::pos2(rect.left() + 12.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.0),
            if selected {
                Color32::WHITE
            } else {
                Color32::from_rgb(196, 196, 206)
            },
        );
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                6.0,
                egui::Stroke::new(1.0, ACCENT),
                egui::StrokeKind::Inside,
            );
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One titled card. The frame fills the available width and leaves a gap after
/// itself so consecutive cards read as separate groups.
fn card<R>(
    ui: &mut Ui,
    title: &str,
    description: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let inner = egui::Frame::new()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0, CARD_BORDER))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.0;
            ui.label(RichText::new(title).size(14.0).strong().color(TEXT));
            if let Some(description) = description {
                ui.add_space(2.0);
                ui.label(RichText::new(description).size(11.0).color(MUTED));
            }
            ui.add_space(7.0);
            add_contents(ui)
        })
        .inner;
    ui.add_space(10.0);
    inner
}

/// One `label | control` row with a stable label column.
fn field_row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let label_w = LABEL_W.min((ui.available_width() * 0.45).max(96.0));
        ui.add_sized(
            [label_w, 22.0],
            egui::Label::new(RichText::new(label).size(13.0).color(TEXT)),
        );
        add(ui)
    })
    .inner
}

fn permission_step(ui: &mut Ui, number: &str, text: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [20.0, 18.0],
            egui::Label::new(RichText::new(number).size(12.5).strong().color(ACCENT)),
        );
        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(TEXT)).wrap());
    });
}

fn capability_row(
    ui: &mut Ui,
    item: &CapabilityItem,
    row_w: f32,
    label_w: f32,
    badge_w: f32,
    detail_w: f32,
) {
    const ROW_H: f32 = 22.0;
    const COL_GAP: f32 = 10.0;
    let badge_color = match item.state {
        CapabilityState::Active => OK,
        CapabilityState::Fallback => WARN,
        CapabilityState::Unavailable => MUTED,
    };

    let (row_rect, _) = ui.allocate_exact_size(egui::vec2(row_w, ROW_H), egui::Sense::hover());

    let cell = |ui: &mut Ui, x: f32, w: f32| {
        let rect = egui::Rect::from_min_size(
            egui::pos2(row_rect.left() + x, row_rect.top()),
            egui::vec2(w, ROW_H),
        );
        ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        )
    };

    let mut name_ui = cell(ui, 0.0, label_w);
    name_ui
        .add(egui::Label::new(RichText::new(&item.name).size(12.5).color(TEXT)).truncate())
        .on_hover_text(&item.name);

    let mut badge_ui = cell(ui, label_w + COL_GAP, badge_w);
    egui::Frame::new()
        .fill(badge_color.gamma_multiply(0.18))
        .stroke(egui::Stroke::new(1.0, badge_color.gamma_multiply(0.55)))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(&mut badge_ui, |ui| {
            ui.label(
                RichText::new(item.state.label())
                    .size(11.0)
                    .strong()
                    .color(badge_color),
            );
        });

    let mut detail_ui = cell(ui, label_w + badge_w + COL_GAP * 2.0, detail_w);
    detail_ui
        .add(
            egui::Label::new(
                RichText::new(&item.detail)
                    .size(11.5)
                    .monospace()
                    .color(MUTED),
            )
            .truncate(),
        )
        .on_hover_text(&item.detail);
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).color(MUTED));
}

fn field_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(FIELD_BG)
        .stroke(egui::Stroke::new(1.0, FIELD_BORDER))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 5))
}

fn singleline_text(value: &mut String, width: f32) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(value)
        .desired_width(width)
        .text_color(TEXT)
        .frame(field_frame())
}

fn text_field(ui: &mut Ui, label: &str, value: &mut String) -> egui::Response {
    field_row(ui, label, |ui| {
        let width = ui.available_width().max(120.0);
        ui.add(singleline_text(value, width))
    })
}

fn drag_f32(ui: &mut Ui, label: &str, value: &mut f32, lo: f32, hi: f32) {
    field_row(ui, label, |ui| {
        ui.add(DragValue::new(value).range(lo..=hi).speed(0.05));
    });
}

fn drag_u64(ui: &mut Ui, label: &str, value: &mut u64, lo: u64, hi: u64) {
    field_row(ui, label, |ui| {
        ui.add(DragValue::new(value).range(lo..=hi));
    });
}

fn drag_u32(ui: &mut Ui, label: &str, value: &mut u32, lo: u32, hi: u32) {
    field_row(ui, label, |ui| {
        ui.add(DragValue::new(value).range(lo..=hi));
    });
}

fn toggle(ui: &mut Ui, label: &str, value: &mut bool) {
    let label_clicked = ui
        .horizontal(|ui| {
            let label_w = LABEL_W.min((ui.available_width() * 0.45).max(96.0));
            let response = ui
                .add_sized(
                    [label_w, 22.0],
                    egui::Label::new(RichText::new(label).size(13.0).color(TEXT))
                        .sense(Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            switch(ui, label, value);
            response.clicked()
        })
        .inner;
    if label_clicked {
        *value = !*value;
    }
}

/// Compact pill switch; the whole row label is clickable too (see [`toggle`]).
fn switch(ui: &mut Ui, label: &str, value: &mut bool) {
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(38.0, 22.0), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *value, label)
    });
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_with_time(response.id, *value, 0.10);
        let track = Color32::from_rgb(58, 58, 66).lerp_to_gamma(ACCENT, t);
        ui.painter().rect_filled(rect, 11.0, track);
        let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
        ui.painter().circle_filled(
            egui::pos2(x, rect.center().y),
            8.0,
            Color32::from_rgb(246, 246, 250),
        );
    }
}

fn combo<T: PartialEq + Copy>(
    ui: &mut Ui,
    id_salt: &str,
    label: &str,
    value: &mut T,
    variants: &[T],
    text: impl Fn(T) -> String,
) {
    field_row(ui, label, |ui| {
        ComboBox::from_id_salt(id_salt)
            .width(CONTROL_W)
            .selected_text(text(*value))
            .show_ui(ui, |ui| {
                for &variant in variants {
                    let label = text(variant);
                    ui.selectable_value(value, variant, label);
                }
            });
    });
}

fn annotation_left_column(ui: &mut Ui, t: &mut ToolDefaults, text_family: &mut String) {
    card(
        ui,
        iris_i18n::t("Brush & Shapes"),
        Some(iris_i18n::t(
            "Default values for new strokes, shapes and fills.",
        )),
        |ui| {
            ui.label(
                RichText::new(iris_i18n::t("Palette"))
                    .size(13.0)
                    .color(TEXT),
            );
            ui.horizontal(|ui| {
                for (index, rgb) in ANNOTATION_PALETTE.iter().enumerate() {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
                    let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    ui.painter().rect_filled(rect, 4.0, color);
                    if !t.custom_active && t.color_index == index {
                        ui.painter().rect_stroke(
                            rect,
                            4.0,
                            egui::Stroke::new(2.0, Color32::WHITE),
                            egui::StrokeKind::Middle,
                        );
                    }
                    if response.clicked() {
                        t.color_index = index;
                        t.custom_active = false;
                    }
                }
                ui.separator();
                let custom = ui.color_edit_button_srgb(&mut t.custom_color);
                if custom.clicked() {
                    t.custom_active = true;
                }
                if t.custom_active {
                    ui.painter().rect_stroke(
                        custom.rect.expand(1.0),
                        4.0,
                        egui::Stroke::new(2.0, Color32::WHITE),
                        egui::StrokeKind::Middle,
                    );
                }
            });
            drag_f32(
                ui,
                iris_i18n::t("Brush thickness (px)"),
                &mut t.stroke_px,
                1.0,
                64.0,
            );
            drag_f32(ui, iris_i18n::t("Opacity"), &mut t.opacity, 0.05, 1.0);
            combo(
                ui,
                "tool_line_style",
                iris_i18n::t("Line style"),
                &mut t.line_style,
                &iris_core::annotation::LineStyle::ALL,
                |v| v.label().to_string(),
            );
            toggle(ui, iris_i18n::t("Fill"), &mut t.fill);
            drag_f32(ui, iris_i18n::t("Corner radius"), &mut t.corner, 0.0, 120.0);
            toggle(ui, iris_i18n::t("Smooth brush"), &mut t.smooth_pen);
        },
    );

    card(
        ui,
        iris_i18n::t("Text Annotation"),
        Some(iris_i18n::t(
            "Font, stroke and background for text annotations.",
        )),
        |ui| {
            drag_f32(
                ui,
                iris_i18n::t("Font size (px)"),
                &mut t.font_px,
                8.0,
                200.0,
            );
            text_field(ui, iris_i18n::t("Font family"), text_family);
            toggle(ui, iris_i18n::t("Bold"), &mut t.text_bold);
            toggle(ui, iris_i18n::t("Italic"), &mut t.text_italic);
            toggle(ui, iris_i18n::t("Outline"), &mut t.text_outline);
            drag_f32(
                ui,
                iris_i18n::t("Outline width (px)"),
                &mut t.text_outline_px,
                0.0,
                24.0,
            );
            toggle(ui, iris_i18n::t("Background"), &mut t.text_background);
            drag_f32(
                ui,
                iris_i18n::t("Background opacity"),
                &mut t.text_bg_opacity,
                0.05,
                1.0,
            );
            drag_f32(
                ui,
                iris_i18n::t("Background radius"),
                &mut t.text_bg_corner,
                0.0,
                120.0,
            );
            drag_f32(
                ui,
                iris_i18n::t("Background padding"),
                &mut t.text_bg_padding,
                0.0,
                64.0,
            );
            combo(
                ui,
                "tool_text_wrap",
                iris_i18n::t("Wrap mode"),
                &mut t.text_wrap,
                &[
                    iris_core::annotation::TextWrap::None,
                    iris_core::annotation::TextWrap::Anywhere,
                    iris_core::annotation::TextWrap::Word,
                ],
                |v| v.label().to_string(),
            );
        },
    );

    card(
        ui,
        iris_i18n::t("Highlighter"),
        Some(iris_i18n::t(
            "Default width and blend mode for highlighted areas.",
        )),
        |ui| {
            drag_f32(
                ui,
                iris_i18n::t("Highlighter width (px)"),
                &mut t.highlighter_stroke_px,
                1.0,
                64.0,
            );
            combo(
                ui,
                "tool_highlight_mode",
                iris_i18n::t("Mode"),
                &mut t.highlight_mode,
                &[
                    iris_core::annotation::HighlighterMode::Line,
                    iris_core::annotation::HighlighterMode::Rect,
                ],
                |v| match v {
                    iris_core::annotation::HighlighterMode::Line => iris_i18n::t("Line").into(),
                    iris_core::annotation::HighlighterMode::Rect => {
                        iris_i18n::t("Rectangle").into()
                    }
                },
            );
            combo(
                ui,
                "tool_highlight_blend",
                iris_i18n::t("Blend mode"),
                &mut t.highlight_blend,
                &[
                    iris_core::annotation::HighlighterBlend::Multiply,
                    iris_core::annotation::HighlighterBlend::Translucent,
                ],
                |v| v.label().to_string(),
            );
            toggle(ui, iris_i18n::t("Snap to text"), &mut t.highlight_snap);
        },
    );
}

fn annotation_right_column(ui: &mut Ui, t: &mut ToolDefaults) {
    card(
        ui,
        iris_i18n::t("Arrows & Polylines"),
        Some(iris_i18n::t(
            "End markers and curvature for arrows and polylines.",
        )),
        |ui| {
            combo(
                ui,
                "tool_arrow_kind",
                iris_i18n::t("Arrow type"),
                &mut t.arrow_kind,
                &iris_core::annotation::ArrowKind::ALL,
                |v| v.label().to_string(),
            );
            toggle(ui, iris_i18n::t("Double arrow"), &mut t.arrow_double);
            toggle(ui, iris_i18n::t("Curved polyline"), &mut t.polyline_curve);
            toggle(ui, iris_i18n::t("Filled polyline"), &mut t.polyline_fill);
            combo(
                ui,
                "tool_start_marker",
                iris_i18n::t("Start marker"),
                &mut t.start_marker,
                &iris_core::annotation::EndMarker::ALL,
                |v| v.label().to_string(),
            );
            combo(
                ui,
                "tool_end_marker",
                iris_i18n::t("End marker"),
                &mut t.end_marker,
                &iris_core::annotation::EndMarker::ALL,
                |v| v.label().to_string(),
            );
        },
    );

    card(
        ui,
        iris_i18n::t("Number"),
        Some(iris_i18n::t("Style and size of auto-incrementing numbers.")),
        |ui| {
            combo(
                ui,
                "tool_number_form",
                iris_i18n::t("Format"),
                &mut t.number_form,
                &iris_core::annotation::NumberForm::ALL,
                |v| v.label().to_string(),
            );
            combo(
                ui,
                "tool_number_style",
                iris_i18n::t("Style"),
                &mut t.number_style,
                &iris_core::annotation::NumberStyle::ALL,
                |v| v.label().to_string(),
            );
            drag_f32(
                ui,
                iris_i18n::t("Size (px)"),
                &mut t.number_size,
                8.0,
                200.0,
            );
            toggle(ui, iris_i18n::t("Show arrow"), &mut t.number_arrow);
            drag_f32(
                ui,
                iris_i18n::t("Arrow width"),
                &mut t.number_arrow_width,
                1.0,
                12.0,
            );
        },
    );

    card(
        ui,
        iris_i18n::t("Mosaic"),
        Some(iris_i18n::t("Redaction mode and brush strength.")),
        |ui| {
            combo(
                ui,
                "tool_mosaic_mode",
                iris_i18n::t("Mode"),
                &mut t.mosaic_mode,
                &[
                    iris_core::annotation::MosaicMode::Mosaic,
                    iris_core::annotation::MosaicMode::Blur,
                    iris_core::annotation::MosaicMode::Solid,
                ],
                |v| v.label().to_string(),
            );
            drag_f32(
                ui,
                iris_i18n::t("Strength"),
                &mut t.mosaic_strength,
                1.0,
                64.0,
            );
            toggle(ui, iris_i18n::t("Brush mode"), &mut t.mosaic_brush);
            drag_f32(
                ui,
                iris_i18n::t("Brush width (px)"),
                &mut t.mosaic_brush_px,
                4.0,
                128.0,
            );
        },
    );

    card(
        ui,
        iris_i18n::t("Eraser & Spotlight"),
        Some(iris_i18n::t(
            "Default shapes for erasing and spotlight masks.",
        )),
        |ui| {
            toggle(ui, iris_i18n::t("Rectangular eraser"), &mut t.eraser_rect);
            drag_f32(
                ui,
                iris_i18n::t("Eraser size (px)"),
                &mut t.eraser_px,
                2.0,
                96.0,
            );
            toggle(
                ui,
                iris_i18n::t("Elliptical spotlight"),
                &mut t.spotlight_ellipse,
            );
            drag_f32(
                ui,
                iris_i18n::t("Spotlight radius"),
                &mut t.spotlight_corner,
                0.0,
                120.0,
            );
            drag_f32(
                ui,
                iris_i18n::t("Spotlight opacity"),
                &mut t.spotlight_opacity,
                0.05,
                1.0,
            );
            toggle(
                ui,
                iris_i18n::t("Spotlight stroke"),
                &mut t.spotlight_stroke,
            );
        },
    );
}

fn tone_signature(t: &ToneMapSettings) -> [u32; 7] {
    [
        t.paper_white_nits.to_bits(),
        t.peak_nits.to_bits(),
        t.exposure.to_bits(),
        t.knee.to_bits(),
        t.shoulder.to_bits(),
        t.toe.to_bits(),
        t.contrast.to_bits(),
    ]
}

fn color_format_label(format: ColorFormat) -> &'static str {
    match format {
        ColorFormat::Rgb => "rgb",
        ColorFormat::Bgr => "bgr",
        ColorFormat::Hex => "hex",
        ColorFormat::HashHex => "#hex",
        ColorFormat::HexUpper => "HEX",
        ColorFormat::HashHexUpper => "#HEX",
        ColorFormat::Hsv => "hsv",
        ColorFormat::Hsl => "hsl",
    }
}

fn color_formats_valid(formats: &[Option<ColorFormat>; 8]) -> bool {
    formats.iter().any(Option::is_some)
}

fn color_format_order(formats: &[Option<ColorFormat>; 8]) -> String {
    formats
        .iter()
        .flatten()
        .map(|format| color_format_label(*format))
        .collect::<Vec<_>>()
        .join(" → ")
}

fn color_format_choices(ui: &mut Ui, formats: &mut [Option<ColorFormat>; 8]) {
    if ui.available_width() >= 520.0 {
        egui::Grid::new("color_format_choices")
            .num_columns(2)
            .spacing([24.0, 6.0])
            .show(ui, |ui| {
                for (index, format) in ColorFormat::ALL.into_iter().enumerate() {
                    color_format_choice(ui, formats, format);
                    if index % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
    } else {
        for format in ColorFormat::ALL {
            color_format_choice(ui, formats, format);
        }
    }
}

fn color_format_choice(ui: &mut Ui, formats: &mut [Option<ColorFormat>; 8], format: ColorFormat) {
    const SAMPLE: [u8; 3] = [4, 133, 247];
    let mut selected = formats.contains(&Some(format));
    let response = ui
        .horizontal(|ui| {
            let response = ui.checkbox(
                &mut selected,
                RichText::new(color_format_label(format))
                    .size(12.5)
                    .color(TEXT),
            );
            ui.label(
                RichText::new(format_color(format, SAMPLE[0], SAMPLE[1], SAMPLE[2]))
                    .size(11.5)
                    .monospace()
                    .color(MUTED),
            );
            response
        })
        .inner;
    if response.changed() {
        set_color_format(formats, format, selected);
    }
}

/// Toggle one format while keeping enabled formats compact and in cycle order.
/// New selections append to the end so the first enabled format stays stable.
fn set_color_format(formats: &mut [Option<ColorFormat>; 8], format: ColorFormat, enabled: bool) {
    let present = formats.iter().flatten().any(|existing| *existing == format);
    if present == enabled {
        return;
    }
    let mut next = [None; 8];
    let mut index = 0;
    for existing in formats.iter().flatten().copied() {
        if existing != format {
            next[index] = Some(existing);
            index += 1;
        }
    }
    if enabled && index < next.len() {
        next[index] = Some(format);
    }
    *formats = next;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_guard_validation_and_reset_undo() {
        let mut ui = SettingsUi::new(
            RuntimeSettings::default(),
            HotkeySettings::default(),
            ToneMapSettings::default(),
        );
        // Clean window may close immediately.
        assert!(ui.allow_close());
        // Editing makes it dirty and the native close request is deferred.
        ui.runtime.park_secs = 99;
        assert!(ui.is_dirty());
        assert!(!ui.allow_close());
        assert!(ui.confirm_close);
        // Per-page reset can be undone before applying.
        ui.tab = Tab::Advanced;
        ui.reset_current_tab();
        assert_eq!(ui.runtime.park_secs, 30);
        ui.undo_tab_reset();
        assert_eq!(ui.runtime.park_secs, 99);
        // An empty colour-format selection blocks applying.
        let valid_formats = ui.runtime.color_formats;
        ui.runtime.color_formats = [None; 8];
        assert!(ui.validate_edits().is_err());
        ui.runtime.color_formats = valid_formats;
        assert!(ui.validate_edits().is_ok());
        // Duplicate global hotkeys block applying.
        ui.hotkeys.pin_clipboard = ui.hotkeys.screenshot.clone();
        assert!(ui.validate_edits().unwrap_err().contains("Hotkey conflict"));
        ui.hotkeys = HotkeySettings::default();
        // Duplicate overlay shortcuts block applying too.
        ui.runtime.shot_shortcuts.rect = ui.runtime.shot_shortcuts.select.clone();
        assert!(
            ui.validate_edits()
                .unwrap_err()
                .contains("Shortcut conflict")
        );
        ui.runtime.shot_shortcuts.rect = Hotkey {
            modifiers: Modifier::NONE,
            key: String::new(),
        };
        // Invalid save templates block applying too.
        ui.runtime.save.manual_template = "shot.jpg".into();
        assert!(ui.validate_edits().is_err());
        ui.runtime.save = iris_config::SaveSettings::default();
        assert!(ui.validate_edits().is_ok());
        // Hotkeys reset restores global and overlay bindings together.
        ui.runtime.shot_shortcuts.select = Hotkey {
            modifiers: Modifier::NONE,
            key: "Q".into(),
        };
        ui.tab = Tab::Hotkeys;
        ui.reset_current_tab();
        assert_eq!(
            ui.runtime.shot_shortcuts,
            RuntimeSettings::default().shot_shortcuts
        );
    }

    #[test]
    fn color_format_selection_tracks_order_and_reset() {
        let mut ui = SettingsUi::new(
            RuntimeSettings::default(),
            HotkeySettings::default(),
            ToneMapSettings::default(),
        );
        set_color_format(&mut ui.runtime.color_formats, ColorFormat::Hsv, true);
        set_color_format(&mut ui.runtime.color_formats, ColorFormat::Rgb, false);
        assert_eq!(
            ui.runtime.color_formats,
            [
                Some(ColorFormat::HashHex),
                Some(ColorFormat::Hsv),
                None,
                None,
                None,
                None,
                None,
                None
            ]
        );
        assert_eq!(color_format_order(&ui.runtime.color_formats), "#hex → hsv");

        let mut formats = [None; 8];
        for format in ColorFormat::ALL {
            set_color_format(&mut formats, format, true);
            set_color_format(&mut formats, format, true);
        }
        assert_eq!(formats, ColorFormat::ALL.map(Some));

        assert!(ui.is_dirty());
        ui.tab = Tab::Capture;
        ui.reset_current_tab();
        assert_eq!(
            ui.runtime.color_formats,
            RuntimeSettings::default().color_formats
        );
        ui.undo_tab_reset();
        assert_eq!(
            ui.runtime.color_formats,
            [
                Some(ColorFormat::HashHex),
                Some(ColorFormat::Hsv),
                None,
                None,
                None,
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn records_all_keys_and_side_specific_modifiers() {
        let mut ui = SettingsUi::new(
            RuntimeSettings::default(),
            HotkeySettings::default(),
            ToneMapSettings::default(),
        );
        ui.recording = Some(RecordTarget::Shot(ShotShortcutId::Undo));
        ui.handle_native_key_code(KeyCode::ControlRight, true, false);
        ui.handle_native_key_code(KeyCode::KeyZ, true, false);
        let undo = &ui.runtime.shot_shortcuts.undo;
        assert_eq!(undo.key, "Z");
        assert!(undo.modifiers.control);
        assert_eq!(undo.modifiers.control_side, ModifierSide::Right);
        assert_eq!(undo.label(), "RightCtrl+Z");
        ui.handle_native_key_code(KeyCode::ControlRight, false, false);

        ui.recording = Some(RecordTarget::Shot(ShotShortcutId::CycleColorFormat));
        ui.handle_native_key_code(KeyCode::ShiftRight, true, false);
        ui.handle_native_key_code(KeyCode::ShiftRight, false, false);
        let format = &ui.runtime.shot_shortcuts.cycle_color_format;
        assert_eq!(format.key, "ShiftRight");
        assert!(format.modifiers.is_none());
        assert_eq!(format.label(), "RightShift");

        ui.recording = Some(RecordTarget::Shot(ShotShortcutId::WindowOnlyElements));
        ui.handle_native_key_code(KeyCode::ShiftRight, true, false);
        ui.handle_native_key_code(KeyCode::Tab, true, false);
        let window_only = &ui.runtime.shot_shortcuts.window_only_elements;
        assert_eq!(window_only.key, "Tab");
        assert_eq!(window_only.modifiers.shift_side, ModifierSide::Right);
        assert_eq!(window_only.label(), "RightShift+Tab");
        ui.handle_native_key_code(KeyCode::ShiftRight, false, false);

        ui.recording = Some(RecordTarget::Shot(ShotShortcutId::Cancel));
        ui.handle_native_key_code(KeyCode::Delete, true, false);
        assert_eq!(ui.runtime.shot_shortcuts.cancel.key, "Delete");

        ui.recording = Some(RecordTarget::Shot(ShotShortcutId::Pin));
        ui.handle_native_key_code(KeyCode::NumpadEnter, true, false);
        assert_eq!(ui.runtime.shot_shortcuts.pin.key, "NumpadEnter");
    }

    #[test]
    fn stores_system_diagnostics_from_provider() {
        let diag = SystemDiagnostics {
            version: "1.0.0".into(),
            platform: "TestOS 1.0 (x86_64)".into(),
            session: "Test".into(),
            compositor: "Test WM".into(),
            detection_source: "unit test".into(),
            capabilities: Vec::new(),
            system_action: None,
        };
        let ui = SettingsUi::new(
            RuntimeSettings::default(),
            HotkeySettings::default(),
            ToneMapSettings::default(),
        )
        .with_diagnostics_provider({
            let diag = diag.clone();
            move || diag.clone()
        });
        assert_eq!(ui.system_diagnostics, Some(diag));
        assert!(ui.diagnostics_provider.is_some());
    }

    #[test]
    fn records_global_hotkey_modifier_combinations() {
        let mut ui = SettingsUi::new(
            RuntimeSettings::default(),
            HotkeySettings::default(),
            ToneMapSettings::default(),
        );
        ui.recording = Some(RecordTarget::Global(0));
        ui.handle_native_key_code(KeyCode::ControlLeft, true, false);
        ui.handle_native_key_code(KeyCode::AltLeft, true, false);
        ui.handle_native_key_code(KeyCode::KeyA, true, false);
        let screenshot = &ui.hotkeys.screenshot;
        assert_eq!(screenshot.key, "A");
        assert!(screenshot.modifiers.control);
        assert!(screenshot.modifiers.alt);
        let expected = if cfg!(target_os = "macos") {
            "Ctrl+Option+A"
        } else {
            "Ctrl+Alt+A"
        };
        assert_eq!(screenshot.label(), expected);

        ui.handle_native_key_code(KeyCode::AltLeft, false, false);
        ui.handle_native_key_code(KeyCode::ControlLeft, false, false);
        ui.hotkeys.restore_pin = Hotkey {
            modifiers: Modifier::NONE,
            key: String::new(),
        };
        ui.recording = Some(RecordTarget::Global(2));
        ui.handle_native_key_code(KeyCode::BracketLeft, true, false);
        assert!(!ui.hotkeys.restore_pin.is_bound());
    }
}
