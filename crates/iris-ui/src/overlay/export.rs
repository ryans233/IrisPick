//! Crop readback, image encoding, clipboard and file export.

use super::*;
use iris_config::save::{AutoSaveTriggers, SaveAfter, SaveContext, cleanup_old, expand};
use iris_core::export::{SaveFormat, encode_image};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Which configured trigger fired an auto-save.
#[derive(Debug, Clone, Copy)]
pub(super) enum AutoSaveTrigger {
    Copy,
    Pin,
    Save,
    Ocr,
}

impl AutoSaveTrigger {
    fn enabled(self, triggers: &AutoSaveTriggers) -> bool {
        match self {
            Self::Copy => triggers.copy,
            Self::Pin => triggers.pin,
            Self::Save => triggers.save,
            Self::Ocr => triggers.ocr,
        }
    }
}

fn format_label(format: SaveFormat) -> &'static str {
    match format {
        SaveFormat::Png => "PNG",
        SaveFormat::Jpeg => "JPG",
        SaveFormat::Webp => "WebP",
        SaveFormat::Bmp => "BMP",
        SaveFormat::Gif => "GIF",
    }
}

/// The save dialog can temporarily override the configured format; its chosen
/// file extension decides which encoder runs for this one file.
fn format_from_path(path: &Path, fallback: SaveFormat) -> SaveFormat {
    path.extension()
        .and_then(|ext| ext.to_str())
        .and_then(SaveFormat::parse)
        .unwrap_or(fallback)
}

impl OverlaySession {
    /// Crop of the live selection with pending annotation edits applied,
    /// together with the crop's rectangle in global physical screen
    /// coordinates (the overlay's monitor origin added), so a pin can land
    /// exactly where the pixels were captured.
    pub fn take_pin_crop(&mut self) -> Result<(Crop, RectI), String> {
        let crop = self.build_crop()?;
        let rect = self.export_rect();
        let screen = RectI::new(
            self.monitor_bounds.x + rect.x,
            self.monitor_bounds.y + rect.y,
            rect.w,
            rect.h,
        );
        self.auto_save(AutoSaveTrigger::Pin, &crop);
        Ok((crop, screen))
    }

    fn export_rect(&self) -> RectI {
        match self.selection {
            Some(rect) => rect.to_rect_i(),
            None => {
                let (w, h) = self.renderer.frame_size();
                RectI::new(0, 0, w as i32, h as i32)
            }
        }
    }

    /// Values exposed to save templates. The detected element supplies the
    /// same `%title%` / `%process%` shown in the magnifier readout.
    fn save_context(&self) -> SaveContext {
        let (title, process) = self
            .element_result
            .as_ref()
            .map(|result| (result.element.title.clone(), result.element.process.clone()))
            .unwrap_or_default();
        let rect = self.export_rect();
        SaveContext {
            title,
            process,
            width: rect.width_u32(),
            height: rect.height_u32(),
            now: SystemTime::now(),
            local_offset_secs: self.platform.window.local_utc_offset_secs(),
            pictures_dir: self.platform.window.pictures_dir(),
        }
    }

    fn encode_crop(
        &self,
        crop: &Crop,
        format: SaveFormat,
    ) -> Result<(Vec<u8>, &'static str), String> {
        let encoded = encode_image(
            format,
            self.save.quality,
            crop.width,
            crop.height,
            &crop.rgba,
        )?;
        Ok((encoded.bytes, encoded.extension))
    }

    /// Expand a template, honour the collision policy and write encoded bytes.
    fn write_template_image(
        &self,
        template: &str,
        bytes: &[u8],
        extension: &str,
    ) -> Result<PathBuf, String> {
        let ctx = self.save_context();
        iris_config::save::write_image(template, &ctx, self.save.on_conflict, bytes, extension)
    }

    /// Write to an explicitly chosen path (file dialog / e2e override). The
    /// dialog already resolves the name, so overwrite semantics apply here.
    fn write_bytes(&self, path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
        std::fs::write(path, bytes).map_err(|e| format!("write image {}: {e}", path.display()))?;
        Ok(path.to_path_buf())
    }

    /// Optional post-save clipboard actions. A failure must not undo a
    /// successful write, so these are logged instead of propagated.
    fn after_save(&self, path: &Path) {
        match self.save.after {
            SaveAfter::CopyFile => {
                if let Err(err) = self.platform.clipboard.copy_file(path) {
                    log::warn!("copy saved file: {err}");
                }
            }
            SaveAfter::CopyPath => {
                if let Err(err) = self.platform.clipboard.copy_text(&path.to_string_lossy()) {
                    log::warn!("copy saved path: {err}");
                }
            }
            SaveAfter::None => {}
        }
    }

    /// One backup per screenshot flow, even if several triggers fire. Auto
    /// save always uses the configured format, not a dialog-only override.
    pub(super) fn auto_save(&mut self, trigger: AutoSaveTrigger, crop: &Crop) {
        let settings = self.save.clone();
        if !settings.auto_save || self.auto_saved || !trigger.enabled(&settings.auto_triggers) {
            return;
        }
        let result = self
            .encode_crop(crop, settings.format)
            .and_then(|(bytes, extension)| {
                self.write_template_image(&settings.auto_path, &bytes, extension)
                    .map(|path| (path, extension))
            });
        match result {
            Ok((path, extension)) => {
                self.auto_saved = true;
                log::info!("auto-saved {:?} screenshot to {}", trigger, path.display());
                if let Some(days) = settings.auto_cleanup_days
                    && let Some(dir) = path.parent()
                {
                    match cleanup_old(dir, days, extension, SystemTime::now()) {
                        Ok(removed) if removed > 0 => {
                            log::info!("auto-save cleanup removed {removed} old file(s)")
                        }
                        Err(err) => log::warn!("auto-save cleanup: {err}"),
                        _ => {}
                    }
                }
            }
            Err(err) => log::error!("auto save: {err}"),
        }
    }

    /// SDR preview for the first-paint cover. Fast BGRA frames already carry
    /// pixels; HDR shared frames read back a downscaled tone-mapped composite
    /// so the pre-show cover never pays a full-frame GPU readback. Platforms
    /// without a native first-paint cover skip the readback entirely.
    pub(super) fn snapshot_preview(&self, frame: &CapturedFrame) -> Option<Crop> {
        if !self.platform.window.paints_overlay_snapshot() || !frame.format.is_hdr() {
            return None;
        }
        const COVER_PREVIEW_MAX_DIM: u32 = 1024;
        let (width, height, rgba) = self.renderer.read_preview(COVER_PREVIEW_MAX_DIM).ok()?;
        Some(Crop {
            width,
            height,
            rgba,
        })
    }

    fn build_crop(&mut self) -> Result<Crop, String> {
        if self.editing_effect.take().is_some() || self.style_dirty {
            self.style_dirty = false;
            self.rebuild_canvas();
        }
        // D3D11 keeps the op list in `rebuild` and applies it during present;
        // render once so a copy/save immediately after an edit sees it.
        if let Err(err) = self.renderer.render(self.selection) {
            log::warn!("copy: render before readback failed: {err}");
        }
        let rect = self.export_rect();
        let rgba = self.renderer.read_crop(rect)?;
        Ok(Crop {
            width: rect.width_u32(),
            height: rect.height_u32(),
            rgba,
        })
    }

    pub(super) fn copy_to_clipboard(&mut self) -> Result<(), String> {
        self.commit_text_editor();
        let started = Instant::now();
        let crop = self.build_crop()?;
        let t_read = started.elapsed();
        let png = encode_sdr_png(crop.width, crop.height, &crop.rgba)?;
        let t_encode = started.elapsed();
        let owner = self.platform.window.native_handle(&self.window);
        self.platform
            .clipboard
            .copy_image(owner, crop.width, crop.height, &crop.rgba, &png)?;
        self.auto_save(AutoSaveTrigger::Copy, &crop);
        log::info!(
            "copied {}x{} ({} bytes) in {} ms (read {} ms, encode {} ms)",
            crop.width,
            crop.height,
            png.len(),
            started.elapsed().as_millis(),
            t_read.as_millis(),
            (t_encode - t_read).as_millis()
        );
        Ok(())
    }

    /// Manual save: the dialog offers all formats and can temporarily override
    /// the configured one via the selected file type / extension.
    /// `Ok(false)` when the dialog was cancelled.
    pub(super) fn save_image(&mut self) -> Result<bool, String> {
        self.commit_text_editor();
        let started = Instant::now();
        let crop = self.build_crop()?;
        let t_read = started.elapsed();

        let path = match std::env::var_os("IRISPICK_SAVE_PATH") {
            Some(path) => PathBuf::from(path),
            None => {
                let name = expand(&self.save.manual_template, &self.save_context())?;
                let mut dialog = rfd::FileDialog::new().set_file_name(name);
                // Configured format first so its extension is the default.
                for format in std::iter::once(self.save.format).chain(
                    SaveFormat::ALL
                        .into_iter()
                        .filter(|format| *format != self.save.format),
                ) {
                    dialog = dialog.add_filter(format_label(format), &[format.extension()]);
                }
                if let Some(dir) = self
                    .platform
                    .window
                    .pictures_dir()
                    .or_else(iris_config::paths::pictures_dir)
                {
                    let _ = std::fs::create_dir_all(&dir);
                    dialog = dialog.set_directory(dir);
                }
                match dialog.set_parent(&*self.window).save_file() {
                    Some(path) => path,
                    None => return Ok(false),
                }
            }
        };

        let format = format_from_path(&path, self.save.format);
        let path = if path.extension().is_none() {
            path.with_extension(format.extension())
        } else {
            path
        };
        let (bytes, extension) = self.encode_crop(&crop, format)?;
        let t_encode = started.elapsed();
        let path = self.write_bytes(&path, &bytes)?;
        self.after_save(&path);
        self.auto_save(AutoSaveTrigger::Save, &crop);
        log::info!(
            "saved {} ({}, {} bytes) in {} ms (read {} ms, encode {} ms)",
            path.display(),
            extension,
            bytes.len(),
            started.elapsed().as_millis(),
            t_read.as_millis(),
            (t_encode - t_read).as_millis()
        );
        Ok(true)
    }

    /// Quick save: configured format and path, no dialog.
    pub(super) fn quick_save_image(&mut self) -> Result<PathBuf, String> {
        self.commit_text_editor();
        let started = Instant::now();
        let crop = self.build_crop()?;
        let template = self.save.quick_path.clone();
        let (bytes, extension) = self.encode_crop(&crop, self.save.format)?;
        let path = self.write_template_image(&template, &bytes, extension)?;
        self.after_save(&path);
        self.auto_save(AutoSaveTrigger::Save, &crop);
        log::info!(
            "quick-saved {} ({}, {} bytes) in {} ms",
            path.display(),
            extension,
            bytes.len(),
            started.elapsed().as_millis()
        );
        Ok(path)
    }
}
