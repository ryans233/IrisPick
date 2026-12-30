//! Runtime/advanced settings shared by the app and UI.
//!
//! Defaults balance idle memory against repeat-shot latency: a 30 s warm
//! window whose second stage (3 s in) drops the swapchain, egui target and
//! 4K textures, with both renderers retaining their device across overlays by
//! default. Values load from `settings.json`, are overridden by `IRISPICK_*`
//! env vars, and are edited by the settings window. Keep this struct free of
//! OS/GPU dependencies so both platforms reuse it.
//!
//! # Naming
//!
//! All keys are `IRISPICK_<SCOPE>_<NAME>`. Settings that apply to every backend
//! have no scope (`IRISPICK_PARK_SECS`, `IRISPICK_ZERO_COPY`). A setting that
//! only applies to one Windows renderer carries that renderer as its scope:
//! `IRISPICK_WGPU_KEEP_GPU`. Renderer selection itself is parsed by the app.
use iris_core::ColorFormat;

use serde::{Deserialize, Deserializer, Serialize};

use super::language::LanguageSetting;
use super::save::SaveSettings;
use super::shot_shortcuts::ShotShortcuts;
use super::tool_defaults::ToolDefaults;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeSettings {
    /// Renderer preference persisted by the settings panel: `auto`, `d3d11`
    /// or `wgpu`. The app still resolves the actual backend once at startup.
    pub win_backend: String,
    /// Interface language: `system` follows the OS locale and falls back to
    /// English when unsupported; `en` / `zh-CN` override it.
    pub language: LanguageSetting,
    /// Seconds a hidden overlay stays warm before its GPU payload is dropped.
    /// After 3 s the trim stage releases the swapchain, egui target and 4K
    /// textures, so the retained tail is the window, device and pipelines;
    /// expiry drops the rest (and the capture session). `0` drops everything
    /// immediately on close. Applies to both renderers.
    pub park_secs: u64,
    /// wgpu-only: keep the device/queue alive across overlays (5 min past park
    /// expiry, idle ~180 MB). Cuts ~120 ms from a cold open. Default on;
    /// `IRISPICK_WGPU_KEEP_GPU=0` restores the adapter-only cache.
    /// D3D11 ignores this.
    pub wgpu_keep_gpu: bool,
    /// D3D11-only: retain the render device for 5 min after park expiry,
    /// cutting ~30 ms from every cold open. Idle cost: ~17 MB system memory
    /// plus the driver's per-device VRAM commit (measured ~243 MB dedicated
    /// on an AMD RX 9070 XT; NVIDIA/Intel differ). Default on;
    /// `IRISPICK_D3D11_KEEP_GPU=0` restores the drop-on-expiry behaviour.
    /// wgpu ignores this.
    pub d3d11_keep_gpu: bool,
    /// Capture through a shared texture (zero-copy) when available: HDR FP16
    /// and SDR BGRA8 both bypass the CPU readback on Windows.
    pub zero_copy: bool,
    /// Windows-only element detection: also refine with UIA on top of MSAA.
    /// Off by default; coarse UIA nodes can shadow finer MSAA hits.
    pub win_uia: bool,
    /// Linux-only window and accessibility element detection. Enabled by
    /// default; on GNOME it requires the IrisPick shell extension.
    pub linux_elements: bool,
    /// Linux-only AT-SPI control-level refinement. Off by default: element
    /// detection defaults to top-level window rectangles; enable this to
    /// refine them with AT-SPI controls (or toggle per capture with Shift+Tab).
    pub linux_atspi: bool,
    /// Default opacity of a new pin window (0.1–1.0).
    pub pin_opacity: f32,
    /// Opacity applied while mouse passthrough is enabled.
    pub pin_passthrough_opacity: f32,
    /// Wrap width in points for plain-text pins; `0` means unlimited.
    pub pin_text_max_width: u32,
    /// Ask for confirmation before pinning text longer than 2048 characters.
    pub pin_long_text_confirm: bool,
    /// Hold Alt/Option to show the pixel magnifier.
    pub color_picker_on_alt: bool,
    /// Magnifier zoom, 1–100×.
    pub magnifier_zoom: u32,
    /// Show the per-pixel grid inside the magnifier.
    pub magnifier_grid: bool,
    /// Show the crosshair inside the magnifier.
    pub magnifier_crosshair: bool,
    /// Highlight the sampled centre pixel with a box.
    pub magnifier_center_box: bool,
    /// Show the magnified selection border and handles.
    pub magnifier_selection: bool,
    /// Show pointer coordinates in the magnifier readout.
    pub magnifier_coordinates: bool,
    /// Colour of the magnifier grid / guides (`#RRGGBB`).
    pub magnifier_guide_color: [u8; 3],
    /// Smooth the magnified pixels instead of nearest-neighbour.
    pub magnifier_smooth: bool,
    /// Show operation hints (picker shortcuts) in the magnifier card.
    pub magnifier_hints: bool,
    /// Show the bottom-left shortcut hint card on each screenshot.
    pub show_shortcut_hints: bool,
    /// Internal: the first-close prompt for the shortcut hint card has been
    /// answered, so later closes only hide the card for the current shot.
    /// Not exposed in the settings UI or environment.
    pub shortcut_hints_close_asked: bool,
    /// Launch IrisPick when the current user logs in. Off by default. The
    /// settings apply callback writes this to the OS startup integration; the
    /// stored value only remembers the user's choice.
    pub launch_at_login: bool,
    /// Check GitHub releases shortly after startup and notify when a newer
    /// version is available. On by default; the About window can check on
    /// demand regardless of this setting.
    pub check_updates_on_startup: bool,
    /// Enabled colour formats, in `Shift` cycle order (`None` = disabled).
    #[serde(deserialize_with = "deserialize_color_formats")]
    pub color_formats: [Option<ColorFormat>; 8],
    /// Save policy: manual/quick/auto save, templates and post-save actions.
    /// The settings page mutates this and passes the updated `RuntimeSettings`
    /// back to the overlay and pin windows.
    pub save: SaveSettings,
    /// Per-tool starting styles restored at the start of a screenshot.
    pub tool_defaults: ToolDefaults,
    /// Overlay-only shortcuts (tools, undo/redo, OCR, pin, save...).
    pub shot_shortcuts: ShotShortcuts,
}
impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            park_secs: 30,
            win_backend: "auto".into(),
            language: LanguageSetting::System,
            zero_copy: true,
            win_uia: false,
            linux_elements: true,
            linux_atspi: false,
            wgpu_keep_gpu: true,
            d3d11_keep_gpu: true,
            pin_opacity: 1.0,
            pin_passthrough_opacity: 0.5,
            pin_text_max_width: 800,
            pin_long_text_confirm: true,
            color_picker_on_alt: true,
            magnifier_zoom: 11,
            magnifier_grid: true,
            magnifier_crosshair: true,
            magnifier_center_box: true,
            magnifier_selection: true,
            magnifier_coordinates: true,
            magnifier_guide_color: [0xFF, 0xFF, 0xFF],
            magnifier_smooth: false,
            magnifier_hints: true,
            show_shortcut_hints: true,
            shortcut_hints_close_asked: false,
            launch_at_login: false,
            check_updates_on_startup: true,
            color_formats: [
                Some(ColorFormat::Rgb),
                Some(ColorFormat::HashHex),
                None,
                None,
                None,
                None,
                None,
                None,
            ],
            save: SaveSettings::default(),
            tool_defaults: ToolDefaults::default(),
            shot_shortcuts: ShotShortcuts::default(),
        }
    }
}

impl RuntimeSettings {
    /// Resolve the effective interface language against the OS locale.
    pub fn resolve_language(&self, system_locale: Option<&str>) -> iris_i18n::Language {
        self.language.resolve(system_locale)
    }

    /// Defaults with `IRISPICK_*` environment overrides applied.
    pub fn from_env() -> Self {
        let mut settings = Self::default();
        settings.apply_env();
        settings
    }

    pub fn apply_env(&mut self) {
        for (key, value) in std::env::vars() {
            self.apply(&key, &value);
        }
    }

    /// Apply one `key=value` pair. Unknown keys are ignored; invalid values
    /// keep the previous setting.
    pub fn apply(&mut self, key: &str, value: &str) {
        if key.starts_with("IRISPICK_SAVE_") {
            self.save.apply(key, value);
            return;
        }
        if key.starts_with("IRISPICK_SHOT_") {
            self.shot_shortcuts.apply(key, value);
            return;
        }
        match key {
            "IRISPICK_LANGUAGE" => {
                if let Some(language) = LanguageSetting::parse(value) {
                    self.language = language;
                }
            }
            "IRISPICK_WIN_BACKEND" => {
                let value = value.trim().to_ascii_lowercase();
                if matches!(value.as_str(), "auto" | "d3d11" | "wgpu") {
                    self.win_backend = value;
                }
            }
            "IRISPICK_PARK_SECS" => {
                if let Ok(secs) = value.trim().parse::<u64>() {
                    self.park_secs = secs.min(3_600);
                }
            }
            "IRISPICK_WGPU_KEEP_GPU" => self.wgpu_keep_gpu = truthy(value),
            "IRISPICK_D3D11_KEEP_GPU" => self.d3d11_keep_gpu = truthy(value),
            "IRISPICK_ZERO_COPY" => self.zero_copy = truthy(value),
            "IRISPICK_WIN_UIA" => self.win_uia = truthy(value),
            "IRISPICK_LINUX_ELEMENTS" => self.linux_elements = truthy(value),
            "IRISPICK_LINUX_ATSPI" => self.linux_atspi = truthy(value),
            "IRISPICK_PIN_OPACITY" => {
                if let Ok(value) = value.trim().parse::<f32>()
                    && (0.1..=1.0).contains(&value)
                {
                    self.pin_opacity = value;
                }
            }
            "IRISPICK_PIN_PASSTHROUGH_OPACITY" => {
                if let Ok(value) = value.trim().parse::<f32>()
                    && (0.1..=1.0).contains(&value)
                {
                    self.pin_passthrough_opacity = value;
                }
            }
            "IRISPICK_PIN_TEXT_MAX_WIDTH" => {
                if let Ok(value) = value.trim().parse::<u32>() {
                    self.pin_text_max_width = value;
                }
            }
            "IRISPICK_PIN_LONG_TEXT_CONFIRM" => self.pin_long_text_confirm = truthy(value),
            "IRISPICK_COLOR_PICKER_ON_ALT" => self.color_picker_on_alt = truthy(value),
            "IRISPICK_MAGNIFIER_ZOOM" => {
                if let Ok(zoom) = value.trim().parse::<u32>() {
                    self.magnifier_zoom = zoom.clamp(1, 100);
                }
            }
            "IRISPICK_MAGNIFIER_GRID" => self.magnifier_grid = truthy(value),
            "IRISPICK_MAGNIFIER_CROSSHAIR" => self.magnifier_crosshair = truthy(value),
            "IRISPICK_MAGNIFIER_CENTER_BOX" => self.magnifier_center_box = truthy(value),
            "IRISPICK_MAGNIFIER_SELECTION" => self.magnifier_selection = truthy(value),
            "IRISPICK_MAGNIFIER_COORDINATES" => self.magnifier_coordinates = truthy(value),
            "IRISPICK_MAGNIFIER_GUIDE_COLOR" => {
                if let Some(rgb) = parse_hex_color(value) {
                    self.magnifier_guide_color = rgb;
                }
            }
            "IRISPICK_MAGNIFIER_SMOOTH" => self.magnifier_smooth = truthy(value),
            "IRISPICK_MAGNIFIER_HINTS" => self.magnifier_hints = truthy(value),
            "IRISPICK_SHOW_SHORTCUT_HINTS" => self.show_shortcut_hints = truthy(value),
            "IRISPICK_LAUNCH_AT_LOGIN" => self.launch_at_login = truthy(value),
            "IRISPICK_CHECK_UPDATES_ON_STARTUP" => {
                self.check_updates_on_startup = truthy(value);
            }
            "IRISPICK_COLOR_FORMATS" => {
                let mut next = [None; 8];
                for (slot, name) in next.iter_mut().zip(value.split(',')) {
                    *slot = ColorFormat::parse(name);
                }
                if next[0].is_some() {
                    self.color_formats = next;
                }
            }
            _ => {}
        }
    }
}

/// Accept both the legacy six-slot array and the current eight-slot array so
/// older `settings.json` files keep their color-format order.
fn deserialize_color_formats<'de, D>(deserializer: D) -> Result<[Option<ColorFormat>; 8], D::Error>
where
    D: Deserializer<'de>,
{
    let values = Vec::<Option<ColorFormat>>::deserialize(deserializer)?;
    if values.len() > 8 {
        return Err(<D::Error as serde::de::Error>::invalid_length(
            values.len(),
            &"at most 8 color formats",
        ));
    }
    let mut formats = [None; 8];
    formats[..values.len()].copy_from_slice(&values);
    Ok(formats)
}

fn parse_hex_color(value: &str) -> Option<[u8; 3]> {
    let digits = value.trim().trim_start_matches('#').as_bytes();
    if digits.len() != 6 {
        return None;
    }
    let mut rgb = [0u8; 3];
    for (component, pair) in rgb.iter_mut().zip(digits.as_chunks::<2>().0) {
        let pair = std::str::from_utf8(pair).ok()?;
        *component = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(rgb)
}

pub(crate) fn truthy(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "off"
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_safe() {
        let s = RuntimeSettings::default();
        assert_eq!(s.park_secs, 30);
        assert!(s.wgpu_keep_gpu);
        assert!(s.d3d11_keep_gpu);
        assert!(s.zero_copy);
        assert!(!s.win_uia);
        assert!(s.linux_elements);
        assert!(!s.launch_at_login);
        assert!(s.check_updates_on_startup);
        assert_eq!(s.language, LanguageSetting::System);
    }

    #[test]
    fn language_env_parses_and_ignores_invalid_values() {
        let mut s = RuntimeSettings::default();
        s.apply("IRISPICK_LANGUAGE", "zh-CN");
        assert_eq!(s.language, LanguageSetting::SimplifiedChinese);
        s.apply("IRISPICK_LANGUAGE", "en-US");
        assert_eq!(s.language, LanguageSetting::English);
        s.apply("IRISPICK_LANGUAGE", "fr");
        assert_eq!(s.language, LanguageSetting::English);
        s.apply("IRISPICK_LANGUAGE", "system");
        assert_eq!(s.language, LanguageSetting::System);
        assert_eq!(
            s.resolve_language(Some("zh-Hans-CN")),
            iris_i18n::Language::SimplifiedChinese
        );
        assert_eq!(
            s.resolve_language(Some("fr-FR")),
            iris_i18n::Language::English
        );
    }

    #[test]
    fn applies_scoped_keys_and_ignores_bad_values() {
        let mut s = RuntimeSettings::default();
        s.apply("IRISPICK_PARK_SECS", "30");
        s.apply("IRISPICK_WGPU_KEEP_GPU", "1");
        s.apply("IRISPICK_D3D11_KEEP_GPU", "0");
        s.apply("IRISPICK_ZERO_COPY", "0");
        assert_eq!(s.park_secs, 30);
        assert!(s.wgpu_keep_gpu);
        assert!(!s.d3d11_keep_gpu);
        assert!(!s.zero_copy);

        s.apply("IRISPICK_SHOT_UNDO", "Ctrl+U");
        assert_eq!(s.shot_shortcuts.undo.label(), "Ctrl+U");
        s.apply("IRISPICK_PARK_SECS", "-1");
        s.apply("IRISPICK_WGPU_KEEP_GPU", "");
        s.apply("IRISPICK_D3D11_KEEP_GPU", "");
        s.apply("UNKNOWN", "1");
        assert_eq!(s.park_secs, 30);
        assert!(!s.wgpu_keep_gpu);
    }

    #[test]
    fn pin_settings_parse_and_clamp() {
        let mut s = RuntimeSettings::default();
        assert_eq!(s.pin_opacity, 1.0);
        assert_eq!(s.pin_passthrough_opacity, 0.5);
        assert_eq!(s.pin_text_max_width, 800);
        assert!(s.pin_long_text_confirm);

        s.apply("IRISPICK_PIN_OPACITY", "0.25");
        s.apply("IRISPICK_PIN_PASSTHROUGH_OPACITY", "0.75");
        s.apply("IRISPICK_PIN_TEXT_MAX_WIDTH", "640");
        s.apply("IRISPICK_PIN_LONG_TEXT_CONFIRM", "0");
        assert_eq!(s.pin_opacity, 0.25);
        assert_eq!(s.pin_passthrough_opacity, 0.75);
        assert_eq!(s.pin_text_max_width, 640);
        assert!(!s.pin_long_text_confirm);

        s.apply("IRISPICK_PIN_OPACITY", "bad");
        s.apply("IRISPICK_PIN_OPACITY", "-3");
        s.apply("IRISPICK_PIN_PASSTHROUGH_OPACITY", "9");
        assert_eq!(s.pin_opacity, 0.25);
        assert_eq!(s.pin_passthrough_opacity, 0.75);
    }

    #[test]
    fn legacy_unscoped_keys_are_ignored() {
        let mut s = RuntimeSettings::default();
        // Explicit baseline so the assertions check that the legacy keys are
        // ignored, not the default value.
        s.apply("IRISPICK_WGPU_KEEP_GPU", "0");
        s.apply("IRISPICK_KEEP_GPU", "1");
        s.apply("IRISPICK_NO_ZERO_COPY", "1");
        assert!(!s.wgpu_keep_gpu);
        assert!(s.zero_copy);
    }

    #[test]
    fn win_uia_refinement_is_opt_in() {
        let mut s = RuntimeSettings::default();
        assert!(!s.win_uia);
        s.apply("IRISPICK_WIN_UIA", "1");
        assert!(s.win_uia);
        s.apply("IRISPICK_WIN_UIA", "0");
        assert!(!s.win_uia);
    }

    #[test]
    fn linux_element_detection_defaults_on_and_parses_env() {
        let mut s = RuntimeSettings::default();
        assert!(s.linux_elements);
        assert!(!s.linux_atspi);
        s.apply("IRISPICK_LINUX_ELEMENTS", "0");
        assert!(!s.linux_elements);
        s.apply("IRISPICK_LINUX_ELEMENTS", "1");
        assert!(s.linux_elements);
        s.apply("IRISPICK_LINUX_ATSPI", "1");
        assert!(s.linux_atspi);
        s.apply("IRISPICK_LINUX_ATSPI", "0");
        assert!(!s.linux_atspi);
    }

    #[test]
    fn launch_at_login_defaults_off_and_parses_env() {
        let mut s = RuntimeSettings::default();
        assert!(!s.launch_at_login);
        s.apply("IRISPICK_LAUNCH_AT_LOGIN", "1");
        assert!(s.launch_at_login);
        s.apply("IRISPICK_LAUNCH_AT_LOGIN", "off");
        assert!(!s.launch_at_login);
    }

    #[test]
    fn update_check_setting_defaults_on_and_parses_env() {
        let mut s = RuntimeSettings::default();
        assert!(s.check_updates_on_startup);
        s.apply("IRISPICK_CHECK_UPDATES_ON_STARTUP", "0");
        assert!(!s.check_updates_on_startup);
        s.apply("IRISPICK_CHECK_UPDATES_ON_STARTUP", "1");
        assert!(s.check_updates_on_startup);
    }
}

#[test]
fn magnifier_settings_parse_and_clamp() {
    let mut s = RuntimeSettings::default();
    assert_eq!(s.magnifier_zoom, 11);
    assert_eq!(
        s.color_formats,
        [
            Some(ColorFormat::Rgb),
            Some(ColorFormat::HashHex),
            None,
            None,
            None,
            None,
            None,
            None
        ]
    );

    s.apply("IRISPICK_MAGNIFIER_ZOOM", "200");
    s.apply("IRISPICK_MAGNIFIER_ZOOM", "4");
    s.apply("IRISPICK_MAGNIFIER_GRID", "0");
    s.apply("IRISPICK_MAGNIFIER_GUIDE_COLOR", "#04FF80");
    s.apply(
        "IRISPICK_COLOR_FORMATS",
        "hex, #hex, HEX, #HEX, hsv, rgb, bgr, hsl",
    );
    assert_eq!(s.magnifier_zoom, 4);
    assert!(!s.magnifier_grid);
    assert_eq!(s.magnifier_guide_color, [0x04, 0xFF, 0x80]);
    assert_eq!(
        s.color_formats,
        [
            Some(ColorFormat::Hex),
            Some(ColorFormat::HashHex),
            Some(ColorFormat::HexUpper),
            Some(ColorFormat::HashHexUpper),
            Some(ColorFormat::Hsv),
            Some(ColorFormat::Rgb),
            Some(ColorFormat::Bgr),
            Some(ColorFormat::Hsl)
        ]
    );

    s.apply("IRISPICK_MAGNIFIER_ZOOM", "bad");
    s.apply("IRISPICK_MAGNIFIER_GUIDE_COLOR", "nope");
    s.apply("IRISPICK_COLOR_FORMATS", "");
    assert_eq!(s.magnifier_zoom, 4);
    assert_eq!(s.magnifier_guide_color, [0x04, 0xFF, 0x80]);
    assert_eq!(s.color_formats[0], Some(ColorFormat::Hex));
}

#[test]
fn deserializes_legacy_six_slot_and_uppercase_hex_formats() {
    let legacy: RuntimeSettings =
        serde_json::from_str(r##"{"color_formats":["rgb","#hex",null,null,null,null]}"##).unwrap();
    assert_eq!(
        legacy.color_formats,
        [
            Some(ColorFormat::Rgb),
            Some(ColorFormat::HashHex),
            None,
            None,
            None,
            None,
            None,
            None
        ]
    );

    let current: RuntimeSettings = serde_json::from_str(
        r##"{"color_formats":["HEX","#HEX","hex","#hex","rgb","bgr","hsv","hsl"]}"##,
    )
    .unwrap();
    assert_eq!(
        current.color_formats,
        [
            Some(ColorFormat::HexUpper),
            Some(ColorFormat::HashHexUpper),
            Some(ColorFormat::Hex),
            Some(ColorFormat::HashHex),
            Some(ColorFormat::Rgb),
            Some(ColorFormat::Bgr),
            Some(ColorFormat::Hsv),
            Some(ColorFormat::Hsl)
        ]
    );
    let json = serde_json::to_string(&current).unwrap();
    let decoded: RuntimeSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.color_formats, current.color_formats);
}
