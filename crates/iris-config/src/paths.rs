//! Platform paths used by the app and the UI.

use std::path::PathBuf;

/// User home directory.
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    home.map(PathBuf::from)
}

/// `IRISPICK_CONFIG_DIR`, or the platform app-data directory.
///
/// Resolution lives in `iris_core::color::app_data_dir` (single source of
/// truth: the tonemap persistence there cannot depend on this crate), and is
/// re-exposed here for callers that talk to paths only.
pub fn app_data_dir() -> Option<PathBuf> {
    iris_core::color::app_data_dir()
}

/// Default PNG directory: `Pictures/IrisPick`.
pub fn pictures_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join("Pictures").join("IrisPick"))
}
