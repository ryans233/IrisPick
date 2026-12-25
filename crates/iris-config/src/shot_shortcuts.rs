//! Shortcut bindings inside the screenshot overlay.
//!
//! Kept separate from the global hotkeys: these only apply while the overlay
//! is focused, are applied immediately after settings change, and can be
//! cleared. Multi-mode annotation tools have one cycling binding plus optional
//! direct bindings for each individual mode.

use serde::{Deserialize, Serialize};

use crate::hotkeys::{Hotkey, Modifier, parse_shortcut_binding, sanitize_shortcut_binding};

/// One editable overlay shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotShortcutId {
    Select,
    GeometryCycle,
    Rect,
    Ellipse,
    Spotlight,
    ArrowCycle,
    Arrow,
    Polyline,
    PencilCycle,
    Pen,
    Highlighter,
    Text,
    Number,
    PrivacyCycle,
    Mosaic,
    Blur,
    Eraser,
    Undo,
    Redo,
    Clear,
    HdrCurve,
    Ocr,
    Pin,
    Copy,
    Save,
    QuickSave,
    PickColor,
    CycleColorFormat,
    PickerUp,
    PickerDown,
    PickerLeft,
    PickerRight,
    ExposureDown,
    ExposureUp,
    ToggleElements,
    WindowOnlyElements,
    Cancel,
}

impl ShotShortcutId {
    pub const ALL: [Self; 37] = [
        Self::Select,
        Self::GeometryCycle,
        Self::Rect,
        Self::Ellipse,
        Self::Spotlight,
        Self::ArrowCycle,
        Self::Arrow,
        Self::Polyline,
        Self::PencilCycle,
        Self::Pen,
        Self::Highlighter,
        Self::Text,
        Self::Number,
        Self::PrivacyCycle,
        Self::Mosaic,
        Self::Blur,
        Self::Eraser,
        Self::Undo,
        Self::Redo,
        Self::Clear,
        Self::HdrCurve,
        Self::Ocr,
        Self::Pin,
        Self::Copy,
        Self::Save,
        Self::QuickSave,
        Self::PickColor,
        Self::CycleColorFormat,
        Self::PickerUp,
        Self::PickerDown,
        Self::PickerLeft,
        Self::PickerRight,
        Self::ExposureDown,
        Self::ExposureUp,
        Self::ToggleElements,
        Self::WindowOnlyElements,
        Self::Cancel,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Select => iris_i18n::t("Select tool"),
            Self::GeometryCycle => iris_i18n::t("Geometry tools (cycle)"),
            Self::Rect => iris_i18n::t("Direct: Rectangle"),
            Self::Ellipse => iris_i18n::t("Direct: Ellipse"),
            Self::Spotlight => iris_i18n::t("Direct: Spotlight"),
            Self::ArrowCycle => iris_i18n::t("Arrow tools (cycle)"),
            Self::Arrow => iris_i18n::t("Direct: Arrow"),
            Self::Polyline => iris_i18n::t("Direct: Polyline"),
            Self::PencilCycle => iris_i18n::t("Pen tools (cycle)"),
            Self::Pen => iris_i18n::t("Direct: Pen"),
            Self::Highlighter => iris_i18n::t("Direct: Highlighter"),
            Self::Text => iris_i18n::t("Text"),
            Self::Number => iris_i18n::t("Number"),
            Self::PrivacyCycle => iris_i18n::t("Privacy tools (cycle)"),
            Self::Mosaic => iris_i18n::t("Direct: Mosaic"),
            Self::Blur => iris_i18n::t("Direct: Blur"),
            Self::Eraser => iris_i18n::t("Eraser"),
            Self::Undo => iris_i18n::t("Undo"),
            Self::Redo => iris_i18n::t("Redo"),
            Self::Clear => iris_i18n::t("Clear all annotations"),
            Self::HdrCurve => iris_i18n::t("HDR curve"),
            Self::Ocr => iris_i18n::t("OCR text recognition"),
            Self::Pin => iris_i18n::t("Pin"),
            Self::Copy => iris_i18n::t("Copy"),
            Self::Save => iris_i18n::t("Save"),
            Self::QuickSave => iris_i18n::t("Quick save"),
            Self::PickColor => iris_i18n::t("Pick color"),
            Self::CycleColorFormat => iris_i18n::t("Cycle color format"),
            Self::PickerUp => iris_i18n::t("Magnifier up"),
            Self::PickerDown => iris_i18n::t("Magnifier down"),
            Self::PickerLeft => iris_i18n::t("Magnifier left"),
            Self::PickerRight => iris_i18n::t("Magnifier right"),
            Self::ExposureDown => iris_i18n::t("Decrease exposure"),
            Self::ExposureUp => iris_i18n::t("Increase exposure"),
            Self::ToggleElements => iris_i18n::t("Toggle element detection"),
            Self::WindowOnlyElements => iris_i18n::t("Window-only element detection"),
            Self::Cancel => iris_i18n::t("Cancel / Exit"),
        }
    }

    /// First settings column: annotation tools and annotation/recognition
    /// actions. Everything else goes in the second column.
    pub fn is_primary_column(self) -> bool {
        matches!(
            self,
            Self::Select
                | Self::GeometryCycle
                | Self::Rect
                | Self::Ellipse
                | Self::Spotlight
                | Self::ArrowCycle
                | Self::Arrow
                | Self::Polyline
                | Self::PencilCycle
                | Self::Pen
                | Self::Highlighter
                | Self::Text
                | Self::Number
                | Self::PrivacyCycle
                | Self::Mosaic
                | Self::Blur
                | Self::Eraser
                | Self::Undo
                | Self::Redo
                | Self::Clear
                | Self::HdrCurve
                | Self::Ocr
        )
    }

    /// Picker-only shortcuts should not steal keys from normal tools while
    /// the magnifier is inactive.
    pub fn requires_picker(self) -> bool {
        matches!(
            self,
            Self::PickColor
                | Self::CycleColorFormat
                | Self::PickerUp
                | Self::PickerDown
                | Self::PickerLeft
                | Self::PickerRight
        )
    }
}

/// Overlay shortcuts. Empty bindings are intentionally disabled shortcuts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShotShortcuts {
    pub select: Hotkey,
    pub geometry_cycle: Hotkey,
    pub rect: Hotkey,
    pub ellipse: Hotkey,
    pub spotlight: Hotkey,
    pub arrow_cycle: Hotkey,
    pub arrow: Hotkey,
    pub polyline: Hotkey,
    pub pencil_cycle: Hotkey,
    pub pen: Hotkey,
    pub highlighter: Hotkey,
    pub text: Hotkey,
    pub number: Hotkey,
    pub privacy_cycle: Hotkey,
    pub mosaic: Hotkey,
    pub blur: Hotkey,
    pub eraser: Hotkey,
    pub undo: Hotkey,
    pub redo: Hotkey,
    pub clear: Hotkey,
    pub hdr_curve: Hotkey,
    pub ocr: Hotkey,
    pub pin: Hotkey,
    pub copy: Hotkey,
    pub save: Hotkey,
    pub quick_save: Hotkey,
    pub pick_color: Hotkey,
    pub cycle_color_format: Hotkey,
    pub picker_up: Hotkey,
    pub picker_down: Hotkey,
    pub picker_left: Hotkey,
    pub picker_right: Hotkey,
    pub exposure_down: Hotkey,
    pub exposure_up: Hotkey,
    pub toggle_elements: Hotkey,
    pub window_only_elements: Hotkey,
    pub cancel: Hotkey,
}

fn plain(key: &str) -> Hotkey {
    Hotkey::new(Modifier::NONE, key)
}

fn unbound() -> Hotkey {
    plain("")
}

fn command_modifier() -> Modifier {
    if cfg!(target_os = "macos") {
        Modifier {
            command: true,
            ..Modifier::NONE
        }
    } else {
        Modifier {
            control: true,
            ..Modifier::NONE
        }
    }
}

fn command(key: &str) -> Hotkey {
    Hotkey::new(command_modifier(), key)
}

fn command_shift(key: &str) -> Hotkey {
    Hotkey::new(
        Modifier {
            shift: true,
            ..command_modifier()
        },
        key,
    )
}

impl Default for ShotShortcuts {
    fn default() -> Self {
        Self::for_current_platform()
    }
}

impl ShotShortcuts {
    pub fn for_current_platform() -> Self {
        Self {
            select: plain("1"),
            geometry_cycle: plain("2"),
            rect: unbound(),
            ellipse: unbound(),
            spotlight: unbound(),
            arrow_cycle: plain("3"),
            arrow: unbound(),
            polyline: unbound(),
            pencil_cycle: plain("4"),
            pen: unbound(),
            highlighter: unbound(),
            text: plain("5"),
            number: plain("6"),
            privacy_cycle: plain("7"),
            mosaic: unbound(),
            blur: unbound(),
            eraser: plain("8"),
            undo: command("Z"),
            redo: command_shift("Z"),
            clear: unbound(),
            hdr_curve: plain("H"),
            ocr: plain("O"),
            pin: plain("T"),
            copy: command("C"),
            save: command("S"),
            quick_save: command_shift("S"),
            pick_color: plain("C"),
            cycle_color_format: plain("Shift"),
            picker_up: plain("W"),
            picker_down: plain("S"),
            picker_left: plain("A"),
            picker_right: plain("D"),
            exposure_down: plain("["),
            exposure_up: plain("]"),
            toggle_elements: plain("Tab"),
            window_only_elements: Hotkey::new(
                Modifier {
                    shift: true,
                    ..Modifier::NONE
                },
                "Tab",
            ),
            cancel: plain("Esc"),
        }
    }

    pub fn get(&self, id: ShotShortcutId) -> &Hotkey {
        match id {
            ShotShortcutId::Select => &self.select,
            ShotShortcutId::GeometryCycle => &self.geometry_cycle,
            ShotShortcutId::Rect => &self.rect,
            ShotShortcutId::Ellipse => &self.ellipse,
            ShotShortcutId::Spotlight => &self.spotlight,
            ShotShortcutId::ArrowCycle => &self.arrow_cycle,
            ShotShortcutId::Arrow => &self.arrow,
            ShotShortcutId::Polyline => &self.polyline,
            ShotShortcutId::PencilCycle => &self.pencil_cycle,
            ShotShortcutId::Pen => &self.pen,
            ShotShortcutId::Highlighter => &self.highlighter,
            ShotShortcutId::Text => &self.text,
            ShotShortcutId::Number => &self.number,
            ShotShortcutId::PrivacyCycle => &self.privacy_cycle,
            ShotShortcutId::Mosaic => &self.mosaic,
            ShotShortcutId::Blur => &self.blur,
            ShotShortcutId::Eraser => &self.eraser,
            ShotShortcutId::Undo => &self.undo,
            ShotShortcutId::Redo => &self.redo,
            ShotShortcutId::Clear => &self.clear,
            ShotShortcutId::HdrCurve => &self.hdr_curve,
            ShotShortcutId::Ocr => &self.ocr,
            ShotShortcutId::Pin => &self.pin,
            ShotShortcutId::Copy => &self.copy,
            ShotShortcutId::Save => &self.save,
            ShotShortcutId::QuickSave => &self.quick_save,
            ShotShortcutId::PickColor => &self.pick_color,
            ShotShortcutId::CycleColorFormat => &self.cycle_color_format,
            ShotShortcutId::PickerUp => &self.picker_up,
            ShotShortcutId::PickerDown => &self.picker_down,
            ShotShortcutId::PickerLeft => &self.picker_left,
            ShotShortcutId::PickerRight => &self.picker_right,
            ShotShortcutId::ExposureDown => &self.exposure_down,
            ShotShortcutId::ExposureUp => &self.exposure_up,
            ShotShortcutId::ToggleElements => &self.toggle_elements,
            ShotShortcutId::WindowOnlyElements => &self.window_only_elements,
            ShotShortcutId::Cancel => &self.cancel,
        }
    }

    pub fn set(&mut self, id: ShotShortcutId, binding: Hotkey) {
        match id {
            ShotShortcutId::Select => self.select = binding,
            ShotShortcutId::GeometryCycle => self.geometry_cycle = binding,
            ShotShortcutId::Rect => self.rect = binding,
            ShotShortcutId::Ellipse => self.ellipse = binding,
            ShotShortcutId::Spotlight => self.spotlight = binding,
            ShotShortcutId::ArrowCycle => self.arrow_cycle = binding,
            ShotShortcutId::Arrow => self.arrow = binding,
            ShotShortcutId::Polyline => self.polyline = binding,
            ShotShortcutId::PencilCycle => self.pencil_cycle = binding,
            ShotShortcutId::Pen => self.pen = binding,
            ShotShortcutId::Highlighter => self.highlighter = binding,
            ShotShortcutId::Text => self.text = binding,
            ShotShortcutId::Number => self.number = binding,
            ShotShortcutId::PrivacyCycle => self.privacy_cycle = binding,
            ShotShortcutId::Mosaic => self.mosaic = binding,
            ShotShortcutId::Blur => self.blur = binding,
            ShotShortcutId::Eraser => self.eraser = binding,
            ShotShortcutId::Undo => self.undo = binding,
            ShotShortcutId::Redo => self.redo = binding,
            ShotShortcutId::Clear => self.clear = binding,
            ShotShortcutId::HdrCurve => self.hdr_curve = binding,
            ShotShortcutId::Ocr => self.ocr = binding,
            ShotShortcutId::Pin => self.pin = binding,
            ShotShortcutId::Copy => self.copy = binding,
            ShotShortcutId::Save => self.save = binding,
            ShotShortcutId::QuickSave => self.quick_save = binding,
            ShotShortcutId::PickColor => self.pick_color = binding,
            ShotShortcutId::CycleColorFormat => self.cycle_color_format = binding,
            ShotShortcutId::PickerUp => self.picker_up = binding,
            ShotShortcutId::PickerDown => self.picker_down = binding,
            ShotShortcutId::PickerLeft => self.picker_left = binding,
            ShotShortcutId::PickerRight => self.picker_right = binding,
            ShotShortcutId::ExposureDown => self.exposure_down = binding,
            ShotShortcutId::ExposureUp => self.exposure_up = binding,
            ShotShortcutId::ToggleElements => self.toggle_elements = binding,
            ShotShortcutId::WindowOnlyElements => self.window_only_elements = binding,
            ShotShortcutId::Cancel => self.cancel = binding,
        }
    }

    pub fn entries(&self) -> [(ShotShortcutId, &Hotkey); 37] {
        [
            (ShotShortcutId::Select, &self.select),
            (ShotShortcutId::GeometryCycle, &self.geometry_cycle),
            (ShotShortcutId::Rect, &self.rect),
            (ShotShortcutId::Ellipse, &self.ellipse),
            (ShotShortcutId::Spotlight, &self.spotlight),
            (ShotShortcutId::ArrowCycle, &self.arrow_cycle),
            (ShotShortcutId::Arrow, &self.arrow),
            (ShotShortcutId::Polyline, &self.polyline),
            (ShotShortcutId::PencilCycle, &self.pencil_cycle),
            (ShotShortcutId::Pen, &self.pen),
            (ShotShortcutId::Highlighter, &self.highlighter),
            (ShotShortcutId::Text, &self.text),
            (ShotShortcutId::Number, &self.number),
            (ShotShortcutId::PrivacyCycle, &self.privacy_cycle),
            (ShotShortcutId::Mosaic, &self.mosaic),
            (ShotShortcutId::Blur, &self.blur),
            (ShotShortcutId::Eraser, &self.eraser),
            (ShotShortcutId::Undo, &self.undo),
            (ShotShortcutId::Redo, &self.redo),
            (ShotShortcutId::Clear, &self.clear),
            (ShotShortcutId::HdrCurve, &self.hdr_curve),
            (ShotShortcutId::Ocr, &self.ocr),
            (ShotShortcutId::Pin, &self.pin),
            (ShotShortcutId::Copy, &self.copy),
            (ShotShortcutId::Save, &self.save),
            (ShotShortcutId::QuickSave, &self.quick_save),
            (ShotShortcutId::PickColor, &self.pick_color),
            (ShotShortcutId::CycleColorFormat, &self.cycle_color_format),
            (ShotShortcutId::PickerUp, &self.picker_up),
            (ShotShortcutId::PickerDown, &self.picker_down),
            (ShotShortcutId::PickerLeft, &self.picker_left),
            (ShotShortcutId::PickerRight, &self.picker_right),
            (ShotShortcutId::ExposureDown, &self.exposure_down),
            (ShotShortcutId::ExposureUp, &self.exposure_up),
            (ShotShortcutId::ToggleElements, &self.toggle_elements),
            (
                ShotShortcutId::WindowOnlyElements,
                &self.window_only_elements,
            ),
            (ShotShortcutId::Cancel, &self.cancel),
        ]
    }

    /// Reject duplicates among overlay shortcuts. Empty bindings are allowed.
    pub fn validate(&self) -> Result<(), String> {
        let entries = self.entries();
        for (index, (id, binding)) in entries.iter().enumerate() {
            if !binding.is_bound() {
                continue;
            }
            for (other_id, other) in entries.iter().skip(index + 1) {
                if other.is_bound() && binding.label().eq_ignore_ascii_case(&other.label()) {
                    let binding_label = binding.label();
                    return Err(iris_i18n::tf(
                        "Shortcut conflict: {first} and {second} are both bound to {binding}",
                        &[
                            ("first", id.label()),
                            ("second", other_id.label()),
                            ("binding", &binding_label),
                        ],
                    ));
                }
            }
        }
        Ok(())
    }

    /// Keep intentionally cleared bindings and replace unrepresentable values
    /// with the platform default.
    pub fn sanitized(self) -> Self {
        let defaults = Self::default();
        let fix = |binding: Hotkey, default: Hotkey| sanitize_shortcut_binding(binding, default);
        Self {
            select: fix(self.select, defaults.select),
            geometry_cycle: fix(self.geometry_cycle, defaults.geometry_cycle),
            rect: fix(self.rect, defaults.rect),
            ellipse: fix(self.ellipse, defaults.ellipse),
            spotlight: fix(self.spotlight, defaults.spotlight),
            arrow_cycle: fix(self.arrow_cycle, defaults.arrow_cycle),
            arrow: fix(self.arrow, defaults.arrow),
            polyline: fix(self.polyline, defaults.polyline),
            pencil_cycle: fix(self.pencil_cycle, defaults.pencil_cycle),
            pen: fix(self.pen, defaults.pen),
            highlighter: fix(self.highlighter, defaults.highlighter),
            text: fix(self.text, defaults.text),
            number: fix(self.number, defaults.number),
            privacy_cycle: fix(self.privacy_cycle, defaults.privacy_cycle),
            mosaic: fix(self.mosaic, defaults.mosaic),
            blur: fix(self.blur, defaults.blur),
            eraser: fix(self.eraser, defaults.eraser),
            undo: fix(self.undo, defaults.undo),
            redo: fix(self.redo, defaults.redo),
            clear: fix(self.clear, defaults.clear),
            hdr_curve: fix(self.hdr_curve, defaults.hdr_curve),
            ocr: fix(self.ocr, defaults.ocr),
            pin: fix(self.pin, defaults.pin),
            copy: fix(self.copy, defaults.copy),
            save: fix(self.save, defaults.save),
            quick_save: fix(self.quick_save, defaults.quick_save),
            pick_color: fix(self.pick_color, defaults.pick_color),
            cycle_color_format: fix(self.cycle_color_format, defaults.cycle_color_format),
            picker_up: fix(self.picker_up, defaults.picker_up),
            picker_down: fix(self.picker_down, defaults.picker_down),
            picker_left: fix(self.picker_left, defaults.picker_left),
            picker_right: fix(self.picker_right, defaults.picker_right),
            exposure_down: fix(self.exposure_down, defaults.exposure_down),
            exposure_up: fix(self.exposure_up, defaults.exposure_up),
            toggle_elements: fix(self.toggle_elements, defaults.toggle_elements),
            window_only_elements: fix(self.window_only_elements, defaults.window_only_elements),
            cancel: fix(self.cancel, defaults.cancel),
        }
    }

    /// Apply one `IRISPICK_SHOT_*` environment override. An empty value clears
    /// the binding.
    pub fn apply(&mut self, key: &str, value: &str) {
        let Some(id) = env_target(key) else {
            return;
        };
        if value.trim().is_empty() {
            self.set(id, unbound());
            return;
        }
        match parse_shortcut_binding(value) {
            Ok(binding) => self.set(id, binding),
            Err(err) => log::warn!("ignore {key}={value}: {err}"),
        }
    }
}

fn env_target(key: &str) -> Option<ShotShortcutId> {
    Some(match key {
        "IRISPICK_SHOT_SELECT" => ShotShortcutId::Select,
        "IRISPICK_SHOT_GEOMETRY_CYCLE" => ShotShortcutId::GeometryCycle,
        "IRISPICK_SHOT_RECT" => ShotShortcutId::Rect,
        "IRISPICK_SHOT_ELLIPSE" => ShotShortcutId::Ellipse,
        "IRISPICK_SHOT_SPOTLIGHT" => ShotShortcutId::Spotlight,
        "IRISPICK_SHOT_ARROW_CYCLE" => ShotShortcutId::ArrowCycle,
        "IRISPICK_SHOT_ARROW" => ShotShortcutId::Arrow,
        "IRISPICK_SHOT_POLYLINE" => ShotShortcutId::Polyline,
        "IRISPICK_SHOT_PENCIL_CYCLE" => ShotShortcutId::PencilCycle,
        "IRISPICK_SHOT_PEN" => ShotShortcutId::Pen,
        "IRISPICK_SHOT_HIGHLIGHTER" => ShotShortcutId::Highlighter,
        "IRISPICK_SHOT_TEXT" => ShotShortcutId::Text,
        "IRISPICK_SHOT_NUMBER" => ShotShortcutId::Number,
        "IRISPICK_SHOT_PRIVACY_CYCLE" => ShotShortcutId::PrivacyCycle,
        "IRISPICK_SHOT_MOSAIC" => ShotShortcutId::Mosaic,
        "IRISPICK_SHOT_BLUR" => ShotShortcutId::Blur,
        "IRISPICK_SHOT_ERASER" => ShotShortcutId::Eraser,
        "IRISPICK_SHOT_UNDO" => ShotShortcutId::Undo,
        "IRISPICK_SHOT_REDO" => ShotShortcutId::Redo,
        "IRISPICK_SHOT_CLEAR" => ShotShortcutId::Clear,
        "IRISPICK_SHOT_HDR" => ShotShortcutId::HdrCurve,
        "IRISPICK_SHOT_OCR" => ShotShortcutId::Ocr,
        "IRISPICK_SHOT_PIN" => ShotShortcutId::Pin,
        "IRISPICK_SHOT_COPY" => ShotShortcutId::Copy,
        "IRISPICK_SHOT_SAVE" => ShotShortcutId::Save,
        "IRISPICK_SHOT_QUICK_SAVE" => ShotShortcutId::QuickSave,
        "IRISPICK_SHOT_PICK_COLOR" => ShotShortcutId::PickColor,
        "IRISPICK_SHOT_COLOR_FORMAT" => ShotShortcutId::CycleColorFormat,
        "IRISPICK_SHOT_PICKER_UP" => ShotShortcutId::PickerUp,
        "IRISPICK_SHOT_PICKER_DOWN" => ShotShortcutId::PickerDown,
        "IRISPICK_SHOT_PICKER_LEFT" => ShotShortcutId::PickerLeft,
        "IRISPICK_SHOT_PICKER_RIGHT" => ShotShortcutId::PickerRight,
        "IRISPICK_SHOT_EXPOSURE_DOWN" => ShotShortcutId::ExposureDown,
        "IRISPICK_SHOT_EXPOSURE_UP" => ShotShortcutId::ExposureUp,
        "IRISPICK_SHOT_TOGGLE_ELEMENTS" => ShotShortcutId::ToggleElements,
        "IRISPICK_SHOT_WINDOW_ONLY" => ShotShortcutId::WindowOnlyElements,
        "IRISPICK_SHOT_CANCEL" => ShotShortcutId::Cancel,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_screenshot_layout() {
        let keys = ShotShortcuts::for_current_platform();
        assert_eq!(keys.select.label(), "1");
        assert_eq!(keys.geometry_cycle.label(), "2");
        assert_eq!(keys.arrow_cycle.label(), "3");
        assert_eq!(keys.pencil_cycle.label(), "4");
        assert_eq!(keys.text.label(), "5");
        assert_eq!(keys.number.label(), "6");
        assert_eq!(keys.privacy_cycle.label(), "7");
        assert_eq!(keys.eraser.label(), "8");
        assert_eq!(keys.hdr_curve.label(), "H");
        assert_eq!(keys.ocr.label(), "O");
        assert_eq!(keys.pin.label(), "T");
        assert_eq!(keys.pick_color.label(), "C");
        assert_eq!(keys.cycle_color_format.label(), "Shift");
        assert_eq!(keys.picker_up.label(), "W");
        assert_eq!(keys.picker_down.label(), "S");
        assert_eq!(keys.picker_left.label(), "A");
        assert_eq!(keys.picker_right.label(), "D");
        assert_eq!(keys.exposure_down.label(), "[");
        assert_eq!(keys.exposure_up.label(), "]");
        assert_eq!(keys.toggle_elements.label(), "Tab");
        assert_eq!(keys.window_only_elements.label(), "Shift+Tab");
        assert_eq!(keys.cancel.label(), "Esc");
        assert!(!keys.clear.is_bound());
        assert!(!keys.rect.is_bound());
        #[cfg(target_os = "macos")]
        {
            assert_eq!(keys.undo.label(), "Cmd+Z");
            assert_eq!(keys.redo.label(), "Cmd+Shift+Z");
            assert_eq!(keys.copy.label(), "Cmd+C");
            assert_eq!(keys.save.label(), "Cmd+S");
            assert_eq!(keys.quick_save.label(), "Cmd+Shift+S");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(keys.undo.label(), "Ctrl+Z");
            assert_eq!(keys.redo.label(), "Ctrl+Shift+Z");
            assert_eq!(keys.copy.label(), "Ctrl+C");
            assert_eq!(keys.save.label(), "Ctrl+S");
            assert_eq!(keys.quick_save.label(), "Ctrl+Shift+S");
        }
        assert!(keys.validate().is_ok());
    }

    #[test]
    fn validate_rejects_duplicate_overlay_shortcuts() {
        let mut keys = ShotShortcuts::default();
        keys.rect = keys.select.clone();
        let err = keys.validate().unwrap_err();
        assert!(err.contains("Shortcut conflict"));
        keys.rect = unbound();
        assert!(keys.validate().is_ok());
    }

    #[test]
    fn sanitized_preserves_cleared_binding_and_repairs_bad_key() {
        let keys = ShotShortcuts {
            clear: Hotkey {
                modifiers: Modifier::NONE,
                key: String::new(),
            },
            ocr: Hotkey {
                modifiers: Modifier::NONE,
                key: "F36".into(),
            },
            ..ShotShortcuts::default()
        };
        let clean = keys.sanitized();
        assert!(!clean.clear.is_bound());
        assert_eq!(clean.ocr, ShotShortcuts::default().ocr);
    }

    #[test]
    fn env_overrides_and_clears() {
        let mut keys = ShotShortcuts::default();
        keys.apply("IRISPICK_SHOT_SELECT", "Q");
        keys.apply("IRISPICK_SHOT_CLEAR", "Ctrl+Shift+F13");
        keys.apply("IRISPICK_SHOT_CLEAR", "X");
        keys.apply("IRISPICK_SHOT_PIN", "");
        keys.apply("IRISPICK_SHOT_COLOR_FORMAT", "Shift");
        keys.apply("IRISPICK_SHOT_EXPOSURE_UP", "]");
        keys.apply("IRISPICK_SHOT_WINDOW_ONLY", "Shift+Tab");
        keys.apply("IRISPICK_SHOT_CANCEL", "F8");
        keys.apply("IRISPICK_HOTKEY_SCREENSHOT", "F2");
        assert_eq!(keys.select.label(), "Q");
        assert_eq!(keys.clear.label(), "X");
        assert_eq!(keys.cycle_color_format.label(), "Shift");
        assert_eq!(keys.exposure_up.label(), "]");
        assert_eq!(keys.window_only_elements.label(), "Shift+Tab");
        assert_eq!(keys.cancel.label(), "F8");
        assert!(!keys.pin.is_bound());
        assert_eq!(keys.geometry_cycle.label(), "2");
    }

    #[test]
    fn columns_split_tools_from_output_and_auxiliary_shortcuts() {
        let primary: Vec<_> = ShotShortcutId::ALL
            .into_iter()
            .filter(|id| id.is_primary_column())
            .collect();
        let secondary: Vec<_> = ShotShortcutId::ALL
            .into_iter()
            .filter(|id| !id.is_primary_column())
            .collect();
        assert!(primary.contains(&ShotShortcutId::Select));
        assert!(primary.contains(&ShotShortcutId::Rect));
        assert!(primary.contains(&ShotShortcutId::HdrCurve));
        assert!(primary.contains(&ShotShortcutId::Ocr));
        assert!(secondary.contains(&ShotShortcutId::Copy));
        assert!(secondary.contains(&ShotShortcutId::Pin));
        assert!(secondary.contains(&ShotShortcutId::Save));
        assert!(secondary.contains(&ShotShortcutId::QuickSave));
        assert!(secondary.contains(&ShotShortcutId::PickColor));
        assert!(secondary.contains(&ShotShortcutId::Cancel));
        assert_eq!(primary.len() + secondary.len(), ShotShortcutId::ALL.len());
    }
}
