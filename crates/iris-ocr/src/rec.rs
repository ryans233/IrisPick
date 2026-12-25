//! PP-OCRv6 small CTC text recognition.

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor;

use crate::dict::Dictionary;
use crate::error::{OcrError, Result};
use crate::geometry::RectF;
use crate::ort_env::environment;
use crate::types::{OcrChar, OcrLine, Point};

const REC_HEIGHT: u32 = 48;
const MIN_REC_WIDTH: u32 = 320;
const MAX_REC_WIDTH: u32 = 4096;
const DROP_SCORE: f32 = 0.5;

#[derive(Clone, Copy, Debug)]
struct PendingChar {
    ch: char,
    start_t: usize,
    end_t: usize,
    probability: f32,
}

pub(crate) struct Recognizer {
    session: Session,
    dict: Dictionary,
    drop_score: f32,
}

impl Recognizer {
    pub fn load(path: &Path, dict: Dictionary, threads: usize) -> Result<Self> {
        let expected_classes = dict.num_classes();
        if expected_classes != 18_710 {
            return Err(OcrError::ModelUnavailable(format!(
                "PP-OCRv6 small recognizer expects an 18,708-character dictionary (+ blank + space); got {expected_classes} classes"
            )));
        }
        let session = Session::builder(environment()?)?
            // See Detector::load: no CPU arena keeps dynamic-shape OCR memory
            // substantially lower at a small latency cost.
            .with_execution_providers([ort::ep::CPU::default()
                .with_arena_allocator(false)
                .build()])?
            .with_intra_threads(threads)?
            .with_inter_threads(1)?
            .commit_from_file(path)?;
        Ok(Self {
            session,
            dict,
            drop_score: DROP_SCORE,
        })
    }

    pub fn recognize_rect(
        &mut self,
        rgba: &[u8],
        image_w: u32,
        image_h: u32,
        rect: &RectF,
    ) -> Result<Option<OcrLine>> {
        let rect = rect.clamped(image_w, image_h);
        if rect.width() < 2.0 || rect.height() < 2.0 {
            return Ok(None);
        }
        let x0 = rect.x0.floor() as u32;
        let y0 = rect.y0.floor() as u32;
        let x1 = (rect.x1.ceil() as u32).min(image_w);
        let y1 = (rect.y1.ceil() as u32).min(image_h);
        if x1 <= x0 || y1 <= y0 {
            return Ok(None);
        }
        let crop_w = x1 - x0;
        let crop_h = y1 - y0;
        let crop = rgba_to_bgr_white(rgba, image_w, x0, y0, crop_w, crop_h);

        let target_w = ((REC_HEIGHT as f32 * crop_w as f32 / crop_h as f32).ceil() as u32)
            .clamp(MIN_REC_WIDTH, MAX_REC_WIDTH);
        let resized = resize_bgr_bilinear(&crop, crop_w, crop_h, target_w, REC_HEIGHT);
        let mut data = vec![0.0f32; 3 * REC_HEIGHT as usize * target_w as usize];
        let plane = REC_HEIGHT as usize * target_w as usize;
        for (i, pixel) in resized.as_chunks::<3>().0.iter().enumerate() {
            // PaddleOCR's RecResizeImg normalizes BGR to [-1, 1]. Padding in
            // the tensor stays at zero (neutral after normalization).
            data[i] = pixel[0] as f32 / 127.5 - 1.0;
            data[plane + i] = pixel[1] as f32 / 127.5 - 1.0;
            data[2 * plane + i] = pixel[2] as f32 / 127.5 - 1.0;
        }
        let tensor = Tensor::from_array((
            [1usize, 3usize, REC_HEIGHT as usize, target_w as usize],
            data,
        ))?;
        let (decoded, mean_probability, steps) = {
            let outputs = self.session.run(ort::inputs!["x" => tensor])?;
            let (_, probabilities) = outputs[0].try_extract_tensor::<f32>()?;
            let classes = self.dict.num_classes();
            if probabilities.len() % classes != 0 {
                return Err(OcrError::Inference(format!(
                    "recognizer output has {} values, not a multiple of {classes} classes",
                    probabilities.len()
                )));
            }
            let steps = probabilities.len() / classes;
            if steps == 0 {
                return Ok(None);
            }
            let (decoded, mean_probability) = decode_ctc(probabilities, steps, classes, &self.dict);
            (decoded, mean_probability, steps)
        };

        if decoded.is_empty() {
            return Ok(None);
        }
        if mean_probability < self.drop_score {
            return Ok(None);
        }

        let text: String = decoded.iter().map(|ch| ch.ch).collect();
        if text.trim().is_empty() {
            return Ok(None);
        }
        let width = rect.width().max(1.0);
        let height = rect.height().max(1.0);
        let steps = steps.max(1);
        let chars = decoded
            .iter()
            .map(|ch| {
                let start = rect.x0 + width * (ch.start_t as f32 / steps as f32);
                let end = rect.x0 + width * (ch.end_t as f32 / steps as f32);
                OcrChar {
                    ch: ch.ch,
                    quad: [
                        Point {
                            x: start,
                            y: rect.y0,
                        },
                        Point {
                            x: end.max(start + 0.01),
                            y: rect.y0,
                        },
                        Point {
                            x: end.max(start + 0.01),
                            y: rect.y0 + height,
                        },
                        Point {
                            x: start,
                            y: rect.y0 + height,
                        },
                    ],
                    confidence: ch.probability,
                }
            })
            .collect::<Vec<_>>();
        Ok(Some(OcrLine {
            text,
            quad: rect.quad(),
            confidence: mean_probability,
            chars,
        }))
    }
}

/// Argmax + collapse repeats + skip blank. `probabilities` is the model's
/// post-Softmax output laid out as `[steps, classes]`.
fn decode_ctc(
    probabilities: &[f32],
    steps: usize,
    classes: usize,
    dict: &Dictionary,
) -> (Vec<PendingChar>, f32) {
    let mut decoded = Vec::new();
    let mut current: Option<PendingChar> = None;
    let mut previous = 0usize;

    for t in 0..steps {
        let row = &probabilities[t * classes..(t + 1) * classes];
        let mut best_index = 0usize;
        let mut best_probability = f32::NEG_INFINITY;
        for (index, &probability) in row.iter().enumerate() {
            if probability > best_probability {
                best_probability = probability;
                best_index = index;
            }
        }
        if best_index != previous {
            if let Some(mut ch) = current.take() {
                ch.end_t = t;
                decoded.push(ch);
            }
            if best_index != 0
                && let Some(ch) = dict.lookup(best_index)
            {
                current = Some(PendingChar {
                    ch,
                    start_t: t,
                    end_t: t,
                    probability: best_probability.clamp(0.0, 1.0),
                });
            }
            previous = best_index;
        }
    }
    if let Some(mut ch) = current.take() {
        ch.end_t = steps;
        decoded.push(ch);
    }
    let mean_probability = if decoded.is_empty() {
        0.0
    } else {
        decoded.iter().map(|ch| ch.probability).sum::<f32>() / decoded.len() as f32
    };
    (decoded, mean_probability)
}

/// Composite an RGBA rectangle over white and return tightly packed BGR.
fn rgba_to_bgr_white(
    rgba: &[u8],
    image_w: u32,
    x0: u32,
    y0: u32,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(width as usize * height as usize * 3);
    for y in y0..y0 + height {
        for x in x0..x0 + width {
            let p = (y as usize * image_w as usize + x as usize) * 4;
            let a = u32::from(rgba[p + 3]);
            let inv = 255 - a;
            let r = (u32::from(rgba[p]) * a + 255 * inv) / 255;
            let g = (u32::from(rgba[p + 1]) * a + 255 * inv) / 255;
            let b = (u32::from(rgba[p + 2]) * a + 255 * inv) / 255;
            out.push(b as u8);
            out.push(g as u8);
            out.push(r as u8);
        }
    }
    out
}

/// Bilinear resize of a packed BGR buffer. Coordinates use pixel centres
/// (`(dst + 0.5) * src/dst - 0.5`) and clamp at the borders.
fn resize_bgr_bilinear(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; dw as usize * dh as usize * 3];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return out;
    }
    for dy in 0..dh {
        let fy = ((dy as f32 + 0.5) * sh as f32 / dh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f32;
        for dx in 0..dw {
            let fx = ((dx as f32 + 0.5) * sw as f32 / dw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx - x0 as f32;
            let p00 = (y0 as usize * sw as usize + x0 as usize) * 3;
            let p10 = (y0 as usize * sw as usize + x1 as usize) * 3;
            let p01 = (y1 as usize * sw as usize + x0 as usize) * 3;
            let p11 = (y1 as usize * sw as usize + x1 as usize) * 3;
            let o = (dy as usize * dw as usize + dx as usize) * 3;
            for c in 0..3 {
                let top = src[p00 + c] as f32 * (1.0 - wx) + src[p10 + c] as f32 * wx;
                let bottom = src[p01 + c] as f32 * (1.0 - wx) + src[p11 + c] as f32 * wx;
                out[o + c] = (top * (1.0 - wy) + bottom * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_dict() -> Dictionary {
        // CTC classes: blank, 'a', 'b', ' '
        Dictionary::parse("a\nb\n").unwrap()
    }

    #[test]
    fn ctc_collapses_repeats_and_skips_blank() {
        let mut probs = vec![0.0f32; 6 * 4];
        // sequence: blank, a, a, blank, b, blank -> "ab"
        let sequence = [0usize, 1, 1, 0, 2, 0];
        for (t, class) in sequence.iter().enumerate() {
            probs[t * 4 + class] = 1.0;
        }
        let (chars, score) = decode_ctc(&probs, 6, 4, &tiny_dict());
        let text: String = chars.iter().map(|c| c.ch).collect();
        assert_eq!(text, "ab");
        assert!((score - 1.0).abs() < 1e-6);
        assert_eq!((chars[0].start_t, chars[0].end_t), (1, 3));
        assert_eq!((chars[1].start_t, chars[1].end_t), (4, 5));
    }

    #[test]
    fn bilinear_resize_preserves_solid_colour() {
        let src = vec![10u8, 20, 30, 10, 20, 30, 10, 20, 30, 10, 20, 30];
        let out = resize_bgr_bilinear(&src, 2, 2, 5, 3);
        assert_eq!(out.len(), 5 * 3 * 3);
        assert!(out.as_chunks::<3>().0.iter().all(|p| p == &[10, 20, 30]));
    }
}
