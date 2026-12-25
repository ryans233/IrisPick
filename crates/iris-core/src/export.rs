//! 8-bit SDR image encoding for manual, quick and auto saves.
//!
//! The canvas is already 8-bit sRGB after the one-time HDR tone map, so export
//! is a straight readback + encoder write; no colour conversion lives here.

use image::ExtendedColorType;
use serde::{Deserialize, Serialize};

/// User-selectable save formats (PNG/JPG/WebP/BMP/GIF).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SaveFormat {
    /// Lossless RGBA PNG (default).
    Png,
    /// Lossy JPEG; alpha is dropped and `quality` applies.
    Jpeg,
    /// Lossless WebP.
    Webp,
    /// Uncompressed BMP with alpha.
    Bmp,
    /// 256-colour quantized GIF; alpha is limited to one transparent index.
    Gif,
}

impl SaveFormat {
    /// All supported formats, in dialog order.
    pub const ALL: [Self; 5] = [Self::Png, Self::Jpeg, Self::Webp, Self::Bmp, Self::Gif];

    /// File extension used for templates and path validation.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
            Self::Gif => "gif",
        }
    }

    /// Parse a format name; `jpeg` is accepted as an alias for JPG.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            "bmp" => Some(Self::Bmp),
            "gif" => Some(Self::Gif),
            _ => None,
        }
    }

    /// Whether the quality setting affects this encoder.
    pub fn uses_quality(self) -> bool {
        matches!(self, Self::Jpeg)
    }
}

pub struct Crop {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 pixels.
    pub rgba: Vec<u8>,
}

/// Encoded file bytes plus the extension matching the chosen format.
pub struct EncodedImage {
    /// Encoded file bytes, ready to write.
    pub bytes: Vec<u8>,
    /// Extension matching the encoder (without the dot).
    pub extension: &'static str,
}

/// Encode one frozen, tone-mapped crop in the configured format.
///
/// `quality` (0–100) only affects JPEG: PNG/BMP/WebP are lossless and GIF is
/// palette-quantized. JPEG and GIF drop alpha.
pub fn encode_image(
    format: SaveFormat,
    quality: u8,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<EncodedImage, String> {
    let mut bytes = Vec::new();
    match format {
        SaveFormat::Png => bytes = encode_sdr_png(width, height, rgba)?,
        SaveFormat::Jpeg => {
            let pixels = width as usize * height as usize;
            if rgba.len() != pixels * 4 {
                return Err("JPEG: invalid RGBA buffer".into());
            }
            // JPEG drops alpha: build RGB directly instead of copying RGBA
            // into an image buffer and converting it again.
            let mut rgb = Vec::with_capacity(pixels * 3);
            for px in rgba.as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[..3]);
            }
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode(&rgb, width, height, ExtendedColorType::Rgb8)
                .map_err(|e| format!("JPEG encode: {e}"))?;
        }
        SaveFormat::Bmp => image::codecs::bmp::BmpEncoder::new(&mut bytes)
            .encode(rgba, width, height, ExtendedColorType::Rgba8)
            .map_err(|e| format!("BMP encode: {e}"))?,
        SaveFormat::Webp => image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
            .encode(rgba, width, height, ExtendedColorType::Rgba8)
            .map_err(|e| format!("WebP encode: {e}"))?,
        SaveFormat::Gif => image::codecs::gif::GifEncoder::new(&mut bytes)
            .encode(rgba, width, height, ExtendedColorType::Rgba8)
            .map_err(|e| format!("GIF encode: {e}"))?,
    }
    Ok(EncodedImage {
        bytes,
        extension: format.extension(),
    })
}

pub fn encode_sdr_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        // Screenshots are transient; favour latency over the last few percent.
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("png header: {e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("png data: {e}"))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 128, 255, 255, 255, 255,
        ]
    }

    #[test]
    fn sdr_png_roundtrips() {
        let rgba = [255u8, 255, 255, 255, 0, 0, 0, 255];
        let png = encode_sdr_png(2, 1, &rgba).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(&png));
        let mut reader = decoder.read_info().unwrap();
        let info = reader.info();
        assert_eq!(info.width, 2);
        assert_eq!(info.height, 1);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert!(info.srgb.is_some());
        let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut buf).unwrap();
        assert_eq!(&buf[0..8], &rgba);
    }

    #[test]
    fn crop_encodes_its_own_size() {
        let crop = Crop {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
        };
        let png = encode_sdr_png(crop.width, crop.height, &crop.rgba).unwrap();
        let reader = png::Decoder::new(std::io::Cursor::new(&png))
            .read_info()
            .unwrap();
        assert_eq!(reader.info().width, 1);
        assert_eq!(reader.info().height, 1);
    }

    #[test]
    fn every_format_encodes_a_2x2_crop() {
        let rgba = sample();
        for format in SaveFormat::ALL {
            let encoded = encode_image(format, 80, 2, 2, &rgba).unwrap();
            assert_eq!(encoded.extension, format.extension());
            assert!(!encoded.bytes.is_empty(), "{format:?} produced no bytes");
            let decoded = image::load_from_memory(&encoded.bytes).unwrap();
            assert_eq!(decoded.width(), 2);
            assert_eq!(decoded.height(), 2);
        }
    }

    #[test]
    fn format_names_roundtrip() {
        for format in SaveFormat::ALL {
            assert_eq!(SaveFormat::parse(format.extension()), Some(format));
        }
        assert_eq!(SaveFormat::parse("JPEG"), Some(SaveFormat::Jpeg));
        assert_eq!(SaveFormat::parse("bogus"), None);
        assert!(SaveFormat::Jpeg.uses_quality());
        assert!(!SaveFormat::Png.uses_quality());
    }
}
