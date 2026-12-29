//! Versioned JSON document for settings import/export.
//!
//! The settings panel edits the same structs used at runtime; this module only
//! serialises them and validates the envelope. Environment overrides stay a
//! startup-only layer and are intentionally not stored in the document.
use std::path::{Path, PathBuf};

use iris_core::color::ToneMapSettings;
use serde::{Deserialize, Serialize};

use crate::{HotkeySettings, RuntimeSettings};

pub const CURRENT_VERSION: u32 = 1;

/// Everything a settings page can edit, in one portable document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsDocument {
    pub version: u32,
    pub runtime: RuntimeSettings,
    pub hotkeys: HotkeySettings,
    /// HDR → SDR curve; the overlay tone panel edits the same values.
    pub tone: ToneMapSettings,
}

impl Default for SettingsDocument {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            runtime: RuntimeSettings::default(),
            hotkeys: HotkeySettings::default(),
            tone: ToneMapSettings::default(),
        }
    }
}

impl SettingsDocument {
    /// Clamp imported values to ranges the UI and shaders agree on.
    pub fn sanitized(mut self) -> Self {
        self.runtime.tool_defaults = self.runtime.tool_defaults.sanitized();
        self.runtime.shot_shortcuts = self.runtime.shot_shortcuts.clone().sanitized();
        self.hotkeys = self.hotkeys.clone().sanitized();
        self.tone = self.tone.sanitized();
        self
    }
}

/// Serialize the current settings as pretty JSON.
pub fn export_json(
    runtime: &RuntimeSettings,
    hotkeys: &HotkeySettings,
    tone: &ToneMapSettings,
) -> Result<String, String> {
    let doc = SettingsDocument {
        version: CURRENT_VERSION,
        runtime: runtime.clone(),
        hotkeys: hotkeys.clone(),
        tone: *tone,
    };
    serde_json::to_string_pretty(&doc)
        .map_err(|e| iris_i18n::tf("Export settings failed: {err}", &[("err", &e.to_string())]))
}

/// Parse and validate a settings document. Unsupported versions and malformed
/// JSON are rejected before any value reaches the running app.
pub fn import_json(json: &str) -> Result<SettingsDocument, String> {
    let doc: SettingsDocument = serde_json::from_str(json)
        .map_err(|e| iris_i18n::tf("Import settings failed: {err}", &[("err", &e.to_string())]))?;
    if doc.version != CURRENT_VERSION {
        return Err(iris_i18n::tf(
            "Unsupported settings version {version} (current {current})",
            &[
                ("version", &doc.version.to_string()),
                ("current", &CURRENT_VERSION.to_string()),
            ],
        ));
    }
    Ok(doc.sanitized())
}

/// Path to the portable settings file (`settings.json` under app data).
pub fn settings_path() -> Option<PathBuf> {
    iris_core::color::app_data_dir().map(|dir| dir.join("settings.json"))
}

/// Read the settings file if it exists. Malformed files are reported so the
/// settings page can show an error instead of silently ignoring them.
pub fn load_settings_file() -> Result<Option<SettingsDocument>, String> {
    let Some(path) = settings_path() else {
        return Ok(None);
    };
    load_at(&path)
}

fn load_at(path: &Path) -> Result<Option<SettingsDocument>, String> {
    let json = match std::fs::read_to_string(path) {
        Ok(json) => json,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(iris_i18n::tf(
                "Read settings file failed: {err}",
                &[("err", &e.to_string())],
            ));
        }
    };
    import_json(&json).map(Some)
}

/// Persist a preference changed outside the settings window. Start from the
/// stored document so startup environment overrides stay in memory. If the
/// existing document cannot be read or validated, leave it untouched.
pub fn update_runtime_preference(edit: impl FnOnce(&mut RuntimeSettings)) -> Result<(), String> {
    let path = settings_path()
        .ok_or_else(|| iris_i18n::t("Cannot resolve settings directory").to_string())?;
    update_runtime_preference_at(&path, edit)
}

fn update_runtime_preference_at(
    path: &Path,
    edit: impl FnOnce(&mut RuntimeSettings),
) -> Result<(), String> {
    let mut doc = load_at(path)?.unwrap_or_default();
    edit(&mut doc.runtime);
    save_at(path, &doc.runtime, &doc.hotkeys, &doc.tone)
}

/// Write the current settings to the portable settings file.
pub fn save_settings_file(
    runtime: &RuntimeSettings,
    hotkeys: &HotkeySettings,
    tone: &ToneMapSettings,
) -> Result<PathBuf, String> {
    let path = settings_path()
        .ok_or_else(|| iris_i18n::t("Cannot resolve settings directory").to_string())?;
    save_at(&path, runtime, hotkeys, tone)?;
    Ok(path)
}

fn save_at(
    path: &Path,
    runtime: &RuntimeSettings,
    hotkeys: &HotkeySettings,
    tone: &ToneMapSettings,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            iris_i18n::tf(
                "Create settings directory failed: {err}",
                &[("err", &e.to_string())],
            )
        })?;
    }
    let json = export_json(runtime, hotkeys, tone)?;
    std::fs::write(path, json).map_err(|e| {
        iris_i18n::tf(
            "Write settings file failed: {err}",
            &[("err", &e.to_string())],
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolDefaults;
    use crate::save::{ENV_AFTER, ENV_FORMAT};

    #[test]
    fn roundtrip_preserves_settings() {
        let mut runtime = RuntimeSettings {
            park_secs: 42,
            launch_at_login: true,
            shortcut_hints_close_asked: true,
            tool_defaults: ToolDefaults {
                stroke_px: 7.0,
                ..ToolDefaults::default()
            },
            ..RuntimeSettings::default()
        };
        runtime.apply(ENV_FORMAT, "webp");
        runtime.apply(ENV_AFTER, "path");
        runtime.apply("IRISPICK_SHOT_RECT", "R");
        let tone = ToneMapSettings {
            exposure: 1.25,
            ..ToneMapSettings::default()
        };
        let json = export_json(&runtime, &HotkeySettings::default(), &tone).unwrap();
        let imported = import_json(&json).unwrap();
        assert_eq!(imported.runtime, runtime);
        assert_eq!(imported.runtime.shot_shortcuts.rect.label(), "R");
        assert_eq!(imported.tone, tone);
        assert_eq!(imported.version, CURRENT_VERSION);
    }

    #[test]
    fn roundtrip_preserves_cleared_hotkey() {
        let hotkeys = HotkeySettings {
            restore_pin: crate::Hotkey {
                modifiers: crate::Modifier::NONE,
                key: String::new(),
            },
            ..HotkeySettings::default()
        };
        let json = export_json(
            &RuntimeSettings::default(),
            &hotkeys,
            &ToneMapSettings::default(),
        )
        .unwrap();
        let imported = import_json(&json).unwrap();
        assert_eq!(imported.hotkeys, hotkeys);
    }

    #[test]
    fn rejects_bad_version_and_json() {
        let json = r#"{"version":99}"#;
        assert!(import_json(json).is_err());
        assert!(import_json("not json").is_err());
    }

    #[test]
    fn preference_changes_preserve_other_disk_values_and_reject_unreadable_documents() {
        let path = std::env::temp_dir().join(format!("iris-prefs-{}.json", std::process::id()));
        let mut saved = SettingsDocument::default();
        saved.runtime.park_secs = 321;
        saved.hotkeys.pin_clipboard.key = "M".into();
        saved.tone.exposure = 1.25;
        save_at(&path, &saved.runtime, &saved.hotkeys, &saved.tone).unwrap();
        let decline = |runtime: &mut RuntimeSettings| runtime.linux_elements = false;
        update_runtime_preference_at(&path, decline).unwrap();
        saved.runtime.linux_elements = false;
        assert_eq!(load_at(&path).unwrap().unwrap(), saved);

        for invalid in [r#"{"version":99}"#, "malformed", ""] {
            std::fs::write(&path, invalid).unwrap();
            assert!(update_runtime_preference_at(&path, decline).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
        }
        std::fs::remove_file(&path).unwrap();
        update_runtime_preference_at(&path, decline).unwrap();
        assert!(!load_at(&path).unwrap().unwrap().runtime.linux_elements);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn missing_fields_use_defaults() {
        let doc = import_json(r#"{"version":1}"#).unwrap();
        assert_eq!(doc.runtime, RuntimeSettings::default());
        assert_eq!(doc.hotkeys, HotkeySettings::default());
    }
}
