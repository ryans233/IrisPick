//! Small geometry helpers for axis-aligned detector boxes.

use crate::types::{Point, Quad};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RectF {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl RectF {
    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }

    pub fn clamped(&self, width: u32, height: u32) -> Self {
        Self {
            x0: self.x0.clamp(0.0, width as f32),
            y0: self.y0.clamp(0.0, height as f32),
            x1: self.x1.clamp(0.0, width as f32),
            y1: self.y1.clamp(0.0, height as f32),
        }
    }

    pub fn intersection(&self, other: &Self) -> Option<Self> {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        (x1 > x0 && y1 > y0).then_some(Self { x0, y0, x1, y1 })
    }

    pub fn iou(&self, other: &Self) -> f32 {
        let Some(inter) = self.intersection(other) else {
            return 0.0;
        };
        let union = self.area() + other.area() - inter.area();
        if union <= 0.0 {
            0.0
        } else {
            inter.area() / union
        }
    }

    /// Intersection over the smaller box. Useful for suppressing a clipped
    /// duplicate produced at a tile boundary.
    pub fn overlap_of_smaller(&self, other: &Self) -> f32 {
        let Some(inter) = self.intersection(other) else {
            return 0.0;
        };
        let smaller = self.area().min(other.area());
        if smaller <= 0.0 {
            0.0
        } else {
            inter.area() / smaller
        }
    }

    pub fn quad(&self) -> Quad {
        [
            Point {
                x: self.x0,
                y: self.y0,
            },
            Point {
                x: self.x1,
                y: self.y0,
            },
            Point {
                x: self.x1,
                y: self.y1,
            },
            Point {
                x: self.x0,
                y: self.y1,
            },
        ]
    }
}

/// Integer tile rectangle in original-image pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TileRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

const FULL_IMAGE_MAX_SIDE: u32 = 2_200;
const FULL_IMAGE_MAX_PIXELS: u64 = 2_500_000;
pub(crate) const TILE_SIZE: u32 = 960;
const TILE_STRIDE: u32 = TILE_SIZE - 96;

/// Choose detector tiles. Ordinary screenshot selections/1080p frames stay a
/// single tile (avoids overlap recomputation); large screenshots and long
/// captures are split into 960x960 tiles with a 96 px overlap.
pub(crate) fn tile_rects(width: u32, height: u32) -> Vec<TileRect> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let pixels = u64::from(width) * u64::from(height);
    if width.max(height) <= FULL_IMAGE_MAX_SIDE && pixels <= FULL_IMAGE_MAX_PIXELS {
        return vec![TileRect {
            x: 0,
            y: 0,
            width,
            height,
        }];
    }

    fn starts(dim: u32) -> Vec<u32> {
        if dim <= TILE_SIZE {
            return vec![0];
        }
        let mut result = vec![0];
        let mut next = TILE_STRIDE;
        while next + TILE_SIZE < dim {
            result.push(next);
            next += TILE_STRIDE;
        }
        let last = dim - TILE_SIZE;
        if *result.last().unwrap() != last {
            result.push(last);
        }
        result
    }

    let xs = starts(width);
    let ys = starts(height);
    let mut tiles = Vec::with_capacity(xs.len() * ys.len());
    for y in ys {
        for &x in &xs {
            tiles.push(TileRect {
                x,
                y,
                width: TILE_SIZE.min(width - x),
                height: TILE_SIZE.min(height - y),
            });
        }
    }
    tiles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_screenshots_are_one_tile() {
        assert_eq!(
            tile_rects(1200, 700),
            vec![TileRect {
                x: 0,
                y: 0,
                width: 1200,
                height: 700
            }]
        );
        assert_eq!(
            tile_rects(1920, 1080),
            vec![TileRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080
            }]
        );
    }

    #[test]
    fn tiles_cover_edges_with_overlap() {
        let tiles = tile_rects(3840, 2160);
        assert!(tiles.len() > 1);
        let mut covered = false;
        for tile in &tiles {
            assert!(tile.x + tile.width <= 3840);
            assert!(tile.y + tile.height <= 2160);
            if tile.x + tile.width == 3840 && tile.y + tile.height == 2160 {
                covered = true;
            }
        }
        assert!(covered);
        assert!(tiles.iter().any(|t| t.x != 0));
        assert!(tiles.iter().any(|t| t.y != 0));
    }
}
