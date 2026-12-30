//! Colour maths for linear scRGB (`1.0 == 80 nits`) and the HDR -> SDR tone map.
//!
//! Contract:
//! - HDR capture is `Rgba16FloatScRgb`; SDR capture is `Bgra8Srgb`.
//! - Every HDR frame is tone-mapped exactly once, at upload, into 8-bit sRGB:
//!   the GPU pass in `iris-ui/src/tonemap.wgsl` and [`ToneMapSettings::encode`]
//!   here implement the same maths, so the CPU fallback, the colour readout
//!   and the PNG agree with what the overlay shows.
//! - Everything after that point (canvas, annotations, readback, clipboard,
//!   PNG) is plain 8-bit sRGB; there is no HDR surface or HDR export.
//! - Defaults come from the captured frame's white point and are identity for
//!   SDR content: `paper_white_nits` stays `#FFFFFF`, tones below paper white
//!   are untouched. User curves are opt-in.
//! - Overrides come from `%APPDATA%/IrisPick/tonemap/app.json` (created on first
//!   launch) plus `IRISPICK_TONEMAP_*` env vars; see [`ToneMapSettings`].
//!
//! Pipeline (all in one pass):
//! 1. `n = scRGB * 80 / paper_white * exposure` — paper white becomes 1.0.
//! 2. Knee/shoulder: hue-preserving highlight rolloff in linear light.
//! 3. sRGB encode.
//! 4. Toe: shadow gamma below a 0.25 pivot (`toe > 0` crushes, `< 0` lifts).
//! 5. Contrast: blend toward `smoothstep` around mid-grey.
//!
//! Steps 3-5 run in the encoded (perceptual) domain, which is what photo tools
//! expose as "shadows/highlights/contrast"; steps 1-2 must stay linear so
//! highlights above paper white are compressed before clipping.

#![allow(clippy::excessive_precision)]

use serde::{Deserialize, Serialize};
use std::f32::consts::E;
use std::path::PathBuf;

/// scRGB unit: 1.0 == 80 nits.
pub const NITS_PER_SCRGB_UNIT: f32 = 80.0;

/// General-purpose paper white when the platform reports nothing (BT.2408
/// graphics white).
pub const DEFAULT_PAPER_WHITE_NITS: f32 = 203.0;
/// General-purpose peak used for the highlight shoulder.
pub const DEFAULT_PEAK_NITS: f32 = 1_000.0;
/// Default shoulder softness: `tau = (peak/paper - knee) * shoulder`.
pub const DEFAULT_SHOULDER: f32 = 1.0 / 3.0;
const TOE_PIVOT: f32 = 0.25;

/// Eight annotation colors shared by the overlay toolbar and settings panel.
pub const ANNOTATION_PALETTE: [[u8; 3]; 8] = [
    [0xFF, 0x3B, 0x30],
    [0xFF, 0xD6, 0x0A],
    [0x34, 0xC7, 0x59],
    [0x0A, 0x84, 0xFF],
    [0xAF, 0x52, 0xDE],
    [0xFF, 0x9F, 0x0A],
    [0x00, 0x00, 0x00],
    [0xFF, 0xFF, 0xFF],
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinearRgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl LinearRgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn opaque(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdrRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// Per-frame HDR -> SDR mapping.
///
/// Defaults preserve SDR desktop content byte-for-byte: `paper_white_nits`
/// becomes `#FFFFFF`, darker tones are untouched (`toe == 0`, `contrast == 0`,
/// the knee sits at 0.9 of paper white).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToneMapSettings {
    /// HDR signal level mapped to SDR white. Defaults to the frame's SDR white.
    pub paper_white_nits: f32,
    /// Highlight ceiling the shoulder compresses toward (nits).
    pub peak_nits: f32,
    /// Linear gain applied before everything else.
    pub exposure: f32,
    /// Linear level (fraction of paper white) where highlight rolloff starts.
    /// `1.0` (default) disables the shoulder: paper white stays pure white and
    /// brighter content clips. Lowering it enables a rolloff that reserves the
    /// top `1 - knee` of the range for highlights, which also takes paper white
    /// slightly below `#FFFFFF`.
    pub knee: f32,
    /// Shoulder softness: `tau = (peak/paper - knee) * shoulder`.
    /// Small = hard/short rolloff, large = long soft rolloff.
    pub shoulder: f32,
    /// Encoded-domain shadow gamma below a 0.25 pivot.
    /// `0` = off, `> 0` crushes shadows, `< 0` lifts them.
    pub toe: f32,
    /// Encoded-domain contrast around mid-grey: `> 0` more, `< 0` flat.
    pub contrast: f32,
}

impl Default for ToneMapSettings {
    fn default() -> Self {
        Self {
            paper_white_nits: DEFAULT_PAPER_WHITE_NITS,
            peak_nits: DEFAULT_PEAK_NITS,
            exposure: 1.0,
            knee: 1.0,
            shoulder: DEFAULT_SHOULDER,
            toe: 0.0,
            contrast: 0.0,
        }
    }
}

impl ToneMapSettings {
    /// Display-derived defaults: SDR white from the frame, peak from the HDR
    /// metadata, with the general defaults filling in missing values.
    pub fn for_frame(color: &ColorState) -> Self {
        let paper = if color.sdr_white_nits.is_finite() && color.sdr_white_nits > 0.0 {
            color.sdr_white_nits
        } else {
            DEFAULT_PAPER_WHITE_NITS
        };
        let peak = if color.max_nits.is_finite() && color.max_nits > paper * 1.05 {
            color.max_nits
        } else {
            DEFAULT_PEAK_NITS.max(paper)
        };
        Self {
            paper_white_nits: paper,
            peak_nits: peak,
            ..Self::default()
        }
    }

    /// Clamp every field into a range the shader and the maths agree on.
    pub fn sanitized(self) -> Self {
        let paper = if self.paper_white_nits.is_finite() {
            self.paper_white_nits.clamp(80.0, 1_000.0)
        } else {
            DEFAULT_PAPER_WHITE_NITS
        };
        let peak = if self.peak_nits.is_finite() {
            self.peak_nits.clamp(paper * 1.005, 10_000.0)
        } else {
            DEFAULT_PEAK_NITS.max(paper)
        };
        let clamp = |v: f32, lo: f32, hi: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        Self {
            paper_white_nits: paper,
            peak_nits: peak,
            exposure: clamp(self.exposure, 0.05, 8.0, 1.0),
            knee: clamp(self.knee, 0.3, 1.0, 0.9),
            shoulder: clamp(self.shoulder, 0.05, 2.0, DEFAULT_SHOULDER),
            toe: clamp(self.toe, -0.5, 1.0, 0.0),
            contrast: clamp(self.contrast, -1.0, 1.0, 0.0),
        }
    }

    /// scRGB unit -> SDR-normalised unit (`paper_white_nits` maps to 1.0).
    pub fn scale(&self) -> f32 {
        NITS_PER_SCRGB_UNIT / self.paper_white_nits * self.exposure
    }

    /// Highlight headroom in normalised units.
    pub fn peak_ratio(&self) -> f32 {
        (self.peak_nits / self.paper_white_nits).max(1.005)
    }

    /// Map one linear scRGB pixel to SDR **encoded** sRGB `[0, 1]`.
    pub fn encode(&self, c: LinearRgba) -> [f32; 3] {
        let s = self.scale();
        let linear = [c.r * s, c.g * s, c.b * s];
        let mapped = self.shoulder(linear);
        let mut out = [0f32; 3];
        for i in 0..3 {
            let mut e = srgb_oetf(mapped[i]);
            e = self.toe_curve(e);
            out[i] = self.contrast_curve(e);
        }
        out
    }

    /// Highlight rolloff in linear light. Identity at or below the knee.
    fn shoulder(&self, n: [f32; 3]) -> [f32; 3] {
        let m = n[0].max(n[1]).max(n[2]).max(0.0);
        if m <= self.knee || self.knee >= 1.0 {
            return [
                n[0].clamp(0.0, 1.0),
                n[1].clamp(0.0, 1.0),
                n[2].clamp(0.0, 1.0),
            ];
        }
        let tau = (self.peak_ratio() - self.knee).max(0.0) * self.shoulder;
        let mapped = if tau > 1e-6 {
            self.knee + (1.0 - self.knee) * (1.0 - E.powf(-(m - self.knee) / tau))
        } else {
            1.0
        };
        let gain = mapped / m;
        [
            (n[0] * gain).clamp(0.0, 1.0),
            (n[1] * gain).clamp(0.0, 1.0),
            (n[2] * gain).clamp(0.0, 1.0),
        ]
    }

    /// Encoded-domain shadow gamma below [`TOE_PIVOT`]; identity at `toe == 0`.
    ///
    /// A piecewise gamma keeps the curve monotone for both directions and is
    /// exactly the identity at the pivot (the slope steps once, like a knee).
    fn toe_curve(&self, e: f32) -> f32 {
        if self.toe == 0.0 || e >= TOE_PIVOT {
            return e;
        }
        // toe > 0 -> gamma > 1 -> darker shadows; toe < 0 -> lift.
        let gamma = 2f32.powf(2.0 * self.toe);
        let t = (e / TOE_PIVOT).clamp(0.0, 1.0);
        TOE_PIVOT * t.powf(gamma)
    }

    /// Encoded-domain contrast: blend toward `smoothstep` around mid-grey.
    fn contrast_curve(&self, e: f32) -> f32 {
        if self.contrast == 0.0 {
            return e;
        }
        let s = smoothstep(e);
        (e + self.contrast * (s - e)).clamp(0.0, 1.0)
    }

    /// [`Self::encode`] + quantisation; shared by the CPU fallback, the colour
    /// readout and the 8-bit PNG.
    pub fn to_srgb8(&self, c: LinearRgba) -> SdrRgba {
        let e = self.encode(c);
        let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        SdrRgba {
            r: q(e[0]),
            g: q(e[1]),
            b: q(e[2]),
            a: (c.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        }
    }
}

fn smoothstep(e: f32) -> f32 {
    let t = e.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Per-frame white point. `Bgra8Srgb` frames use [`ColorState::SDR`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorState {
    pub sdr_white_nits: f32,
    pub max_nits: f32,
    /// Nits represented by `1.0` in the captured FP16 signal.
    ///
    /// Windows scRGB uses 80 nits/unit. macOS extended-linear EDR uses SDR
    /// white (100 nits by our reference convention), so captured values must
    /// be normalised to scRGB before the existing tone map sees them.
    pub unit_nits: f32,
}

impl ColorState {
    /// Frame whose values are already SDR-normalised (`s == 1.0`).
    pub const SDR: Self = Self {
        sdr_white_nits: NITS_PER_SCRGB_UNIT,
        max_nits: NITS_PER_SCRGB_UNIT,
        unit_nits: NITS_PER_SCRGB_UNIT,
    };

    pub const fn new_hdr(sdr_white_nits: f32, max_nits: f32) -> Self {
        Self {
            sdr_white_nits,
            max_nits,
            unit_nits: NITS_PER_SCRGB_UNIT,
        }
    }

    /// HDR frame whose stored `1.0` is `unit_nits` (macOS EDR).
    pub const fn new_edr(sdr_white_nits: f32, max_nits: f32, unit_nits: f32) -> Self {
        Self {
            sdr_white_nits,
            max_nits,
            unit_nits: if unit_nits > 0.0 {
                unit_nits
            } else {
                NITS_PER_SCRGB_UNIT
            },
        }
    }

    /// Multiplier that converts stored FP16 samples to scRGB units.
    pub fn source_scale(&self) -> f32 {
        if self.unit_nits.is_finite() && self.unit_nits > 0.0 {
            self.unit_nits / NITS_PER_SCRGB_UNIT
        } else {
            1.0
        }
    }

    /// `s`: how many scRGB units one SDR white spans.
    pub fn sdr_scale(&self) -> f32 {
        (self.sdr_white_nits / NITS_PER_SCRGB_UNIT).max(1.0)
    }
}

pub fn srgb_eotf(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn srgb_oetf(c: f32) -> f32 {
    let c = c.max(0.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// App default HDR → SDR curve file inside the tone-map directory.
pub const APP_TONEMAP_FILE: &str = "app.json";

/// App-data root:
/// - `IRISPICK_CONFIG_DIR` when set and non-empty
/// - `%APPDATA%\IrisPick` on Windows
/// - `~/Library/Application Support/IrisPick` on macOS
/// - `$XDG_CONFIG_HOME/irispick` (fallback `~/.config/irispick`) on Linux/other Unix
///
/// The resolution lives here rather than in `iris-config::paths` because the
/// tonemap persistence below cannot depend on the config crate;
/// `iris_config::paths::app_data_dir` re-exposes this function.
pub fn app_data_dir() -> Option<PathBuf> {
    resolve_app_data_dir(
        std::env::var_os("IRISPICK_CONFIG_DIR"),
        std::env::var_os("APPDATA"),
        std::env::var_os("XDG_CONFIG_HOME"),
        home_env_dir(),
    )
}

fn resolve_app_data_dir(
    config_override: Option<std::ffi::OsString>,
    appdata: Option<std::ffi::OsString>,
    xdg_config_home: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(path) = config_override.filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    if let Some(path) = appdata.filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path).join("IrisPick"));
    }
    #[cfg(windows)]
    {
        let _ = (xdg_config_home, home);
        None
    }
    #[cfg(target_os = "macos")]
    {
        let _ = xdg_config_home;
        home.map(|home| home.join("Library/Application Support/IrisPick"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Some(xdg) = xdg_config_home.filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(xdg).join("irispick"));
        }
        home.map(|home| home.join(".config").join("irispick"))
    }
}

fn home_env_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    home.map(PathBuf::from)
}

/// `%APPDATA%\IrisPick\tonemap` (or `<IRISPICK_CONFIG_DIR>\tonemap`).
pub fn tonemap_dir() -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("tonemap"))
}

/// Path of the app default curve (`tonemap\app.json`).
pub fn app_tonemap_path() -> Option<PathBuf> {
    tonemap_dir().map(|dir| dir.join(APP_TONEMAP_FILE))
}

/// Create `tonemap\app.json` from the display-derived defaults when missing.
pub fn ensure_app_tonemap(color: &ColorState) -> Result<PathBuf, String> {
    let path = app_tonemap_path().ok_or_else(|| "no APPDATA/IRISPICK_CONFIG_DIR".to_string())?;
    ensure_app_tonemap_file(&path, color)?;
    Ok(path)
}

/// Ensure an explicit app curve file exists. Returns `true` when it was created.
pub fn ensure_app_tonemap_file(path: &std::path::Path, color: &ColorState) -> Result<bool, String> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| path_error("Create {path}: {err}", parent, e))?;
    }
    let settings = ToneMapSettings::for_frame(color);
    write_tone_map_file(path, &settings, Some(&settings))?;
    Ok(true)
}

/// Effective settings for a capture: display defaults, then the app curve
/// file, then `IRISPICK_TONEMAP_*` overrides.
pub fn load_app_tonemap(color: &ColorState) -> ToneMapSettings {
    merge_app_tonemap(ToneMapSettings::for_frame(color))
}

/// Merge the app curve file (and env overrides) onto `base`.
pub fn merge_app_tonemap(base: ToneMapSettings) -> ToneMapSettings {
    let mut settings = base;
    if let Some(path) = app_tonemap_path() {
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<ToneMapFile>(&bytes) {
                Ok(file) => settings = file.apply(base),
                Err(err) => log::warn!("tonemap: ignoring {}: {err}", path.display()),
            },
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                log::warn!("tonemap: cannot read {}: {err}", path.display());
            }
            Err(_) => {}
        }
    }
    apply_env(settings).sanitized()
}

/// Write the app default curve (`tonemap\app.json`).
///
/// `paper_white_nits` and `peak_nits` are display-derived; they are only
/// written when they differ from `color`'s defaults so the app curve keeps
/// tracking the display's current SDR white point (Windows HDR "SDR content
/// brightness", monitor switches, HDR toggles).
pub fn save_app_tonemap(settings: &ToneMapSettings, color: &ColorState) -> Result<PathBuf, String> {
    let dir = tonemap_dir().ok_or_else(|| "no APPDATA/IRISPICK_CONFIG_DIR".to_string())?;
    let path = dir.join(APP_TONEMAP_FILE);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let defaults = ToneMapSettings::for_frame(color);
    write_tone_map_file(&path, settings, Some(&defaults))?;
    Ok(path)
}

/// Build a safe file path for a user-supplied curve name inside `dir`.
///
/// Separators and Windows-reserved characters are dropped, leading/trailing
/// dots and spaces removed, `.json` appended, and the stem capped at 64 chars.
pub fn tone_map_path(dir: &std::path::Path, name: &str) -> Result<PathBuf, String> {
    let cleaned: String = name
        .trim()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        .collect();
    let stem: String = cleaned
        .trim()
        .trim_matches('.')
        .trim()
        .chars()
        .take(64)
        .collect();
    if stem.is_empty() {
        return Err(iris_i18n::t("Curve preset name cannot be empty").into());
    }
    let file = if stem.to_ascii_lowercase().ends_with(".json") {
        stem
    } else {
        format!("{stem}.json")
    };
    Ok(dir.join(file))
}

/// Save a curve under `name`; creates the directory when needed.
pub fn save_tone_map(name: &str, settings: &ToneMapSettings) -> Result<PathBuf, String> {
    let dir =
        tonemap_dir().ok_or_else(|| iris_i18n::t("No APPDATA/IRISPICK_CONFIG_DIR").to_string())?;
    save_tone_map_to(&dir, name, settings)
}

/// Same as [`save_tone_map`] with an explicit directory (tests, settings page).
pub fn save_tone_map_to(
    dir: &std::path::Path,
    name: &str,
    settings: &ToneMapSettings,
) -> Result<PathBuf, String> {
    let path = tone_map_path(dir, name)?;
    std::fs::create_dir_all(dir).map_err(|e| path_error("Create {path}: {err}", dir, e))?;
    write_settings_file(&path, settings)?;
    Ok(path)
}

/// Read a curve and merge it onto `base` (missing fields keep `base`).
pub fn load_tone_map(
    path: &std::path::Path,
    base: ToneMapSettings,
) -> Result<ToneMapSettings, String> {
    let bytes = std::fs::read(path).map_err(|e| path_error("Read {path}: {err}", path, e))?;
    let file: ToneMapFile =
        serde_json::from_slice(&bytes).map_err(|e| path_error("Parse {path}: {err}", path, e))?;
    Ok(file.apply(base).sanitized())
}

/// Enumerate `*.json` curve files in `dir`, sorted by file name.
pub fn list_tone_maps_in(dir: &std::path::Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = read
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        })
        .collect();
    paths.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    paths
}

/// Curves in the app tone-map directory (empty when it does not exist).
pub fn list_tone_maps() -> Vec<PathBuf> {
    tonemap_dir()
        .map(|dir| list_tone_maps_in(&dir))
        .unwrap_or_default()
}

fn write_settings_file(path: &std::path::Path, settings: &ToneMapSettings) -> Result<(), String> {
    write_tone_map_file(path, settings, None)
}

/// Serialize a tone-map curve. With `display_defaults`, display-derived fields
/// equal to those defaults are omitted so the file does not freeze them.
fn write_tone_map_file(
    path: &std::path::Path,
    settings: &ToneMapSettings,
    display_defaults: Option<&ToneMapSettings>,
) -> Result<(), String> {
    #[derive(serde::Serialize)]
    struct File {
        #[serde(skip_serializing_if = "Option::is_none")]
        paper_white_nits: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        peak_nits: Option<f32>,
        exposure: f32,
        knee: f32,
        shoulder: f32,
        toe: f32,
        contrast: f32,
    }
    let keep = |value: f32, default: f32| -> Option<f32> {
        ((value - default).abs() > 1e-3).then_some(value)
    };
    let (paper_white_nits, peak_nits) = match display_defaults {
        Some(defaults) => (
            keep(settings.paper_white_nits, defaults.paper_white_nits),
            keep(settings.peak_nits, defaults.peak_nits),
        ),
        None => (Some(settings.paper_white_nits), Some(settings.peak_nits)),
    };
    let data = serde_json::to_vec_pretty(&File {
        paper_white_nits,
        peak_nits,
        exposure: settings.exposure,
        knee: settings.knee,
        shoulder: settings.shoulder,
        toe: settings.toe,
        contrast: settings.contrast,
    })
    .map_err(|e| iris_i18n::tf("Serialize: {err}", &[("err", &e.to_string())]))?;
    std::fs::write(path, data).map_err(|e| path_error("Write {path}: {err}", path, e))
}

fn path_error(key: &'static str, path: &std::path::Path, err: impl std::fmt::Display) -> String {
    iris_i18n::tf(
        key,
        &[
            ("path", &path.display().to_string()),
            ("err", &err.to_string()),
        ],
    )
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct ToneMapFile {
    paper_white_nits: Option<f32>,
    peak_nits: Option<f32>,
    exposure: Option<f32>,
    knee: Option<f32>,
    shoulder: Option<f32>,
    toe: Option<f32>,
    contrast: Option<f32>,
}

impl ToneMapFile {
    fn apply(self, mut settings: ToneMapSettings) -> ToneMapSettings {
        // Older builds baked the display-derived white point and peak into
        // `app.json`. The two auto-generated pairs were 203/1000
        // (`ToneMapSettings::default`) and 80/1000 (an SDR display). When the
        // current display reports a different white point, treat that pair as
        // unset so the display default wins instead of pinning stale values.
        let legacy_baked = matches!(
            (self.paper_white_nits, self.peak_nits),
            (Some(paper), Some(peak))
                if ((paper - DEFAULT_PAPER_WHITE_NITS).abs() < 1e-3
                    || (paper - NITS_PER_SCRGB_UNIT).abs() < 1e-3)
                    && (peak - DEFAULT_PEAK_NITS).abs() < 1e-3
        ) && (settings.paper_white_nits - DEFAULT_PAPER_WHITE_NITS).abs() > 1e-3
            && (settings.paper_white_nits - NITS_PER_SCRGB_UNIT).abs() > 1e-3;
        let paper_white_nits = if legacy_baked {
            None
        } else {
            self.paper_white_nits
        };
        let peak_nits = if legacy_baked { None } else { self.peak_nits };
        let pairs: [(&Option<f32>, &mut f32); 7] = [
            (&paper_white_nits, &mut settings.paper_white_nits),
            (&peak_nits, &mut settings.peak_nits),
            (&self.exposure, &mut settings.exposure),
            (&self.knee, &mut settings.knee),
            (&self.shoulder, &mut settings.shoulder),
            (&self.toe, &mut settings.toe),
            (&self.contrast, &mut settings.contrast),
        ];
        for (src, dst) in pairs {
            if let Some(v) = src {
                *dst = *v;
            }
        }
        settings
    }
}

fn apply_env(mut settings: ToneMapSettings) -> ToneMapSettings {
    let fields: [(&str, &mut f32); 7] = [
        (
            "IRISPICK_TONEMAP_PAPER_WHITE",
            &mut settings.paper_white_nits,
        ),
        ("IRISPICK_TONEMAP_PEAK", &mut settings.peak_nits),
        ("IRISPICK_TONEMAP_EXPOSURE", &mut settings.exposure),
        ("IRISPICK_TONEMAP_KNEE", &mut settings.knee),
        ("IRISPICK_TONEMAP_SHOULDER", &mut settings.shoulder),
        ("IRISPICK_TONEMAP_TOE", &mut settings.toe),
        ("IRISPICK_TONEMAP_CONTRAST", &mut settings.contrast),
    ];
    for (name, dst) in fields {
        if let Some(v) = env_f32(name) {
            *dst = v;
        }
    }
    settings
}

fn env_f32(name: &str) -> Option<f32> {
    let raw = std::env::var(name).ok()?;
    match raw.trim().parse::<f32>() {
        Ok(v) => Some(v),
        Err(_) => {
            log::warn!("tonemap: {name}={raw} is not a number");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    fn default_for(paper: f32, peak: f32) -> ToneMapSettings {
        ToneMapSettings {
            paper_white_nits: paper,
            peak_nits: peak,
            ..ToneMapSettings::default()
        }
    }

    #[test]
    fn srgb_roundtrip() {
        for v in [0.0, 0.040_45, 0.5, 1.0] {
            let lin = srgb_eotf(v);
            assert!(close(srgb_oetf(lin), v, 1e-6), "v={v}");
        }
    }

    #[test]
    fn sdr_desktop_is_identity() {
        // paper white == 80 nits == 1 scRGB unit; default curves are off.
        let settings = ToneMapSettings {
            paper_white_nits: NITS_PER_SCRGB_UNIT,
            ..ToneMapSettings::default()
        };
        assert_eq!(settings.scale(), 1.0);
        for v in [0.0, 0.18, 0.5, 0.9, 1.0] {
            let e = settings.encode(LinearRgba::opaque(v, v, v));
            assert!(close(e[0], srgb_oetf(v), 1e-6), "v={v} -> {e:?}");
        }
        assert_eq!(
            settings.to_srgb8(LinearRgba::opaque(1.0, 1.0, 1.0)),
            SdrRgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255
            }
        );
    }

    #[test]
    fn paper_white_maps_to_white() {
        let settings = default_for(200.0, 800.0);
        // 200-nit SDR white in scRGB = 2.5.
        assert_eq!(
            settings.to_srgb8(LinearRgba::opaque(2.5, 2.5, 2.5)),
            SdrRgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255
            }
        );
        // Half of paper white stays the linear midpoint.
        let mid = settings.encode(LinearRgba::opaque(1.25, 1.25, 1.25));
        assert!(close(mid[0], srgb_oetf(0.5), 1e-6));
    }

    #[test]
    fn knee_is_identity_and_shoulder_is_monotone() {
        let settings = ToneMapSettings {
            knee: 0.9,
            ..default_for(200.0, 800.0)
        };
        let s = settings.scale();
        let f = |xn: f32| settings.encode(LinearRgba::opaque(xn / s, xn / s, xn / s))[0];

        for xn in [0.0, 0.18, 0.5, 0.9] {
            assert!(close(f(xn), srgb_oetf(xn), 1e-6), "xn={xn}");
        }
        // Peak lands just short of white but keeps headroom separation.
        let peak = f(settings.peak_ratio());
        assert!(peak > srgb_oetf(0.9) && peak < 1.0, "peak={peak}");
        // Enabling the shoulder costs a little paper-white level.
        assert!(f(1.0) < 1.0, "paper white must move below #FFFFFF");

        let mut prev = 0.0;
        for i in 0..=500 {
            let x = i as f32 * 0.02;
            let y = f(x);
            assert!(y >= prev - 1e-6, "not monotone at {x}");
            assert!(y <= 1.0);
            prev = y;
        }
    }

    #[test]
    fn disabling_the_knee_clips_at_paper_white() {
        let settings = ToneMapSettings {
            knee: 1.0,
            ..default_for(200.0, 800.0)
        };
        let s = settings.scale();
        let hot = settings.encode(LinearRgba::opaque(8.0 / s, 8.0 / s, 8.0 / s));
        assert!(close(hot[0], 1.0, 1e-6), "hot={hot:?}");
        let mid = settings.encode(LinearRgba::opaque(1.25, 1.25, 1.25));
        assert!(close(mid[0], srgb_oetf(0.5), 1e-6));
    }

    #[test]
    fn softer_shoulder_keeps_more_highlight_separation() {
        let hard = ToneMapSettings {
            knee: 0.9,
            shoulder: 0.1,
            ..default_for(200.0, 800.0)
        };
        let soft = ToneMapSettings {
            knee: 0.9,
            shoulder: 1.5,
            ..default_for(200.0, 800.0)
        };
        let s = hard.scale();
        // A value halfway into the headroom range.
        let x = (hard.knee + hard.peak_ratio()) * 0.5 / s;
        let h = hard.encode(LinearRgba::opaque(x, x, x))[0];
        let l = soft.encode(LinearRgba::opaque(x, x, x))[0];
        // A longer shoulder keeps the same input further from white.
        assert!(l < h, "hard={h} soft={l}");
    }

    #[test]
    fn toe_moves_only_the_shadows() {
        let neutral = default_for(200.0, 800.0);
        let crush = ToneMapSettings {
            toe: 0.6,
            ..neutral
        };
        let lift = ToneMapSettings {
            toe: -0.6,
            ..neutral
        };
        let v = |s: &ToneMapSettings, x: f32| s.encode(LinearRgba::opaque(x, x, x))[0];
        // 5% scRGB is a dark grey well below the toe pivot.
        let dark = 0.05;
        let n = v(&neutral, dark);
        assert!(v(&crush, dark) < n - 0.01, "toe should crush");
        assert!(v(&lift, dark) > n + 0.01, "negative toe should lift");
        // Above the pivot the toe is a no-op.
        let bright = 1.0;
        assert!(close(v(&crush, bright), v(&neutral, bright), 1e-6));
        // Monotone in both directions.
        for settings in [crush, lift] {
            let mut prev = 0.0;
            for i in 0..=200 {
                let x = i as f32 * 0.01;
                let y = v(&settings, x);
                assert!(y >= prev - 1e-6);
                prev = y;
            }
        }
    }

    #[test]
    fn contrast_is_an_s_curve_around_mid_grey() {
        let neutral = default_for(200.0, 800.0);
        let punchy = ToneMapSettings {
            contrast: 0.8,
            ..neutral
        };
        let flat = ToneMapSettings {
            contrast: -0.8,
            ..neutral
        };
        let v = |s: &ToneMapSettings, x: f32| s.encode(LinearRgba::opaque(x, x, x))[0];
        let (dark, bright) = (0.2, 0.8);
        assert!(v(&punchy, dark) < v(&neutral, dark));
        assert!(v(&punchy, bright) > v(&neutral, bright));
        assert!(v(&flat, dark) > v(&neutral, dark));
        assert!(v(&flat, bright) < v(&neutral, bright));
        // Endpoints stay put.
        for s in [punchy, flat] {
            assert!(close(v(&s, 0.0), 0.0, 1e-6));
            assert!(close(v(&s, 2.5), 1.0, 1e-6));
        }
    }

    #[test]
    fn exposure_scales_before_mapping() {
        let base = default_for(200.0, 800.0);
        let dim = ToneMapSettings {
            exposure: 0.5,
            ..base
        };
        let mid = LinearRgba::opaque(1.25, 1.25, 1.25);
        assert!(close(base.encode(mid)[0], srgb_oetf(0.5), 1e-6));
        assert!(close(dim.encode(mid)[0], srgb_oetf(0.25), 1e-6));
    }

    #[test]
    fn tone_map_roundtrip_and_name_sanitising() {
        let dir = std::env::temp_dir().join(format!("irispick-tonemap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = ToneMapSettings {
            paper_white_nits: 210.0,
            peak_nits: 700.0,
            exposure: 1.3,
            knee: 0.8,
            shoulder: 0.5,
            toe: 0.2,
            contrast: 0.4,
        };
        let path = save_tone_map_to(&dir, " my:shot? ", &settings).unwrap();
        assert_eq!(path.file_name().unwrap(), "myshot.json");
        let loaded = load_tone_map(&path, ToneMapSettings::default()).unwrap();
        assert_eq!(loaded, settings.sanitized());

        // Partial files merge onto the base settings.
        std::fs::write(&path, br#"{"contrast":0.25}"#).unwrap();
        let partial = load_tone_map(&path, ToneMapSettings::default()).unwrap();
        assert_eq!(partial.contrast, 0.25);
        assert_eq!(
            partial.paper_white_nits,
            ToneMapSettings::default().paper_white_nits
        );

        assert!(tone_map_path(&dir, "   ").is_err());
        assert!(tone_map_path(&dir, "...").is_err());
        assert_eq!(
            tone_map_path(&dir, "named.json").unwrap(),
            dir.join("named.json")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_curve_omits_display_defaults_and_tracks_display() {
        let dir = std::env::temp_dir().join(format!("irispick-appcurve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.json");
        let hdr = ColorState::new_hdr(240.0, 455.0);
        let other = ColorState::new_hdr(300.0, 800.0);
        assert!(ensure_app_tonemap_file(&path, &hdr).unwrap());
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("paper_white_nits"), "raw={raw}");
        assert!(!raw.contains("peak_nits"), "raw={raw}");
        // Same file on a display with a different SDR white uses that display.
        let loaded = load_tone_map(&path, ToneMapSettings::for_frame(&other)).unwrap();
        assert_eq!(loaded.paper_white_nits, 300.0);
        assert_eq!(loaded.peak_nits, 800.0);

        // Explicit overrides are still persisted and win over display defaults.
        let custom = ToneMapSettings {
            paper_white_nits: 200.0,
            peak_nits: 900.0,
            exposure: 1.1,
            ..ToneMapSettings::for_frame(&hdr)
        };
        write_tone_map_file(&path, &custom, Some(&ToneMapSettings::for_frame(&hdr))).unwrap();
        let loaded = load_tone_map(&path, ToneMapSettings::for_frame(&other)).unwrap();
        assert_eq!(loaded.paper_white_nits, 200.0);
        assert_eq!(loaded.peak_nits, 900.0);
        assert_eq!(loaded.exposure, 1.1);
        // A fresh nested directory is created automatically.
        let nested = dir.join("nested").join("dir").join("app.json");
        assert!(ensure_app_tonemap_file(&nested, &hdr).unwrap());
        assert!(nested.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_baked_app_curve_uses_display_defaults() {
        let dir = std::env::temp_dir().join(format!("irispick-legacycurve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.json");
        let display = ToneMapSettings::for_frame(&ColorState::new_hdr(240.0, 455.0));

        // Old auto-generated pairs: 203/1000 (default) and 80/1000 (SDR).
        for paper in [DEFAULT_PAPER_WHITE_NITS, NITS_PER_SCRGB_UNIT] {
            std::fs::write(
                &path,
                format!(
                    r#"{{"paper_white_nits":{paper},"peak_nits":{DEFAULT_PEAK_NITS},"exposure":1.0,"knee":1.0,"shoulder":0.33,"toe":0.0,"contrast":0.0}}"#
                ),
            )
            .unwrap();
            let loaded = load_tone_map(&path, display).unwrap();
            assert_eq!(loaded.paper_white_nits, 240.0, "paper={paper}");
            assert_eq!(loaded.peak_nits, 455.0, "paper={paper}");
        }

        // A real user override is kept.
        std::fs::write(
            &path,
            r#"{"paper_white_nits":200.0,"peak_nits":800.0,"exposure":1.0,"knee":1.0,"shoulder":0.33,"toe":0.0,"contrast":0.0}"#,
        )
        .unwrap();
        let loaded = load_tone_map(&path, display).unwrap();
        assert_eq!(loaded.paper_white_nits, 200.0);
        assert_eq!(loaded.peak_nits, 800.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lists_only_json_curve_files() {
        let dir = std::env::temp_dir().join(format!("irispick-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("zeta.json"), b"{}").unwrap();
        std::fs::write(dir.join("alpha.json"), b"{}").unwrap();
        std::fs::write(dir.join("note.txt"), b"x").unwrap();
        std::fs::create_dir_all(dir.join("nested.json")).unwrap();
        let names: Vec<String> = list_tone_maps_in(&dir)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["alpha.json", "zeta.json"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn defaults_follow_the_frame_white_point() {
        let sdr = ToneMapSettings::for_frame(&ColorState::new_hdr(200.0, 1_000.0));
        assert_eq!(sdr.paper_white_nits, 200.0);
        assert_eq!(sdr.peak_nits, 1_000.0);
        assert_eq!(sdr.knee, 1.0);
        assert_eq!(sdr.shoulder, DEFAULT_SHOULDER);
        assert_eq!(sdr.toe, 0.0);
        assert_eq!(sdr.contrast, 0.0);
        let fallback = ToneMapSettings::for_frame(&ColorState::new_hdr(480.0, 0.0));
        assert_eq!(fallback.paper_white_nits, 480.0);
        assert_eq!(fallback.peak_nits, DEFAULT_PEAK_NITS);
        let sanitized = ToneMapSettings {
            paper_white_nits: f32::NAN,
            peak_nits: 10.0,
            exposure: -1.0,
            knee: 3.0,
            shoulder: 0.0,
            toe: 5.0,
            contrast: -9.0,
        }
        .sanitized();
        assert_eq!(sanitized.paper_white_nits, DEFAULT_PAPER_WHITE_NITS);
        assert!(sanitized.peak_nits > sanitized.paper_white_nits);
        assert_eq!(sanitized.exposure, 0.05);
        assert_eq!(sanitized.knee, 1.0);
        assert_eq!(sanitized.shoulder, 0.05);
        assert_eq!(sanitized.toe, 1.0);
        assert_eq!(sanitized.contrast, -1.0);
    }

    #[test]
    fn app_data_dir_respects_override_and_platform_defaults() {
        let override_dir = resolve_app_data_dir(
            Some("/custom/irispick".into()),
            Some("/appdata".into()),
            Some("/xdg".into()),
            Some(PathBuf::from("/home/alice")),
        );
        assert_eq!(override_dir, Some(PathBuf::from("/custom/irispick")));

        let appdata_dir = resolve_app_data_dir(
            None,
            Some("/appdata".into()),
            Some("/xdg".into()),
            Some(PathBuf::from("/home/alice")),
        );
        assert_eq!(
            appdata_dir,
            Some(PathBuf::from("/appdata").join("IrisPick"))
        );

        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let xdg_dir = resolve_app_data_dir(
                None,
                None,
                Some("/xdg".into()),
                Some(PathBuf::from("/home/alice")),
            );
            assert_eq!(xdg_dir, Some(PathBuf::from("/xdg/irispick")));

            let fallback_dir = resolve_app_data_dir(
                None,
                None,
                Some("".into()),
                Some(PathBuf::from("/home/alice")),
            );
            assert_eq!(
                fallback_dir,
                Some(PathBuf::from("/home/alice/.config/irispick"))
            );
        }
    }
}
