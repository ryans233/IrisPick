//! Native CJK font discovery and the embedded toolbar icon font for egui.
//!
//! The font paths are the only OS-specific part of UI text rendering; both
//! renderer backends and the about window install the same definition.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily, FontTweak};

/// A system CJK font and the vertical shift that centers its glyph ink
/// optically inside the line box.
struct CjkCandidate {
    name: &'static str,
    path: &'static str,
    /// Fraction of the font size added to the glyph's vertical position.
    ///
    /// Hiragino/STHeiti advertise a tall descent while their ink sits near the
    /// top of the line box; Microsoft YaHei's ink already sits near the center.
    y_offset_factor: f32,
}

#[cfg(windows)]
const CJK_CANDIDATES: &[CjkCandidate] = &[
    CjkCandidate {
        name: "msyh",
        path: "C:\\Windows\\Fonts\\msyh.ttc",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "msyhbd",
        path: "C:\\Windows\\Fonts\\msyhbd.ttc",
        y_offset_factor: 0.0,
    },
];

#[cfg(target_os = "macos")]
const CJK_CANDIDATES: &[CjkCandidate] = &[
    CjkCandidate {
        name: "hiragino",
        path: "/System/Library/Fonts/Hiragino Sans GB.ttc",
        y_offset_factor: 0.25,
    },
    CjkCandidate {
        name: "stheiti",
        path: "/System/Library/Fonts/STHeiti Light.ttc",
        y_offset_factor: 0.25,
    },
];

#[cfg(target_os = "linux")]
const CJK_CANDIDATES: &[CjkCandidate] = &[
    CjkCandidate {
        name: "noto-cjk-opentype",
        path: "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "noto-cjk",
        path: "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "google-noto-cjk",
        path: "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "google-noto-cjk-vf",
        path: "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "google-noto-cjk-vf-other",
        path: "/usr/share/fonts/google-noto-cjk/NotoSansCJK-VF.ttc",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "google-droid-fallback",
        path: "/usr/share/fonts/google-droid-sans-fonts/DroidSansFallbackFull.ttf",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "noto-cjk-truetype",
        path: "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "wqy-microhei",
        path: "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        y_offset_factor: 0.0,
    },
    CjkCandidate {
        name: "nixos-noto-cjk",
        path: "/run/current-system/sw/share/X11/fonts/NotoSansCJK-Regular.ttc",
        y_offset_factor: 0.0,
    },
];

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
const CJK_CANDIDATES: &[CjkCandidate] = &[];

/// Icon glyphs embedded from a subset of Tabler Icons (outline, MIT).
///
/// The font is registered under its own family so windows that never draw
/// toolbar icons (About, Settings) never parse it. See `assets/README.md` for
/// the glyph list and subsetting command.
pub mod icons {
    use egui::{FontData, FontFamily};

    /// Family key registered in [`super::install`].
    pub const FAMILY_NAME: &str = "irispick-icons";

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Icon {
        Pointer,
        Rectangle,
        Oval,
        Bulb,
        ArrowUpRight,
        VectorBezier,
        Pencil,
        Highlight,
        LetterT,
        ListNumbers,
        Texture,
        Blur,
        Eraser,
        ChevronDown,
        ArrowBackUp,
        ArrowForwardUp,
        Trash,
        AdjustmentsHorizontal,
        TextRecognition,
        Pin,
        Copy,
        DeviceFloppy,
        Bolt,
        X,
    }

    impl Icon {
        pub const ALL: [Icon; 24] = [
            Icon::Pointer,
            Icon::Rectangle,
            Icon::Oval,
            Icon::Bulb,
            Icon::ArrowUpRight,
            Icon::VectorBezier,
            Icon::Pencil,
            Icon::Highlight,
            Icon::LetterT,
            Icon::ListNumbers,
            Icon::Texture,
            Icon::Blur,
            Icon::Eraser,
            Icon::ChevronDown,
            Icon::ArrowBackUp,
            Icon::ArrowForwardUp,
            Icon::Trash,
            Icon::AdjustmentsHorizontal,
            Icon::TextRecognition,
            Icon::Pin,
            Icon::Copy,
            Icon::DeviceFloppy,
            Icon::Bolt,
            Icon::X,
        ];

        /// Upstream Tabler PUA codepoint for this glyph.
        pub const fn glyph(self) -> char {
            match self {
                Icon::Pointer => '\u{f265}',
                Icon::Rectangle => '\u{ed37}',
                Icon::Oval => '\u{f02e}',
                Icon::Bulb => '\u{ea51}',
                Icon::ArrowUpRight => '\u{ea24}',
                Icon::VectorBezier => '\u{ef1d}',
                Icon::Pencil => '\u{eb04}',
                Icon::Highlight => '\u{ef3f}',
                Icon::LetterT => '\u{ec63}',
                Icon::ListNumbers => '\u{ef11}',
                Icon::Texture => '\u{f51b}',
                Icon::Blur => '\u{ef8c}',
                Icon::Eraser => '\u{eb8b}',
                Icon::ChevronDown => '\u{ea5f}',
                Icon::ArrowBackUp => '\u{eb77}',
                Icon::ArrowForwardUp => '\u{eb78}',
                Icon::Trash => '\u{eb41}',
                Icon::AdjustmentsHorizontal => '\u{ec38}',
                Icon::TextRecognition => '\u{f204}',
                Icon::Pin => '\u{ec9c}',
                Icon::Copy => '\u{ea7a}',
                Icon::DeviceFloppy => '\u{eb62}',
                Icon::Bolt => '\u{ea38}',
                Icon::X => '\u{eb55}',
            }
        }
    }

    /// Font family for [`Icon`] text.
    pub fn family() -> FontFamily {
        FontFamily::Name(FAMILY_NAME.into())
    }

    pub(super) fn font_data() -> FontData {
        FontData::from_static(include_bytes!("../assets/icons.ttf"))
    }
}

/// Install the process-wide font definitions on `ctx`. The definitions are
/// built once and cloned into every egui context.
pub fn install(ctx: &egui::Context) {
    static CACHE: std::sync::LazyLock<FontDefinitions> = std::sync::LazyLock::new(build);
    ctx.set_fonts(CACHE.clone());
}

fn build() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert(icons::FAMILY_NAME.to_owned(), Arc::new(icons::font_data()));
    fonts
        .families
        .insert(icons::family(), vec![icons::FAMILY_NAME.to_owned()]);
    let mut any = false;
    for candidate in CJK_CANDIDATES {
        if let Ok(bytes) = std::fs::read(candidate.path) {
            register_cjk_font(
                &mut fonts,
                candidate.name,
                bytes,
                candidate.y_offset_factor,
                any,
            );
            any = true;
        }
    }
    #[cfg(target_os = "linux")]
    if !any
        && let Some(path) = discover_linux_cjk_font()
        && let Ok(bytes) = std::fs::read(&path)
    {
        log::info!("using fontconfig CJK font: {}", path.display());
        register_cjk_font(&mut fonts, "fc-cjk", bytes, 0.0, false);
        any = true;
    }
    if !any {
        log::warn!("no CJK system font found; falling back to egui default fonts");
    }
    fonts
}

fn register_cjk_font(
    fonts: &mut FontDefinitions,
    name: &str,
    bytes: Vec<u8>,
    y_offset_factor: f32,
    already_registered: bool,
) {
    fonts.font_data.insert(
        name.into(),
        Arc::new(FontData::from_owned(bytes).tweak(FontTweak {
            y_offset_factor,
            ..Default::default()
        })),
    );
    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        let position = if already_registered {
            1.min(family.len())
        } else {
            0
        };
        family.insert(position, name.into());
    }
    if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
        let position = family
            .iter()
            .position(|font| font == "egui-icons")
            .unwrap_or(family.len());
        family.insert(position, name.into());
    }
}

#[cfg(target_os = "linux")]
fn discover_linux_cjk_font() -> Option<std::path::PathBuf> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}\n%{lang}\n", "sans-serif:lang=zh-cn"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let mut lines = stdout.lines();
    let file = lines.next()?.trim();
    let lang = lines.next()?.trim();
    if file.is_empty()
        || !lang
            .split('|')
            .any(|tag| tag == "zh" || tag.starts_with("zh-"))
    {
        return None;
    }
    let path = std::path::PathBuf::from(file);
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_font_covers_all_glyphs() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let font_id = egui::FontId::new(18.0, icons::family());
        let mut missing = Vec::new();
        ctx.fonts_mut(|fonts| {
            for icon in icons::Icon::ALL {
                if !fonts.has_glyph(&font_id, icon.glyph()) {
                    missing.push(icon);
                }
            }
        });
        assert!(missing.is_empty(), "icon subset is missing: {missing:?}");
    }

    #[test]
    fn cjk_font_covers_chinese_when_available() {
        #[cfg(target_os = "linux")]
        let available = CJK_CANDIDATES
            .iter()
            .any(|c| std::path::Path::new(c.path).is_file())
            || discover_linux_cjk_font().is_some();
        #[cfg(not(target_os = "linux"))]
        let available = CJK_CANDIDATES
            .iter()
            .any(|c| std::path::Path::new(c.path).is_file());
        if !available {
            return;
        }
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let font = egui::FontId::proportional(14.0);
        ctx.fonts_mut(|fonts| {
            assert!(fonts.has_glyph(&font, '中'), "CJK font lacks 中");
            assert!(fonts.has_glyph(&font, '文'), "CJK font lacks 文");
        });
    }

    #[test]
    fn default_families_cover_ascii_text() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let monospace = egui::FontId::monospace(13.0);
        let proportional = egui::FontId::proportional(13.0);
        ctx.fonts_mut(|fonts| {
            for ch in ['A', 'z', '0', '{', '"', ':'] {
                assert!(
                    fonts.has_glyph(&monospace, ch),
                    "monospace family is missing {ch:?}"
                );
                assert!(
                    fonts.has_glyph(&proportional, ch),
                    "proportional family is missing {ch:?}"
                );
            }
        });
    }

    #[test]
    fn cjk_glyphs_center_optically_in_the_line_box() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let font = egui::FontId::proportional(12.0);
        ctx.fonts_mut(|fonts| {
            if !fonts.has_glyph(&font, '恢') {
                return;
            }
            let galley = fonts.layout_no_wrap("恢复默认".into(), font, egui::Color32::WHITE);
            let glyph = &galley.rows[0].glyphs[0];
            let top = glyph.pos.y + glyph.uv_rect.offset.y;
            let bottom = top + glyph.uv_rect.size.y;
            let row_center = galley.size().y * 0.5;
            let ink_center = (top + bottom) * 0.5;
            assert!(
                (ink_center - row_center).abs() <= 1.0,
                "CJK ink center {ink_center} is off row center {row_center}"
            );
        });
    }
}
