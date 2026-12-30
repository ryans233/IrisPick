//! Shared manual-save helpers: format labels, filename retargeting and the
//! native save dialog.
//!
//! The native save dialog offers one combined image filter whose first
//! extension is the chosen format. This lets a typed supported extension
//! override the format without a dialog-owned filter switch whose selection
//! cannot be reported consistently across platforms.

use std::path::{Path, PathBuf};

use iris_core::export::SaveFormat;

pub(crate) fn format_menu_label(format: SaveFormat) -> &'static str {
    match format {
        SaveFormat::Png => iris_i18n::t("Save as PNG"),
        SaveFormat::Jpeg => iris_i18n::t("Save as JPG"),
        SaveFormat::Webp => iris_i18n::t("Save as WebP"),
        SaveFormat::Bmp => iris_i18n::t("Save as BMP"),
        SaveFormat::Gif => iris_i18n::t("Save as GIF"),
    }
}

/// Replace the extension of an expanded save name, appending one when the
/// template or user text has none.
pub(crate) fn with_format_extension(name: &str, format: SaveFormat) -> String {
    let path = Path::new(name);
    if path.extension().is_some() {
        path.with_extension(format.extension())
            .to_string_lossy()
            .into_owned()
    } else {
        format!("{name}.{}", format.extension())
    }
}

/// Build the native save dialog for one format. All supported extensions are
/// accepted; the chosen format's extension comes first so Windows/macOS use it
/// when the name has none.
pub(crate) fn dialog_for(name: &str, format: SaveFormat, dir: Option<PathBuf>) -> rfd::FileDialog {
    let mut extensions = Vec::with_capacity(SaveFormat::ALL.len());
    extensions.push(format.extension());
    extensions.extend(
        SaveFormat::ALL
            .into_iter()
            .filter(|other| *other != format)
            .map(SaveFormat::extension),
    );
    let dialog = rfd::FileDialog::new()
        .set_file_name(name)
        .add_filter(iris_i18n::t("Image files"), extensions.as_slice());
    match dir {
        Some(dir) => {
            let _ = std::fs::create_dir_all(&dir);
            dialog.set_directory(dir)
        }
        None => dialog,
    }
}

/// Resolve the format and extension after the dialog returns. A typed
/// supported extension overrides the chosen format; a missing one receives
/// the chosen format's extension.
pub(crate) fn resolve_path(path: PathBuf, fallback: SaveFormat) -> (PathBuf, SaveFormat) {
    let format = path
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(SaveFormat::parse)
        .unwrap_or(fallback);
    let path = if path.extension().is_none() {
        path.with_extension(format.extension())
    } else {
        path
    };
    (path, format)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_extensions_follow_live_changes() {
        assert_eq!(
            with_format_extension("IrisPick_2025.png", SaveFormat::Jpeg),
            "IrisPick_2025.jpg"
        );
        assert_eq!(
            with_format_extension("资料_项目", SaveFormat::Webp),
            "资料_项目.webp"
        );
        assert_eq!(
            with_format_extension("shot.PNG", SaveFormat::Bmp),
            "shot.bmp"
        );
    }

    #[test]
    fn returned_path_keeps_typed_extension_or_gets_fallback() {
        assert_eq!(
            resolve_path(PathBuf::from("/tmp/shot.webp"), SaveFormat::Png),
            (PathBuf::from("/tmp/shot.webp"), SaveFormat::Webp)
        );
        assert_eq!(
            resolve_path(PathBuf::from("/tmp/shot"), SaveFormat::Jpeg),
            (PathBuf::from("/tmp/shot.jpg"), SaveFormat::Jpeg)
        );
        assert_eq!(
            resolve_path(PathBuf::from("/tmp/shot.unknown"), SaveFormat::Gif),
            (PathBuf::from("/tmp/shot.unknown"), SaveFormat::Gif)
        );
    }
}
