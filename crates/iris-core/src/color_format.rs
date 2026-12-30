//! Color value strings used by the screenshot picker.
//!
//! The formatter is pure CPU logic so it can be unit-tested independently of
//! egui and the overlay. Outputs follow the built-in color format palette.

use serde::{Deserialize, Serialize};
/// Colour value formats shown by the picker, in `Shift` cycle order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorFormat {
    Rgb,
    Bgr,
    Hex,
    #[serde(rename = "#hex")]
    HashHex,
    #[serde(rename = "HEX")]
    HexUpper,
    #[serde(rename = "#HEX")]
    HashHexUpper,
    Hsv,
    Hsl,
}

impl ColorFormat {
    /// Every format offered by the settings picker, in canonical display order.
    pub const ALL: [Self; 8] = [
        Self::Rgb,
        Self::Bgr,
        Self::Hex,
        Self::HashHex,
        Self::HexUpper,
        Self::HashHexUpper,
        Self::Hsv,
        Self::Hsl,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        match name {
            "HEX" => Some(Self::HexUpper),
            "#HEX" => Some(Self::HashHexUpper),
            _ => match name.to_ascii_lowercase().as_str() {
                "rgb" => Some(Self::Rgb),
                "bgr" => Some(Self::Bgr),
                "hex" => Some(Self::Hex),
                "#hex" => Some(Self::HashHex),
                "hsv" => Some(Self::Hsv),
                "hsl" => Some(Self::Hsl),
                _ => None,
            },
        }
    }
}

/// Format one sRGB sample. `hash_hex` keeps the leading `#`.
pub fn format_color(format: ColorFormat, r: u8, g: u8, b: u8) -> String {
    match format {
        ColorFormat::Rgb => format!("rgb({r}, {g}, {b})"),
        ColorFormat::Bgr => format!("bgr({b}, {g}, {r})"),
        ColorFormat::Hex => format!("{r:02x}{g:02x}{b:02x}"),
        ColorFormat::HashHex => format!("#{r:02x}{g:02x}{b:02x}"),
        ColorFormat::HexUpper => format!("{r:02X}{g:02X}{b:02X}"),
        ColorFormat::HashHexUpper => format!("#{r:02X}{g:02X}{b:02X}"),
        ColorFormat::Hsv => {
            let (h, s, v) = rgb_to_hsv(r, g, b);
            format!("hsv({h}, {s}%, {v}%)")
        }
        ColorFormat::Hsl => {
            let (h, s, l) = rgb_to_hsl(r, g, b);
            format!("hsl({h}, {s}%, {l}%)")
        }
    }
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (u16, u16, u16) {
    let (r, g, b) = (
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    (
        (hue * 60.0).round() as u16,
        (percent(max, delta / max)).round() as u16,
        (percent(max, max)).round() as u16,
    )
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u16, u16) {
    let (r, g, b) = (
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let lightness = (max + min) * 0.5;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    let saturation = if delta == 0.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * lightness - 1.0).abs())
    };
    (
        (hue * 60.0).round() as u16,
        (percent(saturation, saturation)).round() as u16,
        (percent(lightness, lightness)).round() as u16,
    )
}

fn percent(base: f32, value: f32) -> f32 {
    if base == 0.0 { 0.0 } else { value * 100.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_cases_with_and_without_hash_separately() {
        assert_eq!(ColorFormat::parse("hex"), Some(ColorFormat::Hex));
        assert_eq!(ColorFormat::parse("#hex"), Some(ColorFormat::HashHex));
        assert_eq!(ColorFormat::parse(" HEX "), Some(ColorFormat::HexUpper));
        assert_eq!(
            ColorFormat::parse(" #HEX "),
            Some(ColorFormat::HashHexUpper)
        );
        assert_eq!(ColorFormat::parse("#Hex"), Some(ColorFormat::HashHex));
        assert_eq!(ColorFormat::parse("#rgb"), None);
        assert_eq!(ColorFormat::parse("##hex"), None);
    }

    #[test]
    fn builds_documented_formats() {
        assert_eq!(
            format_color(ColorFormat::Rgb, 4, 133, 247),
            "rgb(4, 133, 247)"
        );
        assert_eq!(
            format_color(ColorFormat::Bgr, 4, 133, 247),
            "bgr(247, 133, 4)"
        );
        assert_eq!(format_color(ColorFormat::Hex, 4, 133, 247), "0485f7");
        assert_eq!(format_color(ColorFormat::HashHex, 4, 133, 247), "#0485f7");
        assert_eq!(format_color(ColorFormat::HexUpper, 4, 133, 247), "0485F7");
        assert_eq!(
            format_color(ColorFormat::HashHexUpper, 4, 133, 247),
            "#0485F7"
        );
        assert_eq!(
            format_color(ColorFormat::Hsv, 4, 133, 247),
            "hsv(208, 98%, 97%)"
        );
        assert_eq!(
            format_color(ColorFormat::Hsl, 4, 133, 247),
            "hsl(208, 97%, 49%)"
        );
    }
}
