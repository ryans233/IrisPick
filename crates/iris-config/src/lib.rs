//! App-level configuration policy: runtime settings, global hotkey bindings,
//! tool defaults, save policy, versioned JSON import/export and platform paths.
//!
//! Thin crate over `iris-core`; `iris-core` must never depend on this crate.
//! Pure CPU only — no OS or GPU dependencies.

pub mod diagnostics;
pub mod hotkeys;
pub mod language;
pub mod paths;
pub mod save;
pub mod settings;
pub mod settings_file;
pub mod shot_shortcuts;
pub mod tool_defaults;

pub use diagnostics::{CapabilityItem, CapabilityState, SystemAction, SystemDiagnostics};
pub use hotkeys::{
    Hotkey, HotkeyAction, HotkeySettings, Modifier, ModifierSide, key_display, parse_binding,
};
pub use language::LanguageSetting;
pub use save::{AutoSaveTriggers, OnConflict, SaveAfter, SaveContext, SaveSettings};
pub use settings::RuntimeSettings;
pub use settings_file::{
    CURRENT_VERSION, SettingsDocument, export_json, import_json, load_settings_file,
    save_settings_file, settings_path,
};
pub use shot_shortcuts::{ShotShortcutId, ShotShortcuts};
pub use tool_defaults::ToolDefaults;
