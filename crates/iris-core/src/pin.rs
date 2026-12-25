//! CPU-side image utilities for pinned (贴图) screenshots.
//!
//! Kept free of OS and GPU dependencies: platform backends decode clipboard
//! bytes here, the renderer only ever sees tightly packed RGBA8.

use image::ImageDecoder;

use crate::export::encode_sdr_png;

/// Border around a pinned image, in logical points. Kept here so the app's
/// initial window size and the UI's fit math use the same value.
pub const PIN_IMAGE_PADDING_PT: f32 = 1.0;

/// Total physical border (both sides) around a pinned image at `scale`.
/// Rounded to an even integer so each side is a whole physical pixel and a
/// 100% image stays pixel-aligned when the window is centred.
pub fn pin_image_padding_px(scale: f32) -> f32 {
    let side = (PIN_IMAGE_PADDING_PT * scale.max(0.0)).round().max(1.0);
    2.0 * side
}

#[derive(Clone, Debug)]
pub struct PinImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decode any of the clipboard image formats we support into RGBA8.
pub fn decode_image_bytes(bytes: &[u8]) -> Result<PinImage, String> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("detect image format: {e}"))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("decode image: {e}"))?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("decode image pixels: {e}"))?;
    // EXIF orientation is metadata, not a display instruction for the pin.
    image.apply_orientation(orientation);
    let image = image.to_rgba8();
    let (width, height) = image.dimensions();
    Ok(PinImage {
        width,
        height,
        rgba: image.into_raw(),
    })
}

pub fn encode_png(image: &PinImage) -> Result<Vec<u8>, String> {
    encode_sdr_png(image.width, image.height, &image.rgba)
}

fn valid_rgba(image: &PinImage) -> bool {
    image.width > 0
        && image.height > 0
        && image.rgba.len() >= image.width as usize * image.height as usize * 4
}

pub fn rotate_90(image: &PinImage, clockwise: bool) -> PinImage {
    if !valid_rgba(image) {
        return PinImage {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
    }
    let (w, h) = (image.width as usize, image.height as usize);
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let (dx, dy) = if clockwise {
                (h - 1 - y, x)
            } else {
                (y, w - 1 - x)
            };
            let dst = (dy * h + dx) * 4;
            rgba[dst..dst + 4].copy_from_slice(&image.rgba[src..src + 4]);
        }
    }
    PinImage {
        width: image.height,
        height: image.width,
        rgba,
    }
}

pub fn flip(image: &PinImage, horizontal: bool) -> PinImage {
    if !valid_rgba(image) {
        return PinImage {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
    }
    let (w, h) = (image.width as usize, image.height as usize);
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let sx = if horizontal { w - 1 - x } else { x };
            let sy = if horizontal { y } else { h - 1 - y };
            let dst = (sy * w + sx) * 4;
            rgba[dst..dst + 4].copy_from_slice(&image.rgba[src..src + 4]);
        }
    }
    PinImage {
        width: image.width,
        height: image.height,
        rgba,
    }
}

pub fn grayscale(image: &PinImage) -> PinImage {
    let mut out = image.clone();
    for pixel in out.rgba.as_chunks_mut::<4>().0 {
        let luma = (pixel[0] as f32 * 0.299 + pixel[1] as f32 * 0.587 + pixel[2] as f32 * 0.114)
            .round() as u8;
        pixel[0] = luma;
        pixel[1] = luma;
        pixel[2] = luma;
    }
    out
}

pub fn invert(image: &PinImage) -> PinImage {
    let mut out = image.clone();
    for pixel in out.rgba.as_chunks_mut::<4>().0 {
        pixel[0] = 255 - pixel[0];
        pixel[1] = 255 - pixel[1];
        pixel[2] = 255 - pixel[2];
    }
    out
}

pub fn brightness(image: &PinImage, delta_percent: i32) -> PinImage {
    let mut out = image.clone();
    let factor = 100i64 + i64::from(delta_percent);
    for pixel in out.rgba.as_chunks_mut::<4>().0 {
        for channel in &mut pixel[..3] {
            *channel = (i64::from(*channel) * factor / 100).clamp(0, 255) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_png_and_rotate_clockwise() {
        let encoded = encode_sdr_png(2, 1, &[1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
        let image = decode_image_bytes(&encoded).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);

        let rotated = rotate_90(&image, true);
        assert_eq!((rotated.width, rotated.height), (1, 2));
        assert_eq!(rotated.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn padding_is_an_even_physical_pixel_border() {
        assert_eq!(pin_image_padding_px(1.0), 2.0);
        assert_eq!(pin_image_padding_px(1.25), 2.0);
        assert_eq!(pin_image_padding_px(1.5), 4.0);
        assert_eq!(pin_image_padding_px(2.0), 4.0);
        for scale in [0.0, 1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            let pad = pin_image_padding_px(scale);
            assert!(pad >= 2.0 && pad % 2.0 == 0.0);
        }
    }

    #[test]
    fn transforms_handle_empty_images() {
        let empty = PinImage {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
        assert!(rotate_90(&empty, false).rgba.is_empty());
        assert!(flip(&empty, true).rgba.is_empty());
        assert!(grayscale(&empty).rgba.is_empty());
        assert!(invert(&empty).rgba.is_empty());
        assert!(brightness(&empty, 10).rgba.is_empty());
    }
}
