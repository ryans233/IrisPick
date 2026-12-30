//! Locating the installed PP-OCRv6 small assets.
//!
//! A model directory contains `det.onnx`, `rec.onnx` and `dict.txt` (the
//! pinned manifest in `models.lock.json` describes their sources/hashes).

use std::path::{Path, PathBuf};

use crate::error::{OcrError, Result};

pub const MODEL_ID: &str = "ppocrv6-small";
pub const MODEL_DIR_ENV: &str = "IRISPICK_OCR_MODEL_DIR";

#[derive(Clone, Debug)]
pub struct ModelPaths {
    pub dir: PathBuf,
    pub det: PathBuf,
    pub rec: PathBuf,
    pub dict: PathBuf,
}

pub fn model_paths(dir: &Path) -> Result<ModelPaths> {
    let det = dir.join("det.onnx");
    let rec = dir.join("rec.onnx");
    let dict = dir.join("dict.txt");
    for (role, path) in [
        ("detector", &det),
        ("recognizer", &rec),
        ("dictionary", &dict),
    ] {
        if !path.is_file() {
            return Err(OcrError::ModelUnavailable(iris_i18n::tf(
                "OCR {role} is missing at {path}. Run `python scripts/fetch-ocr-models.py` or set {env}.",
                &[
                    ("role", role),
                    ("path", &path.display().to_string()),
                    ("env", MODEL_DIR_ENV),
                ],
            )));
        }
    }
    Ok(ModelPaths {
        dir: dir.to_path_buf(),
        det,
        rec,
        dict,
    })
}

fn is_model_dir(path: &Path) -> bool {
    path.join("det.onnx").is_file()
        && path.join("rec.onnx").is_file()
        && path.join("dict.txt").is_file()
}

fn push_unique(candidates: &mut Vec<PathBuf>, path: PathBuf) {
    if !candidates.iter().any(|existing| existing == &path) {
        candidates.push(path);
    }
}

/// Find the model directory:
///
/// 1. an explicitly supplied path;
/// 2. `IRISPICK_OCR_MODEL_DIR`;
/// 3. packaged locations next to the executable / in a macOS `Resources` dir /
///    Linux FHS and XDG data dirs;
/// 4. the development cache `target/ocr-models/ppocrv6-small` in the current
///    directory or an ancestor.
pub fn discover_model_dir(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        let paths = model_paths(path)?;
        return Ok(paths.dir);
    }

    let mut candidates = Vec::new();
    if let Some(value) = std::env::var_os(MODEL_DIR_ENV)
        && !value.is_empty()
    {
        push_unique(&mut candidates, PathBuf::from(value));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        push_unique(&mut candidates, dir.join("ocr").join(MODEL_ID));
        push_unique(
            &mut candidates,
            dir.join("models").join("ocr").join(MODEL_ID),
        );
        push_unique(&mut candidates, dir.join("ocr-models").join(MODEL_ID));
        // macOS: Contents/MacOS/irispick -> Contents/Resources/ocr/...
        if let Some(contents) = dir.parent() {
            push_unique(
                &mut candidates,
                contents.join("Resources").join("ocr").join(MODEL_ID),
            );
            push_unique(
                &mut candidates,
                contents.join("Resources").join("ocr-models").join(MODEL_ID),
            );
            // Unix/Nix prefix layout: <prefix>/bin/irispick -> <prefix>/share/irispick/ocr/...
            #[cfg(all(unix, not(target_os = "macos")))]
            push_unique(
                &mut candidates,
                contents
                    .join("share")
                    .join("irispick")
                    .join("ocr")
                    .join(MODEL_ID),
            );
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            push_unique(
                &mut candidates,
                PathBuf::from(data_home)
                    .join("irispick")
                    .join("ocr")
                    .join(MODEL_ID),
            );
        } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            push_unique(
                &mut candidates,
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("irispick")
                    .join("ocr")
                    .join(MODEL_ID),
            );
        }
        push_unique(
            &mut candidates,
            PathBuf::from("/usr/local/share/irispick/ocr").join(MODEL_ID),
        );
        push_unique(
            &mut candidates,
            PathBuf::from("/usr/share/irispick/ocr").join(MODEL_ID),
        );
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(8) {
            push_unique(
                &mut candidates,
                ancestor.join("target").join("ocr-models").join(MODEL_ID),
            );
        }
    }

    if let Some(found) = candidates.iter().find(|candidate| is_model_dir(candidate)) {
        return Ok(found.clone());
    }

    let searched = candidates
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join("; ");
    Err(OcrError::ModelUnavailable(iris_i18n::tf(
        "OCR model directory not found. Run `python scripts/fetch-ocr-models.py` or set {env} (searched: {searched})",
        &[("env", MODEL_DIR_ENV), ("searched", &searched)],
    )))
}
