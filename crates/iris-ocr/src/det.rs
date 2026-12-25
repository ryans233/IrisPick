//! PP-OCRv6 text detection: image tiles -> DB probability map -> line boxes.
//!
//! This is deliberately an axis-aligned connected-component variant of the
//! DB post-processing used by PaddleOCR. Screenshot UI text is almost always
//! horizontal; keeping boxes axis-aligned makes cropping and character boxes
//! simple and deterministic. Rotated-text support can be added behind this
//! module without changing the public result contract.

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor;

use crate::error::{OcrError, Result};
use crate::geometry::{RectF, TileRect, tile_rects};
use crate::ort_env::environment;

#[derive(Clone, Copy, Debug)]
pub(crate) struct DetBox {
    pub rect: RectF,
    pub score: f32,
    pub tile: TileRect,
    /// The box reaches its source tile's left/right edge within the merge
    /// tolerance. Text lines split by a tile seam are joined only when both
    /// sides of the seam qualify.
    pub reaches_left: bool,
    pub reaches_right: bool,
}

#[derive(Clone, Copy, Debug)]
struct DetConfig {
    threshold: f32,
    box_threshold: f32,
    unclip_ratio: f32,
    max_candidates: usize,
}

const DEFAULT_DET_CONFIG: DetConfig = DetConfig {
    threshold: 0.2,
    box_threshold: 0.45,
    unclip_ratio: 1.4,
    max_candidates: 3000,
};

pub(crate) struct Detector {
    session: Session,
    config: DetConfig,
}

impl Detector {
    pub fn load(path: &Path, threads: usize) -> Result<Self> {
        // Disable ONNX Runtime's CPU arena: with dynamic screenshot shapes it
        // kept ~380 MB peak working set; without it the peak is ~220 MB and
        // freed memory returns to the OS between requests.
        let session = Session::builder(environment()?)?
            .with_execution_providers([ort::ep::CPU::default()
                .with_arena_allocator(false)
                .build()])?
            .with_intra_threads(threads)?
            .with_inter_threads(1)?
            .commit_from_file(path)?;
        Ok(Self {
            session,
            config: DEFAULT_DET_CONFIG,
        })
    }

    pub fn detect(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<DetBox>> {
        let mut boxes = Vec::new();
        for tile in tile_rects(width, height) {
            if cancelled() {
                return Err(OcrError::Cancelled);
            }
            let padded_w = round_up_32(tile.width);
            let padded_h = round_up_32(tile.height);
            let data = build_det_tensor(rgba, width, height, tile, padded_w, padded_h);
            let tensor =
                Tensor::from_array(([1usize, 3usize, padded_h as usize, padded_w as usize], data))?;

            let tile_boxes = {
                let outputs = self.session.run(ort::inputs!["x" => tensor])?;
                let (shape, probabilities) = outputs[0].try_extract_tensor::<f32>()?;
                let output_len = probabilities.len();
                let expected = (padded_h as usize) * (padded_w as usize);
                if output_len != expected {
                    let dims: Vec<i64> = shape.iter().copied().collect();
                    return Err(OcrError::Inference(format!(
                        "detector output has {output_len} values for {padded_w}x{padded_h} input (shape {dims:?})"
                    )));
                }
                boxes_from_probabilities(probabilities, padded_w as usize, tile, &self.config)
            };
            boxes.extend(tile_boxes);
            if cancelled() {
                return Err(OcrError::Cancelled);
            }
        }
        boxes = merge_horizontal_fragments(boxes);
        ok_nms(&mut boxes);
        Ok(boxes)
    }
}

fn round_up_32(value: u32) -> u32 {
    value.div_ceil(32) * 32
}

/// Build a `[3, padded_h, padded_w]` tensor. The padding is raw black before
/// normalization, matching PaddleOCR's DetResizeForTest preprocessing.
fn build_det_tensor(
    rgba: &[u8],
    image_w: u32,
    image_h: u32,
    tile: TileRect,
    padded_w: u32,
    padded_h: u32,
) -> Vec<f32> {
    let mut data = vec![0.0f32; 3 * padded_w as usize * padded_h as usize];
    let plane = padded_w as usize * padded_h as usize;
    for y in 0..padded_h as usize {
        for x in 0..padded_w as usize {
            let (b, g, r) = if (x as u32) < tile.width && (y as u32) < tile.height {
                let sx = (tile.x as usize + x).min(image_w as usize - 1);
                let sy = (tile.y as usize + y).min(image_h as usize - 1);
                let p = (sy * image_w as usize + sx) * 4;
                let a = u32::from(rgba[p + 3]);
                let inv = 255 - a;
                let r = (u32::from(rgba[p]) * a + 255 * inv) / 255;
                let g = (u32::from(rgba[p + 1]) * a + 255 * inv) / 255;
                let b = (u32::from(rgba[p + 2]) * a + 255 * inv) / 255;
                (b as f32, g as f32, r as f32)
            } else {
                (0.0, 0.0, 0.0)
            };
            let idx = y * padded_w as usize + x;
            // The official PP-OCRv6 config decodes BGR and normalizes with
            // ImageNet mean/std. Keep that channel order.
            data[idx] = (b / 255.0 - 0.485) / 0.229;
            data[plane + idx] = (g / 255.0 - 0.456) / 0.224;
            data[2 * plane + idx] = (r / 255.0 - 0.406) / 0.225;
        }
    }
    data
}

/// Find connected components of the thresholded probability map. A component
/// is converted to its bounding rectangle, scored by mean probability, then
/// expanded with the standard DB `unclip` offset.
fn boxes_from_probabilities(
    probabilities: &[f32],
    stride: usize,
    tile: TileRect,
    config: &DetConfig,
) -> Vec<DetBox> {
    let width = tile.width as usize;
    let height = tile.height as usize;
    let mut visited = vec![false; width * height];
    let mut boxes = Vec::new();
    let mut queue = Vec::<usize>::new();

    for start_y in 0..height {
        for start_x in 0..width {
            let start = start_y * width + start_x;
            if visited[start] || probabilities[start_y * stride + start_x] <= config.threshold {
                continue;
            }

            visited[start] = true;
            queue.clear();
            queue.push(start);
            let mut cursor = 0;
            let (mut min_x, mut max_x) = (start_x, start_x);
            let (mut min_y, mut max_y) = (start_y, start_y);
            let mut count = 0usize;
            let mut sum = 0.0f32;

            while cursor < queue.len() {
                let index = queue[cursor];
                cursor += 1;
                let x = index % width;
                let y = index / width;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                count += 1;
                sum += probabilities[y * stride + x];

                let y_from = y.saturating_sub(1);
                let y_to = (y + 1).min(height - 1);
                let x_from = x.saturating_sub(1);
                let x_to = (x + 1).min(width - 1);
                for ny in y_from..=y_to {
                    for nx in x_from..=x_to {
                        let neighbor = ny * width + nx;
                        if visited[neighbor] || probabilities[ny * stride + nx] <= config.threshold
                        {
                            continue;
                        }
                        visited[neighbor] = true;
                        queue.push(neighbor);
                    }
                }
            }

            let box_w = max_x - min_x + 1;
            let box_h = max_y - min_y + 1;
            if count < 4 || box_w < 3 || box_h < 3 {
                continue;
            }
            let score = sum / count as f32;
            if score < config.box_threshold {
                continue;
            }
            if boxes.len() >= config.max_candidates {
                break;
            }

            let offset = (box_w as f32 * box_h as f32 * config.unclip_ratio)
                / (2.0 * (box_w as f32 + box_h as f32)).max(1.0);
            let rect = RectF::new(
                tile.x as f32 + min_x as f32 - offset,
                tile.y as f32 + min_y as f32 - offset,
                tile.x as f32 + max_x as f32 + 1.0 + offset,
                tile.y as f32 + max_y as f32 + 1.0 + offset,
            );
            let merge_tolerance = (box_h as f32 * 0.75).max(8.0);
            let reaches_left = rect.x0 <= tile.x as f32 + merge_tolerance;
            let reaches_right = rect.x1 >= (tile.x + tile.width) as f32 - merge_tolerance;
            boxes.push(DetBox {
                rect,
                score,
                tile,
                reaches_left,
                reaches_right,
            });
        }
        if boxes.len() >= config.max_candidates {
            break;
        }
    }
    boxes
}

/// Join horizontal fragments of a descenders/ascenders-free text line that
/// was split by a vertical tile seam. Only boxes that actually reach opposite
/// sides of their source tiles (and vertically overlap like one line) are
/// candidates, so two unrelated UI labels on either side of the seam are not
/// blindly merged.
fn merge_horizontal_fragments(mut boxes: Vec<DetBox>) -> Vec<DetBox> {
    boxes.sort_by(|a, b| {
        a.rect
            .x0
            .total_cmp(&b.rect.x0)
            .then_with(|| a.rect.y0.total_cmp(&b.rect.y0))
    });
    let mut merged: Vec<DetBox> = Vec::with_capacity(boxes.len());
    for candidate in boxes {
        let target = merged.iter_mut().rev().find(|left| {
            if !left.reaches_right || !candidate.reaches_left {
                return false;
            }
            let height = left.rect.height().min(candidate.rect.height()).max(1.0);
            let overlap_y =
                left.rect.y1.min(candidate.rect.y1) - left.rect.y0.max(candidate.rect.y0);
            let center_delta =
                ((left.rect.y0 + left.rect.y1) - (candidate.rect.y0 + candidate.rect.y1)).abs()
                    * 0.5;
            overlap_y >= 0.6 * height
                && center_delta <= 0.35 * height
                && candidate.rect.x1 > left.rect.x1 + 1.0
                && candidate.rect.x0 <= left.rect.x1 + 0.35 * height
        });
        if let Some(left) = target {
            let left_area = left.rect.area().max(1.0);
            let right_area = candidate.rect.area().max(1.0);
            left.score =
                (left.score * left_area + candidate.score * right_area) / (left_area + right_area);
            left.rect = RectF::new(
                left.rect.x0.min(candidate.rect.x0),
                left.rect.y0.min(candidate.rect.y0),
                left.rect.x1.max(candidate.rect.x1),
                left.rect.y1.max(candidate.rect.y1),
            );
            left.reaches_right = candidate.reaches_right;
            left.tile = candidate.tile;
        } else {
            merged.push(candidate);
        }
    }
    merged
}

/// Suppress duplicates from overlapping tiles and sort into top-to-bottom,
/// left-to-right reading order.
fn ok_nms(boxes: &mut Vec<DetBox>) {
    if log::log_enabled!(log::Level::Debug) {
        for b in boxes.iter() {
            log::debug!(
                "ocr det pre-nms [{:.0},{:.0} {:.0}x{:.0}] score={:.3} reach={}/{}",
                b.rect.x0,
                b.rect.y0,
                b.rect.width(),
                b.rect.height(),
                b.score,
                b.reaches_left as u8,
                b.reaches_right as u8
            );
        }
    }
    // A small boundary fragment often has a slightly higher mean probability
    // than the complete line it came from. Prefer the box with more area so a
    // suffix cannot evict the full detection; score only breaks area ties.
    boxes.sort_by(|a, b| {
        b.rect
            .area()
            .total_cmp(&a.rect.area())
            .then_with(|| b.score.total_cmp(&a.score))
    });
    let mut kept: Vec<DetBox> = Vec::with_capacity(boxes.len());
    for candidate in boxes.drain(..) {
        let duplicate = kept.iter().any(|existing| {
            candidate.rect.iou(&existing.rect) > 0.5
                || candidate.rect.overlap_of_smaller(&existing.rect) > 0.6
        });
        if !duplicate {
            kept.push(candidate);
        }
    }
    if log::log_enabled!(log::Level::Debug) {
        for b in kept.iter() {
            log::debug!(
                "ocr det kept [{:.0},{:.0} {:.0}x{:.0}] score={:.3}",
                b.rect.x0,
                b.rect.y0,
                b.rect.width(),
                b.rect.height(),
                b.score
            );
        }
    }
    kept.sort_by(|a, b| {
        a.rect
            .y0
            .total_cmp(&b.rect.y0)
            .then_with(|| a.rect.x0.total_cmp(&b.rect.x0))
    });
    *boxes = kept;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_up_matches_model_padding() {
        assert_eq!(round_up_32(32), 32);
        assert_eq!(round_up_32(33), 64);
        assert_eq!(round_up_32(1200), 1216);
    }

    #[test]
    fn nms_removes_duplicate_boxes() {
        let make = |x0: f32, y0: f32, x1: f32, y1: f32, score: f32| DetBox {
            rect: RectF::new(x0, y0, x1, y1),
            score,
            tile: TileRect {
                x: 0,
                y: 0,
                width: 960,
                height: 960,
            },
            reaches_left: false,
            reaches_right: false,
        };
        let mut boxes = vec![
            make(10.0, 10.0, 100.0, 30.0, 0.9),
            make(11.0, 10.5, 98.0, 29.0, 0.8),
            make(10.0, 40.0, 100.0, 60.0, 0.85),
        ];
        ok_nms(&mut boxes);
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[0].rect.y0, 10.0);
        assert_eq!(boxes[1].rect.y0, 40.0);
    }

    #[test]
    fn horizontal_fragments_from_a_tile_seam_are_joined() {
        let left_tile = TileRect {
            x: 0,
            y: 0,
            width: 960,
            height: 300,
        };
        let right_tile = TileRect {
            x: 864,
            y: 0,
            width: 960,
            height: 300,
        };
        let left = DetBox {
            rect: RectF::new(188.0, 10.0, 965.0, 56.0),
            score: 0.9,
            tile: left_tile,
            reaches_left: false,
            reaches_right: true,
        };
        let right = DetBox {
            rect: RectF::new(860.0, 9.0, 1126.0, 55.0),
            score: 0.8,
            tile: right_tile,
            reaches_left: true,
            reaches_right: false,
        };
        let merged = merge_horizontal_fragments(vec![right, left]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].rect.x0, 188.0);
        assert_eq!(merged[0].rect.x1, 1126.0);
        assert!(merged[0].score > 0.8 && merged[0].score < 0.9);
    }
}
