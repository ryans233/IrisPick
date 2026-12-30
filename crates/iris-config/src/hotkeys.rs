//! Global hotkey bindings and their platform defaults.
//!
//! Kept in `iris-config` so the app and both platform services share one
//! description. Platform crates map [`Code`] to their native key codes.
//! Values come from `settings.json`/`IRISPICK_HOTKEY_*` and are editable in
//! the settings window.

use serde::{Deserialize, Serialize};
/// Action triggered by a global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HotkeyAction {
    Screenshot,
    PinClipboard,
    RestorePin,
}

/// Which physical side of a modifier is required. `Any` keeps legacy generic
/// bindings that accept either side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModifierSide {
    #[default]
    Any,
    Left,
    Right,
}

impl ModifierSide {
    pub fn is_any(&self) -> bool {
        *self == Self::Any
    }
}

/// Modifier bits shared by both platforms. `Command` maps to Meta on macOS and
/// Windows key on Windows; `Alt` maps to Option on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifier {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub command: bool,
    #[serde(default, skip_serializing_if = "ModifierSide::is_any")]
    pub control_side: ModifierSide,
    #[serde(default, skip_serializing_if = "ModifierSide::is_any")]
    pub alt_side: ModifierSide,
    #[serde(default, skip_serializing_if = "ModifierSide::is_any")]
    pub shift_side: ModifierSide,
    #[serde(default, skip_serializing_if = "ModifierSide::is_any")]
    pub command_side: ModifierSide,
}

impl Modifier {
    pub const NONE: Self = Self {
        control: false,
        alt: false,
        shift: false,
        command: false,
        control_side: ModifierSide::Any,
        alt_side: ModifierSide::Any,
        shift_side: ModifierSide::Any,
        command_side: ModifierSide::Any,
    };

    pub fn is_none(&self) -> bool {
        !self.control && !self.alt && !self.shift && !self.command
    }

    fn side_prefix(side: ModifierSide) -> &'static str {
        match side {
            ModifierSide::Any => "",
            ModifierSide::Left => iris_i18n::t("Left"),
            ModifierSide::Right => iris_i18n::t("Right"),
        }
    }

    /// Canonical display order across platforms. macOS calls the Alt key
    /// Option; never present it as Alt there.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.control {
            parts.push(format!("{}Ctrl", Self::side_prefix(self.control_side)));
        }
        if self.alt {
            let name = if cfg!(target_os = "macos") {
                "Option"
            } else {
                "Alt"
            };
            parts.push(format!("{}{name}", Self::side_prefix(self.alt_side)));
        }
        if self.command {
            parts.push(format!("{}Cmd", Self::side_prefix(self.command_side)));
        }
        if self.shift {
            parts.push(format!("{}Shift", Self::side_prefix(self.shift_side)));
        }
        parts.join("+")
    }
}

/// A key combination: optional modifiers plus a logical/physical key name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub modifiers: Modifier,
    /// `F1`–`F35`, `A`–`Z`, `0`–`9`, punctuation symbols, or a canonical key
    /// name such as `Tab`, `Esc`, `Space`, `ControlLeft`, `Numpad1`, etc.
    pub key: String,
}

impl Hotkey {
    pub(crate) fn new(modifiers: Modifier, key: &str) -> Self {
        Self {
            modifiers,
            key: key.to_string(),
        }
    }

    /// True when a key is assigned. An empty key disables the binding.
    pub fn is_bound(&self) -> bool {
        !self.key.trim().is_empty()
    }

    /// Human-readable binding, e.g. `Ctrl+2`, `Option+Shift+1`, `右Option+A`.
    pub fn label(&self) -> String {
        if !self.is_bound() {
            return String::new();
        }
        let mods = self.modifiers.label();
        let key = key_display(&self.key);
        if mods.is_empty() {
            key
        } else {
            format!("{mods}+{key}")
        }
    }
}

/// Human-readable rendering for a canonical key name.
pub fn key_display(key: &str) -> String {
    let mac = cfg!(target_os = "macos");
    match key {
        "Shift" => "Shift".into(),
        "ShiftLeft" => iris_i18n::t("LeftShift").into(),
        "ShiftRight" => iris_i18n::t("RightShift").into(),
        "ControlLeft" => iris_i18n::t("LeftCtrl").into(),
        "ControlRight" => iris_i18n::t("RightCtrl").into(),
        "AltLeft" => if mac {
            iris_i18n::t("LeftOption")
        } else {
            iris_i18n::t("LeftAlt")
        }
        .into(),
        "AltRight" => if mac {
            iris_i18n::t("RightOption")
        } else {
            iris_i18n::t("RightAlt")
        }
        .into(),
        "SuperLeft" => iris_i18n::t("LeftCmd").into(),
        "SuperRight" => iris_i18n::t("RightCmd").into(),
        "Escape" | "Esc" => "Esc".into(),
        "Space" => "Space".into(),
        "ArrowUp" => "↑".into(),
        "ArrowDown" => "↓".into(),
        "ArrowLeft" => "←".into(),
        "ArrowRight" => "→".into(),
        "Comma" => ",".into(),
        "Period" => ".".into(),
        "Slash" => "/".into(),
        "Backslash" => "\\".into(),
        "Semicolon" => ";".into(),
        "Quote" => "'".into(),
        "Backquote" => "`".into(),
        "Minus" => "-".into(),
        "Equal" | "Equals" => "=".into(),
        "BracketLeft" => "[".into(),
        "BracketRight" => "]".into(),
        _ => key.to_string(),
    }
}

/// Resolved bindings for the three tray actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeySettings {
    pub screenshot: Hotkey,
    pub pin_clipboard: Hotkey,
    pub restore_pin: Hotkey,
}

impl Default for HotkeySettings {
    fn default() -> Self {
        Self::for_current_platform()
    }
}

impl HotkeySettings {
    /// Defaults for the platform this binary was built for.
    pub fn for_current_platform() -> Self {
        #[cfg(windows)]
        {
            Self {
                screenshot: Hotkey::new(Modifier::NONE, "F1"),
                pin_clipboard: Hotkey::new(
                    Modifier {
                        control: true,
                        ..Modifier::NONE
                    },
                    "2",
                ),
                restore_pin: Hotkey::new(
                    Modifier {
                        control: true,
                        ..Modifier::NONE
                    },
                    "3",
                ),
            }
        }
        #[cfg(target_os = "macos")]
        {
            let alt_shift = Modifier {
                alt: true,
                shift: true,
                ..Modifier::NONE
            };
            Self {
                screenshot: Hotkey::new(alt_shift, "1"),
                pin_clipboard: Hotkey::new(alt_shift, "2"),
                restore_pin: Hotkey::new(alt_shift, "3"),
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            // Other targets have no native tray service, but keep a stable
            // default so the settings struct is usable everywhere.
            let alt_shift = Modifier {
                alt: true,
                shift: true,
                ..Modifier::NONE
            };
            Self {
                screenshot: Hotkey::new(alt_shift, "1"),
                pin_clipboard: Hotkey::new(alt_shift, "2"),
                restore_pin: Hotkey::new(alt_shift, "3"),
            }
        }
    }

    /// Defaults with `IRISPICK_HOTKEY_*` environment overrides applied.
    pub fn from_env() -> Self {
        let mut settings = Self::for_current_platform();
        settings.apply_env();
        settings
    }

    pub fn apply_env(&mut self) {
        for (key, value) in std::env::vars() {
            self.apply(&key, &value);
        }
    }

    /// Apply one `key=value` pair. Invalid combinations keep the previous
    /// binding and log a warning so a typo is visible instead of silently
    /// disabling the hotkey.
    pub fn apply(&mut self, key: &str, value: &str) {
        if !matches!(
            key,
            "IRISPICK_HOTKEY_SCREENSHOT" | "IRISPICK_HOTKEY_PIN" | "IRISPICK_HOTKEY_RESTORE"
        ) {
            return;
        }
        let binding = match parse_binding(value) {
            Ok(binding) => binding,
            Err(err) => {
                log::warn!("ignore {key}={value}: {err}");
                return;
            }
        };
        match key {
            "IRISPICK_HOTKEY_SCREENSHOT" => self.screenshot = binding,
            "IRISPICK_HOTKEY_PIN" => self.pin_clipboard = binding,
            "IRISPICK_HOTKEY_RESTORE" => self.restore_pin = binding,
            _ => {}
        }
    }

    /// Bindings as `(action, hotkey)` pairs for platform registration loops.
    pub fn entries(&self) -> [(HotkeyAction, &Hotkey); 3] {
        [
            (HotkeyAction::Screenshot, &self.screenshot),
            (HotkeyAction::PinClipboard, &self.pin_clipboard),
            (HotkeyAction::RestorePin, &self.restore_pin),
        ]
    }

    /// Reject duplicate bindings among the three actions. Empty bindings are
    /// allowed (disabled) and do not conflict.
    pub fn validate(&self) -> Result<(), String> {
        let entries = self.entries();
        for (i, (action, binding)) in entries.iter().enumerate() {
            if binding.key.trim().is_empty() {
                continue;
            }
            for (other_action, other) in entries.iter().skip(i + 1) {
                if other.key.trim().is_empty() {
                    continue;
                }
                if binding.label().eq_ignore_ascii_case(&other.label()) {
                    let binding_label = binding.label();
                    return Err(iris_i18n::tf(
                        "Hotkey conflict: {first} and {second} are both bound to {binding}",
                        &[
                            ("first", action_label(*action)),
                            ("second", action_label(*other_action)),
                            ("binding", &binding_label),
                        ],
                    ));
                }
            }
        }
        Ok(())
    }

    /// Keep intentionally cleared (empty) bindings, normalize them to no
    /// modifiers, and fall back to the platform default only for
    /// unrepresentable values.
    pub fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        self.screenshot = sanitize_binding(self.screenshot, defaults.screenshot);
        self.pin_clipboard = sanitize_binding(self.pin_clipboard, defaults.pin_clipboard);
        self.restore_pin = sanitize_binding(self.restore_pin, defaults.restore_pin);
        self
    }
}

pub(crate) fn sanitize_binding(binding: Hotkey, default: Hotkey) -> Hotkey {
    if binding.key.trim().is_empty() {
        return Hotkey {
            modifiers: Modifier::NONE,
            key: String::new(),
        };
    }
    parse_binding(&binding.label()).unwrap_or(default)
}

/// Overlay shortcuts accept the full physical keyboard key set plus
/// left/right modifier sides and standalone modifier keys.
pub(crate) fn parse_shortcut_binding(value: &str) -> Result<Hotkey, String> {
    let trimmed = value.trim();
    if let Some(key) = bare_modifier_key(trimmed) {
        return Ok(Hotkey::new(Modifier::NONE, key));
    }
    parse_binding_with(trimmed, true)
}

fn bare_modifier_key(token: &str) -> Option<&'static str> {
    let lower = token.to_ascii_lowercase();
    Some(match lower.as_str() {
        "shift" => "Shift",
        "shiftleft" | "leftshift" | "lshift" | "左shift" => "ShiftLeft",
        "shiftright" | "rightshift" | "rshift" | "右shift" => "ShiftRight",
        "control" => "Control",
        "controlleft" | "leftcontrol" | "ctrlleft" | "leftctrl" | "lctrl" | "左ctrl" => {
            "ControlLeft"
        }
        "controlright" | "rightcontrol" | "ctrlright" | "rightctrl" | "rctrl" | "右ctrl" => {
            "ControlRight"
        }
        "alt" | "option" => "Alt",
        "altleft" | "leftalt" | "optionleft" | "leftoption" | "左alt" | "左option" => "AltLeft",
        "altright" | "rightalt" | "optionright" | "rightoption" | "右alt" | "右option" => {
            "AltRight"
        }
        "super" | "meta" | "cmd" | "command" | "win" => "Super",
        "superleft" | "leftsuper" | "metaleft" | "leftmeta" | "cmdleft" | "leftcmd"
        | "commandleft" | "leftcommand" | "winleft" | "leftwin" | "左cmd" => "SuperLeft",
        "superright" | "rightsuper" | "metaright" | "rightmeta" | "cmdright" | "rightcmd"
        | "commandright" | "rightcommand" | "winright" | "rightwin" | "右cmd" => "SuperRight",
        _ => return None,
    })
}

pub(crate) fn sanitize_shortcut_binding(binding: Hotkey, default: Hotkey) -> Hotkey {
    if binding.key.trim().is_empty() {
        return Hotkey {
            modifiers: Modifier::NONE,
            key: String::new(),
        };
    }
    parse_shortcut_binding(&binding.label()).unwrap_or(default)
}

/// Human-readable action names for validation messages.
fn action_label(action: HotkeyAction) -> &'static str {
    match action {
        HotkeyAction::Screenshot => iris_i18n::t("Screenshot"),
        HotkeyAction::PinClipboard => iris_i18n::t("Pin Clipboard"),
        HotkeyAction::RestorePin => iris_i18n::t("Restore Last Pin"),
    }
}

/// Parse `Ctrl+2`, `Alt+Shift+1`, `F1`, etc. Modifier order is irrelevant and
/// names are case-insensitive.
pub fn parse_binding(value: &str) -> Result<Hotkey, String> {
    parse_binding_with(value, false)
}

fn parse_binding_with(value: &str, overlay_keys: bool) -> Result<Hotkey, String> {
    let mut modifiers = Modifier::NONE;
    let mut key = None;
    for part in value.split('+') {
        let part = part.trim();
        if part.is_empty() {
            return Err("empty modifier or key".into());
        }
        if overlay_keys && parse_side_modifier(part, &mut modifiers) {
            continue;
        }
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => modifiers.control = true,
            "alt" | "option" => modifiers.alt = true,
            "shift" => modifiers.shift = true,
            "cmd" | "command" | "meta" | "super" | "win" => modifiers.command = true,
            _ => {
                if key.is_some() {
                    return Err(format!("multiple keys in {value:?}"));
                }
                key = Some(normalize_key(part, overlay_keys)?);
            }
        }
    }
    let Some(key) = key else {
        return Err(format!("no key in {value:?}"));
    };
    Ok(Hotkey { modifiers, key })
}

fn parse_side_modifier(part: &str, modifiers: &mut Modifier) -> bool {
    let lower = part.to_ascii_lowercase();
    let (family, side) = match lower.as_str() {
        "左ctrl" | "leftctrl" | "ctrlleft" | "controlleft" | "lctrl" | "leftcontrol"
        | "lcontrol" => ("ctrl", ModifierSide::Left),
        "右ctrl" | "rightctrl" | "ctrlright" | "controlright" | "rctrl" | "rightcontrol"
        | "rcontrol" => ("ctrl", ModifierSide::Right),
        "左option" | "左alt" | "leftoption" | "leftalt" | "optionleft" | "altleft" | "lalt"
        | "loption" => ("alt", ModifierSide::Left),
        "右option" | "右alt" | "rightoption" | "rightalt" | "optionright" | "altright" | "ralt"
        | "roption" => ("alt", ModifierSide::Right),
        "左shift" | "leftshift" | "shiftleft" | "lshift" => ("shift", ModifierSide::Left),
        "右shift" | "rightshift" | "shiftright" | "rshift" => ("shift", ModifierSide::Right),
        "左cmd" | "leftcmd" | "cmdleft" | "commandleft" | "superleft" | "metaleft"
        | "leftcommand" | "leftsuper" | "leftmeta" | "windowsleft" | "leftwin" => {
            ("cmd", ModifierSide::Left)
        }
        "右cmd" | "rightcmd" | "cmdright" | "commandright" | "superright" | "metaright"
        | "rightcommand" | "rightsuper" | "rightmeta" | "windowsright" | "rightwin" => {
            ("cmd", ModifierSide::Right)
        }
        _ => return false,
    };
    match family {
        "ctrl" => {
            modifiers.control = true;
            modifiers.control_side = side;
        }
        "alt" => {
            modifiers.alt = true;
            modifiers.alt_side = side;
        }
        "shift" => {
            modifiers.shift = true;
            modifiers.shift_side = side;
        }
        "cmd" => {
            modifiers.command = true;
            modifiers.command_side = side;
        }
        _ => {}
    }
    true
}

fn normalize_key(part: &str, overlay_keys: bool) -> Result<String, String> {
    let upper = part.to_ascii_uppercase();
    let max_function = if overlay_keys { 35 } else { 12 };
    let function_key = upper
        .strip_prefix('F')
        .and_then(|digits| digits.parse::<u8>().ok())
        .is_some_and(|number| (1..=max_function).contains(&number));
    let plain_key = upper.len() == 1 && upper.as_bytes()[0].is_ascii_alphanumeric();
    if function_key || plain_key {
        return Ok(upper);
    }
    let function_like = upper
        .strip_prefix('F')
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|d| d.is_ascii_digit()));
    if function_like || !overlay_keys {
        return Err(format!("unsupported key {part:?}"));
    }
    let lower = part.to_ascii_lowercase();
    let alias = match lower.as_str() {
        "[" | "openbracket" | "bracketleft" => Some("["),
        "]" | "closebracket" | "bracketright" => Some("]"),
        "esc" | "escape" => Some("Esc"),
        "tab" => Some("Tab"),
        "space" | " " => Some("Space"),
        "enter" | "return" => Some("Enter"),
        "numpadenter" => Some("NumpadEnter"),
        "backspace" => Some("Backspace"),
        "delete" | "del" => Some("Delete"),
        "insert" | "ins" => Some("Insert"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "pageup" | "pgup" => Some("PageUp"),
        "pagedown" | "pgdn" => Some("PageDown"),
        "arrowup" | "up" | "↑" => Some("ArrowUp"),
        "arrowdown" | "down" | "↓" => Some("ArrowDown"),
        "arrowleft" | "left" | "←" => Some("ArrowLeft"),
        "arrowright" | "right" | "→" => Some("ArrowRight"),
        "comma" | "," => Some("Comma"),
        "period" | "." => Some("Period"),
        "slash" | "/" => Some("Slash"),
        "backslash" | "\\" => Some("Backslash"),
        "semicolon" | ";" => Some("Semicolon"),
        "quote" | "'" => Some("Quote"),
        "backquote" | "`" => Some("Backquote"),
        "minus" | "-" => Some("Minus"),
        "equal" | "equals" | "=" => Some("Equal"),
        "intlbackslash" => Some("IntlBackslash"),
        "capslock" => Some("CapsLock"),
        "numlock" => Some("NumLock"),
        "scrolllock" => Some("ScrollLock"),
        "printscreen" => Some("PrintScreen"),
        "pause" => Some("Pause"),
        "contextmenu" | "menu" => Some("ContextMenu"),
        _ => None,
    };
    if let Some(canonical) = alias {
        return Ok(canonical.into());
    }
    if part
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Ok(part.to_string());
    }
    Err(format!("unsupported key {part:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_defaults_are_distinct() {
        let keys = HotkeySettings::for_current_platform();
        #[cfg(windows)]
        {
            assert_eq!(keys.screenshot.label(), "F1");
            assert_eq!(keys.pin_clipboard.label(), "Ctrl+2");
            assert_eq!(keys.restore_pin.label(), "Ctrl+3");
        }
        #[cfg(target_os = "macos")]
        {
            assert_eq!(keys.screenshot.key, "1");
            assert_eq!(keys.screenshot.label(), "Option+Shift+1");
            assert_eq!(keys.pin_clipboard.label(), "Option+Shift+2");
            assert_eq!(keys.restore_pin.label(), "Option+Shift+3");
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            assert_eq!(keys.screenshot.key, "1");
            assert_eq!(keys.screenshot.label(), "Alt+Shift+1");
            assert_eq!(keys.pin_clipboard.label(), "Alt+Shift+2");
            assert_eq!(keys.restore_pin.label(), "Alt+Shift+3");
        }
    }

    #[test]
    fn parses_bindings_and_rejects_bad_values() {
        let hotkey = parse_binding("shift+option+2").unwrap();
        assert_eq!(hotkey.key, "2");
        assert!(hotkey.modifiers.alt && hotkey.modifiers.shift);
        #[cfg(target_os = "macos")]
        assert_eq!(hotkey.label(), "Option+Shift+2");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(hotkey.label(), "Alt+Shift+2");
        assert!(parse_binding("F1").is_ok());
        assert!(parse_binding("F12").is_ok());
        assert!(parse_binding("Ctrl").is_err());
        assert!(parse_binding("A+B").is_err());
        assert!(parse_binding("F13").is_err());
        assert!(parse_binding("Shift").is_err());
        assert!(parse_shortcut_binding("Shift").is_ok());
        assert_eq!(
            parse_shortcut_binding("Shift+Tab").unwrap().label(),
            "Shift+Tab"
        );
        assert_eq!(parse_shortcut_binding("]").unwrap().label(), "]");
        assert_eq!(parse_shortcut_binding("Escape").unwrap().label(), "Esc");
        assert_eq!(parse_shortcut_binding("F35").unwrap().key, "F35");
        assert!(parse_shortcut_binding("F36").is_err());
        assert_eq!(
            parse_shortcut_binding("NumpadEnter").unwrap().key,
            "NumpadEnter"
        );
        assert_eq!(parse_shortcut_binding("Delete").unwrap().label(), "Delete");
        assert_eq!(parse_shortcut_binding("ArrowUp").unwrap().label(), "↑");
        assert_eq!(parse_shortcut_binding("=").unwrap().label(), "=");
    }

    #[test]
    fn parses_and_displays_side_specific_modifiers() {
        let left_ctrl = parse_shortcut_binding("ControlLeft").unwrap();
        assert!(left_ctrl.modifiers.is_none());
        assert_eq!(left_ctrl.key, "ControlLeft");
        assert_eq!(left_ctrl.label(), "LeftCtrl");

        let right_shift_tab = parse_shortcut_binding("右Shift+Tab").unwrap();
        assert_eq!(right_shift_tab.key, "Tab");
        assert!(right_shift_tab.modifiers.shift);
        assert_eq!(right_shift_tab.modifiers.shift_side, ModifierSide::Right);
        assert_eq!(right_shift_tab.label(), "RightShift+Tab");

        let right_option = parse_shortcut_binding("RightOption+A").unwrap();
        assert_eq!(right_option.key, "A");
        assert!(right_option.modifiers.alt);
        assert_eq!(right_option.modifiers.alt_side, ModifierSide::Right);
        #[cfg(target_os = "macos")]
        assert_eq!(right_option.label(), "RightOption+A");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(right_option.label(), "RightAlt+A");

        let left_super = parse_shortcut_binding("左Cmd+S").unwrap();
        assert!(left_super.modifiers.command);
        assert_eq!(left_super.modifiers.command_side, ModifierSide::Left);
        assert_eq!(left_super.label(), "LeftCmd+S");
    }

    #[test]
    fn env_overrides_are_scoped_and_validated() {
        let mut keys = HotkeySettings::for_current_platform();
        keys.apply("IRISPICK_HOTKEY_PIN", "Command+Shift+P");
        keys.apply("IRISPICK_HOTKEY_RESTORE", "nonsense");
        assert_eq!(keys.pin_clipboard.label(), "Cmd+Shift+P");
        assert_ne!(keys.restore_pin.key, "P");
        keys.apply("UNRELATED", "F1");
    }
    #[test]
    fn validate_rejects_duplicate_bindings_and_allows_unbound() {
        let mut keys = HotkeySettings::for_current_platform();
        assert!(keys.validate().is_ok());
        let dup = keys.screenshot.clone();
        keys.pin_clipboard = dup;
        assert!(keys.validate().unwrap_err().contains("Hotkey conflict"));
        keys.pin_clipboard = Hotkey {
            modifiers: Modifier::NONE,
            key: String::new(),
        };
        assert!(keys.validate().is_ok());
    }

    #[test]
    fn sanitized_replaces_unrepresentable_binding() {
        let mut keys = HotkeySettings::for_current_platform();
        keys.screenshot = Hotkey {
            modifiers: Modifier::NONE,
            key: "F13".into(),
        };
        let clean = keys.sanitized();
        assert_eq!(clean.screenshot, HotkeySettings::default().screenshot);
    }

    #[test]
    fn sanitized_preserves_cleared_binding() {
        let mut keys = HotkeySettings::for_current_platform();
        keys.restore_pin = Hotkey {
            modifiers: Modifier {
                alt: true,
                ..Modifier::NONE
            },
            key: String::new(),
        };
        let clean = keys.sanitized();
        assert_eq!(
            clean.restore_pin,
            Hotkey {
                modifiers: Modifier::NONE,
                key: String::new(),
            }
        );
        assert!(clean.validate().is_ok());
    }
}
