//! Deterministic HDR reference images for the tone-map curve preview panel.
//!
//! Each scene is generated procedurally in linear scRGB (`1.0 == 80 nits`), so
//! the panel needs no external image files and no extra dependencies. Scenes
//! deliberately mix deep shadows, mid-tones and highlights above SDR paper
//! white (~2.5 scRGB) so exposure, knee, shoulder, toe and contrast all have a
//! visible effect.

use crate::color::{LinearRgba, ToneMapSettings};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// One linear scRGB preview image: row-major pixels, top-left first, no alpha.
#[derive(Debug, Clone)]
pub struct HdrPreviewImage {
    /// Human-readable scene label.
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
    /// Linear scRGB values; `1.0` is 80 nits and values above `1.0` are HDR.
    pub sc_rgb: Vec<[f32; 3]>,
}

impl HdrPreviewImage {
    fn new(name: &'static str, width: u32, height: u32) -> Self {
        Self {
            name,
            width,
            height,
            sc_rgb: vec![[0.0; 3]; (width * height) as usize],
        }
    }

    /// Map to tightly packed RGBA8 sRGB bytes with the supplied tone map.
    ///
    /// This uses the same CPU reference as the colour readout and PNG export;
    /// alpha is always 255.
    pub fn tonemap_rgba(&self, tone: &ToneMapSettings) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(self.sc_rgb.len() * 4);
        for &[r, g, b] in &self.sc_rgb {
            let s = tone.to_srgb8(LinearRgba::opaque(r, g, b));
            rgba.extend_from_slice(&[s.r, s.g, s.b, 255]);
        }
        rgba
    }
}

/// The three built-in preview scenes: bright indoor window, night neon and a
/// sunset highlight. Generation is deterministic and cheap (320x180 each).
pub fn builtin_previews() -> Vec<HdrPreviewImage> {
    vec![bright_window(), night_neon(), sunset_highlight()]
}

/// Stable, platform-independent pseudo-random value in `[0, 1)` for fine grain.
fn noise(x: u32, y: u32) -> f32 {
    let mut h = x
        .wrapping_mul(3_747_613_933)
        .wrapping_add(y.wrapping_mul(668_265_263));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65536.0
}

/// Gaussian falloff from a squared distance, used for bulbs and neon bloom.
fn glow(d2: f32, radius: f32) -> f32 {
    (-d2 / radius).exp()
}

/// Dim room with a sunlit window: the sun core reaches ~8 scRGB while the
/// furniture and mullions stay near black.
fn bright_window() -> HdrPreviewImage {
    let mut img = HdrPreviewImage::new("Bright Window / Indoor", WIDTH, HEIGHT);
    for y in 0..HEIGHT {
        let v = y as f32 / (HEIGHT - 1) as f32;
        for x in 0..WIDTH {
            let u = x as f32 / (WIDTH - 1) as f32;
            let grain = noise(x, y);
            let shade = 1.0 - 0.35 * ((u - 0.5).abs() * 2.0);

            // Cool grey walls, darker toward the corners.
            let mut rgb = [
                (0.030 + 0.010 * (1.0 - v) + 0.004 * grain) * shade,
                (0.029 + 0.010 * (1.0 - v) + 0.004 * grain) * shade,
                (0.032 + 0.012 * (1.0 - v) + 0.004 * grain) * shade,
            ];
            // Floor boards pick up a little bounced window light.
            if v > 0.72 {
                let board = if (x / 24) % 2 == 0 { 1.0 } else { 0.85 };
                let bounce = 0.10 + 0.16 * (u - 0.2).clamp(0.0, 1.0);
                rgb = [bounce * board, bounce * 0.94 * board, bounce * 0.86 * board];
            }
            // Glazing: bright overcast sky, a hot sun core and dark mullions.
            if (0.54..0.93).contains(&u) && (0.10..0.70).contains(&v) {
                let t = (v - 0.10) / 0.60;
                let du = u - 0.79;
                let dv = (v - 0.26) * 1.8;
                let d2 = du * du + dv * dv;
                let halo = 2.2 * glow(d2, 0.010);
                let disc = if d2 < 0.0016 { 2.8 } else { 0.0 };
                let sky = [3.0 + 1.5 * t, 3.3 + 1.2 * t, 3.8 + 0.8 * t];
                rgb = [
                    sky[0] + halo + disc,
                    sky[1] + halo * 0.93 + disc * 0.92,
                    sky[2] + halo * 0.8 + disc * 0.7,
                ];
                let frame = (u - 0.54).abs() < 0.006
                    || (u - 0.93).abs() < 0.006
                    || (v - 0.10).abs() < 0.006
                    || (v - 0.70).abs() < 0.006
                    || (u - 0.74).abs() < 0.007
                    || (v - 0.40).abs() < 0.008;
                if frame {
                    rgb = [0.018, 0.018, 0.021];
                }
            }
            // Lit sill and a dark desk silhouette.
            if (0.53..0.94).contains(&u) && (0.70..0.76).contains(&v) {
                rgb = [0.30, 0.28, 0.25];
            }
            if v > 0.86 && u < 0.48 {
                rgb = [0.012, 0.011, 0.010];
            }
            img.sc_rgb[(y * WIDTH + x) as usize] = rgb;
        }
    }
    img
}

/// Night street: near-black sky and rooftops, overbright neon tubes and their
/// smeared reflections in wet asphalt.
fn night_neon() -> HdrPreviewImage {
    let mut img = HdrPreviewImage::new("Night Neon", WIDTH, HEIGHT);
    for y in 0..HEIGHT {
        let v = y as f32 / (HEIGHT - 1) as f32;
        for x in 0..WIDTH {
            let u = x as f32 / (WIDTH - 1) as f32;
            let grain = noise(x, y);

            // Night sky with a touch of horizon light pollution.
            let pollution = (v - 0.35).clamp(0.0, 1.0);
            let mut rgb = [
                0.003 + 0.010 * pollution,
                0.005 + 0.012 * pollution,
                0.012 + 0.015 * pollution,
            ];
            // Distant rooftops.
            let block = (u * 11.0).floor() as u32;
            let roof = 0.62 - 0.16 * noise(block, 7) - 0.05 * noise(block, 11);
            if v > roof && v < 0.64 {
                rgb = [
                    0.010 + 0.004 * grain,
                    0.011 + 0.004 * grain,
                    0.016 + 0.005 * grain,
                ];
            }

            // Cyan sign: 7 scRGB core with a soft bloom.
            let cyan_core = (0.12..0.40).contains(&u) && (v - 0.24).abs() < 0.012;
            let cyan = glow((u - 0.26).powi(2) + ((v - 0.24) * 1.6).powi(2), 0.006);
            if cyan_core {
                rgb = [0.5, 5.5, 7.0];
            } else {
                rgb[1] += 1.6 * cyan;
                rgb[2] += 2.2 * cyan;
            }
            // Magenta sign: crimson core above 6 scRGB.
            let magenta_core = (0.57..0.80).contains(&u) && (v - 0.38).abs() < 0.014;
            let magenta = glow((u - 0.68).powi(2) + ((v - 0.38) * 1.6).powi(2), 0.008);
            if magenta_core {
                rgb = [6.5, 0.5, 3.0];
            } else {
                rgb[0] += 1.8 * magenta;
                rgb[2] += 0.9 * magenta;
            }
            // Small amber lamp.
            let lamp = glow((u - 0.90).powi(2) + ((v - 0.18) * 1.6).powi(2), 0.002);
            rgb[0] += 3.0 * lamp;
            rgb[1] += 1.8 * lamp;
            rgb[2] += 0.6 * lamp;

            // Wet street: vertical, rippled reflections of both signs.
            if v > 0.64 {
                let fade = (v - 0.64) / 0.36;
                let ripple = 0.55 + 0.45 * noise(x, y / 2);
                let cyan_col = glow((u - 0.26).powi(2), 0.004) * (1.0 - fade * 0.55) * ripple;
                let mag_col = glow((u - 0.68).powi(2), 0.005) * (1.0 - fade * 0.55) * ripple;
                rgb = [
                    0.008 + 0.20 * mag_col,
                    0.012 + 1.6 * cyan_col + 0.10 * mag_col,
                    0.024 + 2.2 * cyan_col + 0.50 * mag_col,
                ];
            }
            img.sc_rgb[(y * WIDTH + x) as usize] = rgb;
        }
    }
    img
}

/// Sunset over water: deep blue zenith, warm horizon, an 8 scRGB sun disc and
/// a dark headland with deep shadows in the foreground.
fn sunset_highlight() -> HdrPreviewImage {
    let mut img = HdrPreviewImage::new("Sunset Highlight", WIDTH, HEIGHT);
    let horizon = 0.64;
    for y in 0..HEIGHT {
        let v = y as f32 / (HEIGHT - 1) as f32;
        for x in 0..WIDTH {
            let u = x as f32 / (WIDTH - 1) as f32;
            let mut rgb;
            if v < horizon {
                // Sky: cool zenith to warm horizon, with thin cloud bands.
                let t = (v / horizon).clamp(0.0, 1.0);
                let warm = t * t;
                rgb = [0.02 + 1.30 * warm, 0.03 + 0.60 * warm, 0.07 + 0.24 * warm];
                let band = ((u * 7.0 + v * 9.0).sin() * 0.5 + 0.5).powi(3) * (1.0 - t);
                let cloud = band * 0.55;
                rgb[0] *= 1.0 - cloud;
                rgb[1] *= 1.0 - cloud;
                rgb[2] *= 1.0 - cloud;

                // Hot sun plus a wide warm halo.
                let du = u - 0.68;
                let dv = (v - 0.44) * 1.8;
                let d2 = du * du + dv * dv;
                let halo = 2.4 * glow(d2, 0.012);
                let disc = if d2 < 0.0012 { 4.8 } else { 0.0 };
                rgb[0] += halo + disc;
                rgb[1] += halo * 0.72 + disc * 0.78;
                rgb[2] += halo * 0.38 + disc * 0.42;
            } else {
                // Sea with a glitter path under the sun.
                rgb = [0.012, 0.018, 0.032];
                let spread = 0.006 + 0.004 * (v - horizon);
                let path =
                    glow((u - 0.68).powi(2), spread) * (1.0 - (v - horizon) / (1.0 - horizon));
                let sparkle = if noise(x, y) > 0.86 { 2.2 } else { 0.35 };
                rgb[0] += 1.6 * path * sparkle;
                rgb[1] += 0.9 * path * sparkle;
                rgb[2] += 0.4 * path * sparkle;
                // Foreground headland stays almost black.
                let shore = 0.70 + 0.10 * (u * 6.0).sin();
                if u < 0.34 && v > shore {
                    rgb = [0.006, 0.008, 0.012];
                }
            }
            img.sc_rgb[(y * WIDTH + x) as usize] = rgb;
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;
    use std::collections::HashSet;

    #[test]
    fn builtin_previews_have_consistent_dimensions_and_range() {
        let previews = builtin_previews();
        assert_eq!(previews.len(), 3);
        let mut names = HashSet::new();
        for img in &previews {
            assert!(names.insert(img.name), "duplicate scene name: {}", img.name);
            assert_eq!(img.width, WIDTH);
            assert_eq!(img.height, HEIGHT);
            assert_eq!(img.sc_rgb.len(), (img.width * img.height) as usize);
            assert_eq!(
                img.tonemap_rgba(&ToneMapSettings::default()).len(),
                img.sc_rgb.len() * 4
            );

            let mut highlight = 0.0f32;
            let mut shadow = f32::INFINITY;
            let mut midtone = false;
            for &c in &img.sc_rgb {
                assert!(
                    c.iter().all(|v| v.is_finite() && *v >= 0.0),
                    "{} has invalid pixels",
                    img.name
                );
                let peak = c[0].max(c[1]).max(c[2]);
                highlight = highlight.max(peak);
                shadow = shadow.min(peak);
                midtone |= c.iter().any(|v| (0.1..1.0).contains(v));
            }
            assert!(highlight >= 2.5, "{} lacks an HDR highlight", img.name);
            assert!(shadow < 0.05, "{} lacks deep shadows", img.name);
            assert!(midtone, "{} lacks mid-tones", img.name);
        }
    }

    #[test]
    fn tonemap_rgba_uses_reference_and_packs_opaque_rgba() {
        let img = &builtin_previews()[0];
        let tone = ToneMapSettings::default().sanitized();
        let rgba = img.tonemap_rgba(&tone);
        assert_eq!(rgba.len(), (img.width * img.height * 4) as usize);
        for (i, &[r, g, b]) in img.sc_rgb.iter().enumerate() {
            let s = tone.to_srgb8(LinearRgba::opaque(r, g, b));
            assert_eq!(
                &rgba[i * 4..i * 4 + 4],
                &[s.r, s.g, s.b, 255][..],
                "pixel {i}"
            );
        }
        assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }

    #[test]
    fn higher_exposure_brightens_highlights() {
        let img = &builtin_previews()[0];
        let (peak, _) = img
            .sc_rgb
            .iter()
            .enumerate()
            .max_by(|a, b| {
                let sum = |c: &[f32; 3]| c[0] + c[1] + c[2];
                sum(a.1).partial_cmp(&sum(b.1)).unwrap_or(Ordering::Equal)
            })
            .unwrap();
        assert!(img.sc_rgb[peak].iter().copied().fold(0.0, f32::max) >= 2.5);

        // A soft shoulder keeps the highlight below clipping so exposure has
        // room to show a visible change.
        let base = ToneMapSettings {
            exposure: 0.6,
            knee: 0.6,
            shoulder: 0.6,
            ..ToneMapSettings::default()
        }
        .sanitized();
        let raised = ToneMapSettings {
            exposure: 1.2,
            ..base
        }
        .sanitized();
        let dim = img.tonemap_rgba(&base);
        let lit = img.tonemap_rgba(&raised);
        let brightness = |buf: &[u8], i: usize| {
            buf[i * 4] as u32 + buf[i * 4 + 1] as u32 + buf[i * 4 + 2] as u32
        };
        assert!(brightness(&dim, peak) < brightness(&lit, peak));
    }
}
