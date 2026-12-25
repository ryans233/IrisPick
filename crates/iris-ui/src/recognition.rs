//! Recognition helpers shared by the overlay: QR(grid) scanning, background
//! tasks and the text-result popup used by both QR and OCR actions.

use std::sync::mpsc::{self, TryRecvError};

use egui::{Color32, FontId, RichText};
use iris_core::geometry::PointF;
use iris_platform::Clipboard;

/// A decoded QR code, with its centre expressed in crop pixel coordinates.
#[derive(Clone, Debug)]
pub struct QrCode {
    pub center: PointF,
    pub text: String,
}

/// Scan an sRGB RGBA8 crop for QR codes with `rqrr`.
///
/// Large crops are downscaled to bound the work, small ones upscaled so the
/// finder patterns remain detectable. Returned centres are mapped back to the
/// original crop coordinate space.
pub fn detect_qr_codes(rgba: &[u8], width: u32, height: u32) -> Vec<QrCode> {
    if width == 0 || height == 0 || rgba.len() < width as usize * height as usize * 4 {
        return Vec::new();
    }
    let longest = width.max(height) as f32;
    let scale = if longest > 1600.0 {
        1600.0 / longest
    } else if longest < 400.0 {
        (400.0 / longest).min(4.0)
    } else {
        1.0
    };
    let sw = (width as f32 * scale).round().max(1.0) as usize;
    let sh = (height as f32 * scale).round().max(1.0) as usize;

    let mut luma = Vec::with_capacity(sw * sh);
    for y in 0..sh {
        let sy = ((y as f32 / scale) as usize).min(height as usize - 1);
        for x in 0..sw {
            let sx = ((x as f32 / scale) as usize).min(width as usize - 1);
            let i = (sy * width as usize + sx) * 4;
            let v = rgba[i] as u32 * 299 + rgba[i + 1] as u32 * 587 + rgba[i + 2] as u32 * 114;
            luma.push((v / 1000) as u8);
        }
    }
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(sw, sh, |x, y| luma[y * sw + x]);
    let mut found = Vec::new();
    for grid in prepared.detect_grids() {
        let Ok((_, text)) = grid.decode() else {
            continue;
        };
        let cx = grid.bounds.iter().map(|p| p.x as f32).sum::<f32>() / 4.0;
        let cy = grid.bounds.iter().map(|p| p.y as f32).sum::<f32>() / 4.0;
        found.push(QrCode {
            center: PointF {
                x: cx / scale,
                y: cy / scale,
            },
            text,
        });
    }
    found
}

/// A one-shot background computation whose result is polled from the UI loop.
pub struct AsyncResult<T> {
    rx: Option<mpsc::Receiver<T>>,
}

impl<T> Default for AsyncResult<T> {
    fn default() -> Self {
        Self { rx: None }
    }
}

impl<T: Send + 'static> AsyncResult<T> {
    pub fn spawn(task: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(task());
        });
        Self { rx: Some(rx) }
    }

    /// Return the finished value once, or `None` while still running.
    pub fn take(&mut self) -> Option<T> {
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(value) => {
                self.rx = None;
                Some(value)
            }
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                None
            }
            Err(TryRecvError::Empty) => None,
        }
    }

    pub fn is_ongoing(&self) -> bool {
        self.rx.is_some()
    }

    pub fn clear(&mut self) {
        self.rx = None;
    }
}

/// State of the OCR / QR result window.
#[derive(Default)]
pub struct ResultPopup {
    pub open: bool,
    pub title: String,
    pub text: String,
    /// What "复制全部" copies (all QR codes when several were found).
    pub all_text: String,
    pub status: String,
    pub busy: bool,
    focus: bool,
}

impl ResultPopup {
    pub fn show(&mut self, title: impl Into<String>, text: String, all_text: String) {
        self.open = true;
        self.title = title.into();
        self.text = text;
        self.all_text = all_text;
        self.status.clear();
        self.busy = false;
        self.focus = true;
    }
}

/// Draw the result window. Returns its rectangle so the overlay can route
/// clicks over it to egui instead of starting a new selection.
pub fn result_popup(
    ctx: &egui::Context,
    popup: &mut ResultPopup,
    clipboard: &dyn Clipboard,
) -> Option<egui::Rect> {
    if !popup.open {
        return None;
    }
    let mut copy_selection: Option<String> = None;
    let mut copy_all = false;
    let mut close_clicked = false;
    let mut text_output: Option<egui::widgets::text_edit::TextEditOutput> = None;
    let screen = ctx.content_rect().size();

    let response = crate::overlay_window(&popup.title)
        .id(egui::Id::unique("iris-recognition-popup"))
        .open(&mut popup.open)
        .collapsible(false)
        .resizable(true)
        .default_pos(egui::pos2((screen.x - 460.0).max(16.0), 48.0))
        .default_size(egui::vec2(440.0, 300.0))
        .min_size(egui::vec2(280.0, 200.0))
        .show(ctx, |ui| {
            if popup.busy {
                ui.label(
                    RichText::new(iris_i18n::t("Recognizing…"))
                        .size(11.0)
                        .color(Color32::from_gray(160)),
                );
            } else {
                ui.label(
                    RichText::new(iris_i18n::t(
                        "Select text in the box to copy it, or copy everything at once.",
                    ))
                    .size(11.0)
                    .color(Color32::from_gray(150)),
                );
            }
            // Cap the text box height: a large selection can produce dozens of
            // lines, and an unbounded multiline TextEdit grows the window off
            // screen. The scroll area keeps everything reachable.
            egui::ScrollArea::vertical()
                .id_salt("iris-recognition-scroll")
                .max_height(280.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let output = egui::TextEdit::multiline(&mut popup.text)
                        .id_salt("iris-recognition-text")
                        .desired_width(f32::INFINITY)
                        .min_size(egui::vec2(400.0, 170.0))
                        .font(FontId::proportional(14.0))
                        .show(ui);
                    if popup.focus {
                        output.response.request_focus();
                        popup.focus = false;
                    }
                    text_output = Some(output);
                });
            ui.horizontal(|ui| {
                if ui
                    .button(iris_i18n::t("Copy selection"))
                    .on_hover_text(iris_i18n::t("Copy the selected text (Ctrl+C)"))
                    .clicked()
                {
                    copy_selection = text_output
                        .as_ref()
                        .and_then(|output| selected_text(&popup.text, output));
                }
                if ui
                    .button(iris_i18n::t("Copy all"))
                    .on_hover_text(iris_i18n::t("Copy all recognition results"))
                    .clicked()
                {
                    copy_all = true;
                }
                if ui.button(iris_i18n::t("Close")).clicked() {
                    close_clicked = true;
                }
            });
            if !popup.status.is_empty() {
                ui.label(
                    RichText::new(&popup.status)
                        .size(11.0)
                        .color(Color32::from_rgb(0x34, 0xC7, 0x59)),
                );
            }
        });
    if close_clicked {
        popup.open = false;
    }

    if let Some(text) = copy_selection {
        popup.status = match clipboard.copy_text(&text) {
            Ok(()) => iris_i18n::t("Copied selection.").into(),
            Err(err) => iris_i18n::tf("Copy failed: {err}", &[("err", &err)]),
        };
    }
    if copy_all {
        let text = if popup.all_text.is_empty() {
            popup.text.as_str()
        } else {
            popup.all_text.as_str()
        };
        popup.status = match clipboard.copy_text(text) {
            Ok(()) => iris_i18n::t("Copied all.").into(),
            Err(err) => iris_i18n::tf("Copy failed: {err}", &[("err", &err)]),
        };
    }
    response.map(|r| r.response.rect)
}

/// Extract the current TextEdit selection as a string. egui reports character
/// indices, so map them to UTF-8 byte offsets before slicing.
fn selected_text(text: &str, output: &egui::widgets::text_edit::TextEditOutput) -> Option<String> {
    let range = output.state.cursor.char_range()?;
    let first = range.primary.index.min(range.secondary.index).0;
    let last = range.primary.index.max(range.secondary.index).0;
    if first == last {
        return None;
    }
    let char_byte: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let start = *char_byte.get(first)?;
    let end = char_byte.get(last).copied().unwrap_or(text.len());
    Some(text[start..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn async_result_returns_value_once() {
        let mut task = AsyncResult::spawn(|| 42usize);
        for _ in 0..1000 {
            if task.take().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(task.take(), None);
        assert!(!task.is_ongoing());
    }

    #[test]
    fn empty_image_has_no_codes() {
        assert!(detect_qr_codes(&[], 0, 0).is_empty());
    }

    /// A real QR matrix (M ecc, 29 modules) rendered at 6 px/module with a
    /// 4-module quiet zone. Guards the whole RGBA→luma→rqrr→centre path.
    #[test]
    fn detects_qr_and_maps_centre_back_to_crop() {
        const QR: [&str; 29] = [
            "11111110010111010111101111111",
            "10000010000101110010001000001",
            "10111010111011011001001011101",
            "10111010100000111100101011101",
            "10111010101000001001101011101",
            "10000010101000011110101000001",
            "11111110101010101010101111111",
            "00000000100100100000000000000",
            "10111110011010011101001111100",
            "10110101101011101001101110001",
            "00011111001001111010110110000",
            "00100101001001011011110101010",
            "01111011000110110101000001100",
            "10111000101000001111011110001",
            "00101111001000010010101111100",
            "11001000101100111000110010010",
            "00100010110000011101000001100",
            "10111001010111101011111110101",
            "10010110011101111110100010100",
            "10111001110011011001100000010",
            "10010110001110100101111110111",
            "00000000101110000110100011111",
            "11111110010100010111101011100",
            "10000010110110100001100010010",
            "10111010111000011110111110100",
            "10111010110001101111110101111",
            "10111010100111011000011111110",
            "10000010010010110000101111010",
            "11111110110011011101011110100",
        ];
        const MODULE: usize = 6;
        const QUIET: usize = 4;
        let side = (QR.len() + QUIET * 2) * MODULE;
        let mut rgba = vec![255u8; side * side * 4];
        for (y, row) in QR.iter().enumerate() {
            for (x, bit) in row.chars().enumerate() {
                if bit != '1' {
                    continue;
                }
                for dy in 0..MODULE {
                    for dx in 0..MODULE {
                        let i =
                            (((y + QUIET) * MODULE + dy) * side + (x + QUIET) * MODULE + dx) * 4;
                        rgba[i] = 0;
                        rgba[i + 1] = 0;
                        rgba[i + 2] = 0;
                    }
                }
            }
        }

        let codes = detect_qr_codes(&rgba, side as u32, side as u32);
        assert_eq!(codes.len(), 1, "expected exactly one QR code");
        assert_eq!(codes[0].text, "https://example.com/irispick-qr-test");
        assert!((codes[0].center.x - side as f32 * 0.5).abs() < 12.0);
        assert!((codes[0].center.y - side as f32 * 0.5).abs() < 12.0);
    }
}
