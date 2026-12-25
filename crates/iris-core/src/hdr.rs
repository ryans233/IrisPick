//! Radiance (`.hdr` / RGBE) decoding for the curve-preview reference image.
//!
//! Only the layout Poly Haven ships is supported: `FORMAT=32-bit_rle_rgbe`
//! with a `-Y <h> +X <w>` resolution line and either flat or new-style RLE
//! scanlines. Values stay relative; [`HdrImage::scrgb_rgba16`] calibrates them
//! once so the preview has a stable exposure across restarts.

use crate::color::NITS_PER_SCRGB_UNIT;

#[derive(Debug)]
pub struct HdrImage {
    pub width: u32,
    pub height: u32,
    /// Linear RGB, row-major, three floats per pixel.
    pub rgb: Vec<f32>,
}

impl HdrImage {
    /// Convert to RGBA16F scRGB (`1.0 == 80 nits`) normalised so the 99.5th
    /// percentile luminance sits at `peak_nits`.
    pub fn scrgb_rgba16(&self, peak_nits: f32) -> Vec<u16> {
        let mut luma: Vec<f32> = self
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .step_by(4)
            .map(|c| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2])
            .filter(|v| v.is_finite() && *v > 0.0)
            .collect();
        let scale = if luma.is_empty() {
            1.0
        } else {
            luma.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let idx = ((luma.len() - 1) as f32 * 0.995).round() as usize;
            let top = luma[idx].max(1e-6);
            (peak_nits.max(1.0) / NITS_PER_SCRGB_UNIT) / top
        };
        let mut out = Vec::with_capacity(self.rgb.len() / 3 * 4);
        for c in self.rgb.as_chunks::<3>().0 {
            out.push(half::f16::from_f32(c[0] * scale).to_bits());
            out.push(half::f16::from_f32(c[1] * scale).to_bits());
            out.push(half::f16::from_f32(c[2] * scale).to_bits());
            out.push(half::f16::from_f32(1.0).to_bits());
        }
        out
    }
}

/// Decode a Radiance RGBE image. Errors name the exact field that failed.
pub fn decode_radiance(bytes: &[u8]) -> Result<HdrImage, String> {
    let mut pos = 0usize;
    let next_line = |pos: &mut usize| -> Result<&str, String> {
        let start = *pos;
        while *pos < bytes.len() && bytes[*pos] != b'\n' {
            *pos += 1;
        }
        if *pos >= bytes.len() {
            return Err("truncated header".into());
        }
        let line = std::str::from_utf8(&bytes[start..*pos])
            .map_err(|e| format!("header not utf-8: {e}"))?
            .trim_end_matches('\r');
        *pos += 1;
        Ok(line)
    };

    let magic = next_line(&mut pos)?;
    if magic != "#?RADIANCE" && magic != "#?RGBE" {
        return Err(format!("not a Radiance file (magic {magic:?})"));
    }
    let mut format_ok = false;
    loop {
        let line = next_line(&mut pos)?;
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("FORMAT=") {
            format_ok = value.trim() == "32-bit_rle_rgbe";
        }
    }
    if !format_ok {
        return Err("unsupported FORMAT (want 32-bit_rle_rgbe)".into());
    }

    let res = next_line(&mut pos)?;
    let (height, width) = parse_resolution(res)?;
    if width == 0 || height == 0 || width > 32_768 || height > 32_768 {
        return Err(format!("unsupported resolution {width}x{height}"));
    }

    let mut scanline = vec![0u8; width * 4];
    let mut rgb = Vec::with_capacity(width * height * 3);
    for _ in 0..height {
        if pos + 4 > bytes.len() {
            return Err("truncated scanline header".into());
        }
        let head = [bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]];
        let new_rle = head[0] == 2
            && head[1] == 2
            && ((head[2] as usize) << 8 | head[3] as usize) == width
            && (8..=0x7fff).contains(&width);
        if new_rle {
            pos += 4;
            for channel in 0..4 {
                let mut x = 0usize;
                while x < width {
                    let count = *bytes.get(pos).ok_or("truncated RLE count")? as usize;
                    pos += 1;
                    if count > 128 {
                        let run = count - 128;
                        let value = *bytes.get(pos).ok_or("truncated RLE run")?;
                        pos += 1;
                        if x + run > width {
                            return Err("RLE run overflows scanline".into());
                        }
                        for _ in 0..run {
                            scanline[x * 4 + channel] = value;
                            x += 1;
                        }
                    } else {
                        if count == 0 || x + count > width {
                            return Err("RLE literal overflows scanline".into());
                        }
                        let src = bytes.get(pos..pos + count).ok_or("truncated RLE literal")?;
                        for value in src {
                            scanline[x * 4 + channel] = *value;
                            x += 1;
                        }
                        pos += count;
                    }
                }
            }
        } else {
            // Flat scanline: the first pixel is already in `head`.
            for (i, b) in head.iter().enumerate() {
                scanline[i] = *b;
            }
            pos += 4;
            let rest = width.saturating_sub(1) * 4;
            let src = bytes
                .get(pos..pos + rest)
                .ok_or("truncated flat scanline")?;
            scanline[4..4 + rest].copy_from_slice(src);
            pos += rest;
        }

        for px in scanline.as_chunks::<4>().0 {
            let e = px[3];
            if e == 0 {
                rgb.extend_from_slice(&[0.0, 0.0, 0.0]);
            } else {
                let f = 2f32.powi(e as i32 - (128 + 8));
                rgb.push((px[0] as f32 + 0.5) * f);
                rgb.push((px[1] as f32 + 0.5) * f);
                rgb.push((px[2] as f32 + 0.5) * f);
            }
        }
    }

    Ok(HdrImage {
        width: width as u32,
        height: height as u32,
        rgb,
    })
}

fn parse_resolution(line: &str) -> Result<(usize, usize), String> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    match parts.as_slice() {
        ["-Y", h, "+X", w] => Ok((
            h.parse().map_err(|_| format!("bad height {h:?}"))?,
            w.parse().map_err(|_| format!("bad width {w:?}"))?,
        )),
        _ => Err(format!("unsupported resolution line {line:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_flat(px: &[[u8; 4]]) -> Vec<u8> {
        let mut out = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n".to_vec();
        out.extend_from_slice(format!("-Y 1 +X {}\n", px.len()).as_bytes());
        for p in px {
            out.extend_from_slice(p);
        }
        out
    }

    #[test]
    fn decodes_flat_scanline() {
        let bytes = encode_flat(&[[128, 64, 32, 129], [0, 0, 0, 0]]);
        let img = decode_radiance(&bytes).unwrap();
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(img.rgb.len(), 6);
        // 2^(129-136) = 1/128
        assert!((img.rgb[0] - 128.5 / 128.0).abs() < 1e-3);
        assert!(img.rgb[1] < 1.0 && img.rgb[1] > 0.0);
        assert_eq!(img.rgb[3..], [0.0, 0.0, 0.0]);
    }

    #[test]
    fn decodes_new_rle_scanline() {
        // width 8, each channel: literal 'count=2, [a,b]' then run 'count=134, c'
        let mut bytes =
            b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 8\n\x02\x02\x00\x08".to_vec();
        for channel in 0..4 {
            let value = [16u8, 32, 64, 128][channel];
            bytes.extend_from_slice(&[2, value, value.wrapping_add(1)]);
            bytes.extend_from_slice(&[134, value]);
        }
        let img = decode_radiance(&bytes).unwrap();
        assert_eq!((img.width, img.height), (8, 1));
        assert_eq!(img.rgb.len(), 24);
        // Exponent 128 -> 2^-8, first channel value 16.5/256.
        assert!((img.rgb[0] - 16.5 / 256.0).abs() < 1e-4);
        // The run fills the rest of the scanline with the same value.
        assert!((img.rgb[21] - 16.5 / 256.0).abs() < 1e-4);
    }

    #[test]
    fn rejects_unknown_format() {
        let bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_xyze\n\n-Y 1 +X 1\n\0\0\0\0";
        assert!(decode_radiance(bytes).unwrap_err().contains("FORMAT"));
        assert!(decode_radiance(b"not a hdr").is_err());
        assert!(decode_radiance(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 4\n").is_err());
    }

    #[test]
    fn normalises_percentile_to_peak() {
        // Eight 1×1 pixels; calibration samples every 4th pixel.
        let mut rgb = Vec::new();
        for i in 0..8 {
            let v = match i {
                0 => 0.1,
                4 => 1.0,
                _ => 0.5,
            };
            rgb.extend_from_slice(&[v, v, v]);
        }
        let img = HdrImage {
            width: 8,
            height: 1,
            rgb,
        };
        let px = img.scrgb_rgba16(1000.0);
        assert_eq!(px.len(), 32);
        let at = |i: usize| half::f16::from_bits(px[i * 4]).to_f32();
        // The sampled set is {0.1, 1.0}; the brighter sample maps to the peak.
        let peak = 1000.0 / NITS_PER_SCRGB_UNIT;
        assert!((at(4) - peak).abs() < 0.02, "peak={}", at(4));
        assert!((at(0) - peak * 0.1).abs() < 0.02, "dark={}", at(0));
    }
}
