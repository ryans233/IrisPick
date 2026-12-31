//! Save policy shared by the overlay and pin UI.
//!
//! Save policy separates manual save (dialog), quick save (fixed path), auto
//! save (backup on selected actions) and their post-save actions. IrisPick
//! exposes these as plain data plus `apply` / `from_env`, so the settings page
//! binds fields and calls the same methods — no env parsing or template logic
//! belongs in the UI.
//!
//! Formats are PNG, JPEG, WebP, BMP and GIF (encoders live in
//! `iris-core::export`). `quality` applies to JPEG only; EXIF and video-only
//! recording options are intentionally absent.

use iris_core::export::SaveFormat;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::paths;

/// How to handle an existing file at the resolved save path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnConflict {
    /// `shot.png`, `shot_1.png`, `shot_2.png`, … default.
    #[default]
    Suffix,
    /// Replace the existing file.
    Overwrite,
}

impl OnConflict {
    /// Parse `suffix` / `overwrite`; invalid values keep the current policy.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "suffix" | "add" | "number" => Some(Self::Suffix),
            "overwrite" | "replace" => Some(Self::Overwrite),
            _ => None,
        }
    }
}

/// Which clipboard action follows a successful manual/quick save (one choice).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveAfter {
    /// No clipboard action (default).
    #[default]
    None,
    /// Put the saved file on the clipboard as a file drop.
    CopyFile,
    /// Put the saved path's text on the clipboard.
    CopyPath,
}

impl SaveAfter {
    /// Parse `none` / `file` / `path`; invalid values keep the current choice.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "none" | "off" => Some(Self::None),
            "file" | "copy_file" => Some(Self::CopyFile),
            "path" | "copy_path" => Some(Self::CopyPath),
            _ => None,
        }
    }
}

/// Screenshot operations that create an auto-save copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoSaveTriggers {
    /// Backup when copying the screenshot.
    pub copy: bool,
    /// Backup when pinning the screenshot selection.
    pub pin: bool,
    /// Backup after a successful manual or quick save.
    pub save: bool,
    /// Backup when starting OCR on the screenshot.
    pub ocr: bool,
}

impl Default for AutoSaveTriggers {
    fn default() -> Self {
        Self {
            copy: true,
            pin: true,
            save: true,
            ocr: true,
        }
    }
}

impl AutoSaveTriggers {
    /// All triggers on/off, or a comma-separated subset (`all`, `none`,
    /// `copy,pin,save,ocr`). Unknown names are ignored.
    pub fn parse(value: &str) -> Self {
        let value = value.trim().to_ascii_lowercase();
        if value == "all" {
            return Self::default();
        }
        let none = value.is_empty() || value == "none";
        Self {
            copy: !none && (value.contains("copy") || value.contains("all")),
            pin: !none && (value.contains("pin") || value.contains("all")),
            save: !none && (value.contains("save") || value.contains("all")),
            ocr: !none && (value.contains("ocr") || value.contains("all")),
        }
    }
}

/// Settings behind the 「保存」 page.
///
/// All fields are public, mutable, serializable and comparable so the settings
/// UI can present them, diff them against defaults and persist them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SaveSettings {
    /// File name used as the manual save dialog's default (variables allowed).
    pub manual_template: String,
    /// Full path for quick save — no dialog is shown.
    pub quick_path: String,
    /// Output format for manual saves (overlay dialog and pin saves).
    pub format: SaveFormat,
    /// Output format for quick saves, independent of `format`.
    pub quick_format: SaveFormat,
    /// Output format for auto-save backups, independent of `format`.
    pub auto_format: SaveFormat,
    /// Encoder quality (0–100); only JPEG uses it.
    pub quality: u8,
    /// Collision policy for quick and auto saves.
    pub on_conflict: OnConflict,
    /// Single post-save clipboard action.
    pub after: SaveAfter,
    /// Keep an independent backup copy on selected screenshot actions.
    pub auto_save: bool,
    /// Full path template for auto-save backups.
    pub auto_path: String,
    /// Which screenshot actions create a backup.
    pub auto_triggers: AutoSaveTriggers,
    /// Delete same-extension files older than N days after an auto-save;
    /// `None` disables cleanup. Use a dedicated backup directory.
    pub auto_cleanup_days: Option<u32>,
}

/// Deserialization shape that tolerates settings files written before quick
/// and auto saves had their own formats. Missing per-path formats inherit the
/// legacy shared `format` value.
#[derive(Deserialize)]
#[serde(default)]
struct SaveSettingsSerde {
    manual_template: String,
    quick_path: String,
    format: SaveFormat,
    quick_format: Option<SaveFormat>,
    auto_format: Option<SaveFormat>,
    quality: u8,
    on_conflict: OnConflict,
    after: SaveAfter,
    auto_save: bool,
    auto_path: String,
    auto_triggers: AutoSaveTriggers,
    auto_cleanup_days: Option<u32>,
}

impl Default for SaveSettingsSerde {
    fn default() -> Self {
        let settings = SaveSettings::default();
        Self {
            manual_template: settings.manual_template,
            quick_path: settings.quick_path,
            format: settings.format,
            quick_format: None,
            auto_format: None,
            quality: settings.quality,
            on_conflict: settings.on_conflict,
            after: settings.after,
            auto_save: settings.auto_save,
            auto_path: settings.auto_path,
            auto_triggers: settings.auto_triggers,
            auto_cleanup_days: settings.auto_cleanup_days,
        }
    }
}

impl<'de> Deserialize<'de> for SaveSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = SaveSettingsSerde::deserialize(deserializer)?;
        Ok(Self {
            manual_template: raw.manual_template,
            quick_path: raw.quick_path,
            format: raw.format,
            quick_format: raw.quick_format.unwrap_or(raw.format),
            auto_format: raw.auto_format.unwrap_or(raw.format),
            quality: raw.quality,
            on_conflict: raw.on_conflict,
            after: raw.after,
            auto_save: raw.auto_save,
            auto_path: raw.auto_path,
            auto_triggers: raw.auto_triggers,
            auto_cleanup_days: raw.auto_cleanup_days,
        })
    }
}

/// Values available to a template. `now` is injectable for UI previews/tests;
/// callers fill `local_offset_secs` from `WindowOps::local_utc_offset_secs()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveContext {
    /// Source window title for `%title%`.
    pub title: String,
    /// Source process name for `%process%`.
    pub process: String,
    /// Selection width for `%width%`.
    pub width: u32,
    /// Selection height for `%height%`.
    pub height: u32,
    /// Reference instant (UTC-based), used for both local and `Utc` tokens.
    pub now: SystemTime,
    /// Local seconds east of UTC, including the current DST offset.
    pub local_offset_secs: i32,
    /// OS-resolved IrisPick save directory; falls back to the pure path policy.
    pub pictures_dir: Option<PathBuf>,
}

impl Default for SaveContext {
    fn default() -> Self {
        Self {
            title: "IrisPick".into(),
            process: "IrisPick".into(),
            width: 0,
            height: 0,
            now: SystemTime::now(),
            // Callers override with WindowOps::local_utc_offset_secs().
            local_offset_secs: 0,
            pictures_dir: paths::pictures_dir(),
        }
    }
}

/// Env override for [`SaveSettings::manual_template`].
pub const ENV_MANUAL_TEMPLATE: &str = "IRISPICK_SAVE_NAME_TEMPLATE";
/// Env override for [`SaveSettings::quick_path`].
pub const ENV_QUICK_PATH: &str = "IRISPICK_SAVE_QUICK_PATH";
/// Env override for [`SaveSettings::on_conflict`].
pub const ENV_ON_CONFLICT: &str = "IRISPICK_SAVE_ON_CONFLICT";
/// Env override for [`SaveSettings::after`].
pub const ENV_AFTER: &str = "IRISPICK_SAVE_AFTER";
/// Env override for [`SaveSettings::format`].
pub const ENV_FORMAT: &str = "IRISPICK_SAVE_FORMAT";
/// Env override for [`SaveSettings::quick_format`].
pub const ENV_QUICK_FORMAT: &str = "IRISPICK_SAVE_QUICK_FORMAT";
/// Env override for [`SaveSettings::auto_format`].
pub const ENV_AUTO_FORMAT: &str = "IRISPICK_SAVE_AUTO_FORMAT";
/// Env override for [`SaveSettings::quality`].
pub const ENV_QUALITY: &str = "IRISPICK_SAVE_QUALITY";
/// Env override for [`SaveSettings::auto_save`].
pub const ENV_AUTO_SAVE: &str = "IRISPICK_SAVE_AUTO";
/// Env override for [`SaveSettings::auto_path`].
pub const ENV_AUTO_PATH: &str = "IRISPICK_SAVE_AUTO_PATH";
/// Env override for [`SaveSettings::auto_triggers`].
pub const ENV_AUTO_TRIGGERS: &str = "IRISPICK_SAVE_AUTO_TRIGGERS";
/// Env override for [`SaveSettings::auto_cleanup_days`].
pub const ENV_AUTO_CLEANUP_DAYS: &str = "IRISPICK_SAVE_AUTO_CLEANUP_DAYS";

impl Default for SaveSettings {
    fn default() -> Self {
        Self {
            manual_template: "IrisPick_$yyyy-MM-dd_HH-mm-ss$.png".into(),
            quick_path: "%IRISPICK_PICTURES%/IrisPick_$yyyy-MM-dd_HH-mm-ss$.png".into(),
            format: SaveFormat::Png,
            quick_format: SaveFormat::Png,
            auto_format: SaveFormat::Png,
            quality: 100,
            on_conflict: OnConflict::default(),
            after: SaveAfter::default(),
            auto_save: false,
            auto_path: "%IRISPICK_PICTURES%/AutoSave/IrisPick_$yyyy-MM-dd_HH-mm-ss$.png".into(),
            auto_triggers: AutoSaveTriggers::default(),
            auto_cleanup_days: None,
        }
    }
}

impl SaveSettings {
    /// Defaults with all `IRISPICK_SAVE_*` environment overrides applied.
    pub fn from_env() -> Self {
        let mut settings = Self::default();
        settings.apply_env();
        settings
    }

    pub fn apply_env(&mut self) {
        let vars: std::collections::BTreeMap<String, String> = std::env::vars().collect();
        // The legacy global format override applies first so per-path env
        // overrides win regardless of environment iteration order.
        if let Some(value) = vars.get(ENV_FORMAT) {
            self.apply(ENV_FORMAT, value);
        }
        for (key, value) in &vars {
            if key != ENV_FORMAT {
                self.apply(key, value);
            }
        }
    }

    /// Apply one `key=value` pair. Unknown keys and invalid values are ignored.
    pub fn apply(&mut self, key: &str, value: &str) {
        match key {
            ENV_MANUAL_TEMPLATE => {
                if !value.trim().is_empty() {
                    self.manual_template = value.into();
                }
            }
            ENV_QUICK_PATH => {
                if !value.trim().is_empty() {
                    self.quick_path = value.into();
                }
            }
            ENV_ON_CONFLICT => {
                if let Some(policy) = OnConflict::parse(value) {
                    self.on_conflict = policy;
                }
            }
            ENV_AFTER => {
                if let Some(after) = SaveAfter::parse(value) {
                    self.after = after;
                }
            }
            ENV_FORMAT => {
                if let Some(format) = SaveFormat::parse(value) {
                    self.set_format(format);
                    self.set_quick_format(format);
                    self.set_auto_format(format);
                }
            }
            ENV_QUICK_FORMAT => {
                if let Some(format) = SaveFormat::parse(value) {
                    self.set_quick_format(format);
                }
            }
            ENV_AUTO_FORMAT => {
                if let Some(format) = SaveFormat::parse(value) {
                    self.set_auto_format(format);
                }
            }
            ENV_QUALITY => {
                if let Ok(quality) = value.trim().parse::<u8>() {
                    self.quality = quality.min(100);
                }
            }
            ENV_AUTO_SAVE => self.auto_save = super::settings::truthy(value),
            ENV_AUTO_PATH => {
                if !value.trim().is_empty() {
                    self.auto_path = value.into();
                }
            }
            ENV_AUTO_TRIGGERS => self.auto_triggers = AutoSaveTriggers::parse(value),
            ENV_AUTO_CLEANUP_DAYS => match value.trim().parse::<u32>() {
                Ok(0) => self.auto_cleanup_days = None,
                Ok(days) if days <= 365 => self.auto_cleanup_days = Some(days),
                _ => {}
            },
            _ => {}
        }
    }

    /// Change the manual save format and retarget `manual_template`'s
    /// literal extension.
    pub fn set_format(&mut self, format: SaveFormat) {
        self.format = format;
        self.manual_template = retarget_extension(&self.manual_template, format.extension());
    }

    /// Change the quick save format and retarget `quick_path`'s literal
    /// extension.
    pub fn set_quick_format(&mut self, format: SaveFormat) {
        self.quick_format = format;
        self.quick_path = retarget_extension(&self.quick_path, format.extension());
    }

    /// Change the auto-save format and retarget `auto_path`'s literal
    /// extension.
    pub fn set_auto_format(&mut self, format: SaveFormat) {
        self.auto_format = format;
        self.auto_path = retarget_extension(&self.auto_path, format.extension());
    }

    /// Validate every template with a sample context. A settings page can call
    /// this before applying edits and show the returned error next to a field.
    pub fn validate(&self) -> Result<(), String> {
        let ctx = SaveContext::default();
        for (template, format) in [
            (&self.manual_template, self.format),
            (&self.quick_path, self.quick_format),
            (&self.auto_path, self.auto_format),
        ] {
            let expanded = expand(template, &ctx)?;
            check_extension(&expanded, format.extension())?;
        }
        Ok(())
    }
}

/// Expand `$time$` patterns and `%variables%` in a file name or path template.
///
/// `$$` and `%%` produce literal `$` and `%`. Unclosed delimiters and unknown
/// names are errors so a settings page can show them before saving.
pub fn expand(template: &str, ctx: &SaveContext) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while !rest.is_empty() {
        let ch = rest.chars().next().expect("non-empty");
        let tail = &rest[ch.len_utf8()..];
        match ch {
            '$' if tail.starts_with('$') => {
                out.push('$');
                rest = &tail[1..];
            }
            '%' if tail.starts_with('%') => {
                out.push('%');
                rest = &tail[1..];
            }
            '$' => {
                let end = tail
                    .find('$')
                    .ok_or_else(|| iris_i18n::t("Unclosed time format `$`"))?;
                out.push_str(&format_time(&tail[..end], ctx)?);
                rest = &tail[end + 1..];
            }
            '%' => {
                let end = tail
                    .find('%')
                    .ok_or_else(|| iris_i18n::t("Unclosed variable `%`"))?;
                out.push_str(&expand_variable(&tail[..end], ctx)?);
                rest = &tail[end + 1..];
            }
            _ => {
                out.push(ch);
                rest = tail;
            }
        }
    }
    if out.trim().is_empty() {
        return Err(iris_i18n::t("Template cannot be empty").into());
    }
    Ok(out)
}

/// Local date/time tuple: (year, month, day, hour, minute, second).
fn date_time(secs: i64) -> (i32, u32, u32, i64, i64, i64) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    (year, month, day, rem / 3_600, (rem % 3_600) / 60, rem % 60)
}

/// Longest-first: `yyyyUtc` must win over `yyyy`.
const TIME_TOKENS: &[(&str, bool)] = &[
    ("yyyyUtc", true),
    ("YYYYUtc", true),
    ("yyUtc", true),
    ("MMUtc", true),
    ("ddUtc", true),
    ("HHUtc", true),
    ("mmUtc", true),
    ("ssUtc", true),
    ("yyyy", false),
    ("YYYY", false),
    ("yy", false),
    ("MM", false),
    ("dd", false),
    ("HH", false),
    ("mm", false),
    ("ss", false),
];

fn format_time(pattern: &str, ctx: &SaveContext) -> Result<String, String> {
    let utc_secs = ctx
        .now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let local = date_time(utc_secs + i64::from(ctx.local_offset_secs));
    let utc = date_time(utc_secs);
    let mut out = String::with_capacity(pattern.len());
    let mut i = 0;
    while i < pattern.len() {
        let tail = &pattern[i..];
        let matched = TIME_TOKENS
            .iter()
            .find(|(token, _)| tail.starts_with(token));
        if let Some(&(token, is_utc)) = matched {
            let (year, month, day, hour, minute, second) = if is_utc { utc } else { local };
            let value = match token {
                "yyyy" | "yyyyUtc" | "YYYY" | "YYYYUtc" => format!("{year:04}"),
                "yy" | "yyUtc" => format!("{:02}", year.rem_euclid(100)),
                "MM" | "MMUtc" => format!("{month:02}"),
                "dd" | "ddUtc" => format!("{day:02}"),
                "HH" | "HHUtc" => format!("{hour:02}"),
                "mm" | "mmUtc" => format!("{minute:02}"),
                "ss" | "ssUtc" => format!("{second:02}"),
                _ => unreachable!("token table"),
            };
            out.push_str(&value);
            i += token.len();
            continue;
        }
        let byte = pattern.as_bytes()[i];
        if byte.is_ascii_alphanumeric() {
            let end = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .map_or(pattern.len(), |offset| i + offset);
            return Err(iris_i18n::tf(
                "Unknown time format `${pattern}$`",
                &[("pattern", &pattern[i..end])],
            ));
        }
        let ch = tail.chars().next().expect("non-empty");
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(out)
}

/// Days since 1970-01-01 → (year, month, day), UTC.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp as i32 + if mp < 10 { 3 } else { -9 };
    (y as i32 + i32::from(m <= 2), m as u32, d)
}

fn expand_variable(spec: &str, ctx: &SaveContext) -> Result<String, String> {
    let name_end = spec.find(['#', '!']).unwrap_or(spec.len());
    let name = &spec[..name_end];
    let modifiers = &spec[name_end..];
    let mut strip_extension = false;
    let mut truncate = None;
    let mut rest = modifiers;
    while !rest.is_empty() {
        match rest.chars().next().expect("non-empty") {
            '!' => {
                strip_extension = true;
                rest = &rest[1..];
            }
            '#' => {
                let digits = &rest[1..];
                let end = digits
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(digits.len());
                let count = digits[..end]
                    .parse::<usize>()
                    .map_err(|_| invalid_variable_modifier(spec))?;
                truncate = Some(count.max(1));
                rest = &digits[end..];
            }
            _ => return Err(invalid_variable_modifier(spec)),
        }
    }

    let elapsed = ctx.now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let home = paths::home_dir();
    let (value, is_name) = match name {
        "title" => (nonempty(&ctx.title, "IrisPick"), true),
        "process" => (nonempty(&ctx.process, "IrisPick"), true),
        "width" => (ctx.width.to_string(), false),
        "height" => (ctx.height.to_string(), false),
        "os" => (
            if cfg!(target_os = "macos") {
                "mac"
            } else {
                std::env::consts::OS
            }
            .into(),
            false,
        ),
        "uuid" => (random_uuid(false), false),
        "uuidv7" => (random_uuid(true), false),
        "timestampS" => (elapsed.as_secs().to_string(), false),
        "timestampMS" => (elapsed.as_millis().to_string(), false),
        "COMPUTERNAME" => (
            std::env::var("COMPUTERNAME")
                .or_else(|_| std::env::var("HOSTNAME"))
                .unwrap_or_else(|_| "unknown".into()),
            true,
        ),
        "USERNAME" => (
            std::env::var("USERNAME")
                .or_else(|_| std::env::var("USER"))
                .unwrap_or_else(|_| "unknown".into()),
            true,
        ),
        "MYDOCUMENTS" => (home_dir(home.as_deref(), "Documents")?, false),
        "MYDESKTOP" => (home_dir(home.as_deref(), "Desktop")?, false),
        "ONEDRIVE" => {
            let path = std::env::var_os("OneDrive")
                .or_else(|| std::env::var_os("OneDriveCommercial"))
                .map(PathBuf::from)
                .or_else(|| home.as_ref().map(|h| h.join("OneDrive")))
                .ok_or_else(|| iris_i18n::t("Variable `%ONEDRIVE%` cannot be resolved"))?;
            (path.to_string_lossy().into_owned(), false)
        }
        "IRISPICK_PICTURES" => (
            ctx.pictures_dir
                .clone()
                .or_else(paths::pictures_dir)
                .ok_or_else(|| iris_i18n::t("Variable `%IRISPICK_PICTURES%` cannot be resolved"))?
                .to_string_lossy()
                .into_owned(),
            false,
        ),
        _ => {
            return Err(iris_i18n::tf(
                "Unknown variable `%{name}%`",
                &[("name", name)],
            ));
        }
    };

    let mut value = value;
    if strip_extension {
        value = strip_file_extension(&value);
    }
    if let Some(count) = truncate {
        value = value.chars().take(count).collect();
    }
    Ok(if is_name {
        sanitize_component(&value)
    } else {
        value
    })
}

fn nonempty(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() {
        fallback.into()
    } else {
        value.into()
    }
}

fn invalid_variable_modifier(spec: &str) -> String {
    iris_i18n::tf("Invalid variable modifier `%{spec}%`", &[("spec", spec)])
}

fn home_dir(home: Option<&Path>, child: &str) -> Result<String, String> {
    home.map(|h| h.join(child).to_string_lossy().into_owned())
        .ok_or_else(|| iris_i18n::t("Cannot resolve user home directory").into())
}

fn strip_file_extension(value: &str) -> String {
    let separator = value.rfind(['/', '\\']).map_or(0, |i| i + 1);
    match value[separator..].rfind('.') {
        Some(dot) if dot > 0 => value[..separator + dot].into(),
        _ => value.into(),
    }
}

fn sanitize_component(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

static UUID_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Time-sortable (`v7`) or random-looking (`v4`) UUID without a new dependency.
fn random_uuid(v7: bool) -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seq = UUID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mix = |salt: u64| -> u64 {
        let mut x = elapsed.as_nanos() as u64
            ^ seq.rotate_left(17)
            ^ (std::process::id() as u64).rotate_left(41)
            ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x ^= x >> 30;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
        x
    };
    let mut b = [0u8; 16];
    if v7 {
        b[..6].copy_from_slice(&elapsed.as_secs().to_be_bytes()[2..]);
        b[6] = 0x70 | ((elapsed.subsec_nanos() >> 28) as u8 & 0x0F);
        b[7] = (elapsed.subsec_nanos() >> 20) as u8;
        b[8..].copy_from_slice(&mix(1).to_be_bytes());
        b[8] = 0x80 | (b[8] & 0x3F);
    } else {
        b[..8].copy_from_slice(&mix(2).to_be_bytes());
        b[8..16].copy_from_slice(&mix(3).to_be_bytes());
        b[6] = 0x40 | (b[6] & 0x0F);
        b[8] = 0x80 | (b[8] & 0x3F);
    }
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

fn check_extension(path: &str, expected: &str) -> Result<(), String> {
    let extension = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(iris_i18n::tf(
            "Save template must end with .{expected}",
            &[("expected", expected)],
        ))
    }
}

fn retarget_extension(template: &str, extension: &str) -> String {
    let Some((base, old)) = template.rsplit_once('.') else {
        return template.into();
    };
    if old.is_empty() || old.len() > 5 || !old.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return template.into();
    }
    format!("{base}.{extension}")
}

/// Resolve collisions before writing. `Suffix` keeps the extension intact.
pub fn resolve_on_conflict(path: PathBuf, policy: OnConflict) -> PathBuf {
    if policy == OnConflict::Overwrite || !path.exists() {
        return path;
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    for index in 1..=9_999 {
        let candidate = parent.join(format!("{stem}_{index}{extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    path
}
/// Expand `template`, resolve collisions, create the parent directory and
/// write already-encoded image bytes. Shared by overlay and pin saves so a
/// settings page previews exactly the path the app will use.
pub fn write_image(
    template: &str,
    ctx: &SaveContext,
    policy: OnConflict,
    bytes: &[u8],
    extension: &str,
) -> Result<PathBuf, String> {
    let expanded = expand(template, ctx)?;
    check_extension(&expanded, extension)?;
    let path = PathBuf::from(expanded.trim());
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent).map_err(|e| {
            iris_i18n::tf(
                "Create {path}: {err}",
                &[
                    ("path", &parent.display().to_string()),
                    ("err", &e.to_string()),
                ],
            )
        })?;
    }
    let path = resolve_on_conflict(path, policy);
    std::fs::write(&path, bytes)
        .map_err(|e| iris_i18n::tf("Write image: {err}", &[("err", &e.to_string())]))?;
    Ok(path)
}

/// Remove same-extension files older than `days` in one directory.
///
/// This is deliberately non-recursive and ignores file ownership: point auto
/// save at a dedicated backup folder (recommended for auto save).
pub fn cleanup_old(
    dir: &Path,
    days: u32,
    extension: &str,
    now: SystemTime,
) -> Result<usize, String> {
    let cutoff = now
        .checked_sub(Duration::from_secs(u64::from(days) * 86_400))
        .unwrap_or(UNIX_EPOCH);
    let mut removed = 0;
    for entry in std::fs::read_dir(dir).map_err(|e| {
        iris_i18n::tf(
            "Read auto-save directory: {err}",
            &[("err", &e.to_string())],
        )
    })? {
        let entry = entry
            .map_err(|e| iris_i18n::tf("Read auto-save file: {err}", &[("err", &e.to_string())]))?;
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        if !entry
            .path()
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.modified().is_ok_and(|modified| modified < cutoff)
            && std::fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> SaveContext {
        SaveContext {
            title: "项目/计划: v1".into(),
            process: "Editor.exe".into(),
            width: 1600,
            height: 900,
            now: UNIX_EPOCH + Duration::from_secs(1_763_296_625), // 2025-11-16 12:37:05 UTC
            local_offset_secs: 8 * 3_600,                         // UTC+8
            pictures_dir: paths::pictures_dir(),
        }
    }

    #[test]
    fn expands_time_and_escapes() {
        let out = expand("$yyyy-MM-dd_HH-mm-ss$ $$ %%", &ctx()).unwrap();
        assert_eq!(out, "2025-11-16_20-37-05 $ %");
        let utc = expand("$yyyyUtc-MMUtc-ddUtc_HHUtc-mmUtc-ssUtc$", &ctx()).unwrap();
        assert_eq!(utc, "2025-11-16_12-37-05");
        assert_eq!(expand("$yyyyUtc$", &ctx()).unwrap(), "2025");
        assert_eq!(expand("$YYYYUtc$", &ctx()).unwrap(), "2025");
        assert_eq!(expand("$yyUtc$", &ctx()).unwrap(), "25");
        assert!(expand("$bogus$", &ctx()).is_err());
        assert!(expand("$yyyy", &ctx()).is_err());
    }

    #[test]
    fn expands_variables_modifiers_and_sanitizes_names() {
        assert_eq!(expand("%title%", &ctx()).unwrap(), "项目-计划- v1");
        assert_eq!(expand("%title#4%", &ctx()).unwrap(), "项目-计");
        assert_eq!(expand("%process!%", &ctx()).unwrap(), "Editor");
        assert_eq!(expand("%process!#3%", &ctx()).unwrap(), "Edi");
        assert_eq!(expand("%width%x%height%", &ctx()).unwrap(), "1600x900");
        #[cfg(target_os = "linux")]
        assert_eq!(expand("%os%", &ctx()).unwrap(), "linux");
        #[cfg(target_os = "macos")]
        assert_eq!(expand("%os%", &ctx()).unwrap(), "mac");
        #[cfg(windows)]
        assert_eq!(expand("%os%", &ctx()).unwrap(), "windows");
        assert_eq!(expand("%timestampS%", &ctx()).unwrap(), "1763296625");
        assert_eq!(expand("%timestampMS%", &ctx()).unwrap(), "1763296625000");
        assert!(expand("%missing%", &ctx()).is_err());
        assert!(expand("%title#x%", &ctx()).is_err());
    }

    #[test]
    fn uuid_variables_have_expected_shape() {
        let a = expand("%uuid%", &ctx()).unwrap();
        let b = expand("%uuidv7%", &ctx()).unwrap();
        for (value, version) in [(a.as_str(), '4'), (b.as_str(), '7')] {
            assert_eq!(value.len(), 36);
            let chars: Vec<char> = value.chars().collect();
            assert_eq!(chars[8], '-');
            assert_eq!(chars[13], '-');
            assert_eq!(chars[18], '-');
            assert_eq!(chars[23], '-');
            assert_eq!(chars[14], version);
        }
        assert_ne!(
            expand("%uuidv7%", &ctx()).unwrap(),
            expand("%uuidv7%", &ctx()).unwrap()
        );
    }

    #[test]
    fn templates_are_validated() {
        let settings = SaveSettings::default();
        settings.validate().unwrap();
        let mut bad = settings.clone();
        bad.manual_template = "shot.jpg".into();
        assert!(bad.validate().is_err());
        bad.manual_template = "$broken".into();
        assert!(bad.validate().is_err());
        bad.manual_template = settings.manual_template.clone();
        bad.quick_format = SaveFormat::Jpeg;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn env_overrides_apply_and_validate_inputs() {
        let mut settings = SaveSettings::default();
        settings.apply(ENV_MANUAL_TEMPLATE, "资料_%title#4%_$yyyy$.png");
        settings.apply(ENV_ON_CONFLICT, "overwrite");
        settings.apply(ENV_AFTER, "path");
        settings.apply(ENV_AUTO_SAVE, "1");
        settings.apply(ENV_AUTO_TRIGGERS, "copy,pin");
        settings.apply(ENV_AUTO_CLEANUP_DAYS, "7");
        settings.apply(ENV_AUTO_CLEANUP_DAYS, "500");
        assert_eq!(settings.on_conflict, OnConflict::Overwrite);
        assert_eq!(settings.after, SaveAfter::CopyPath);
        assert!(settings.auto_save);
        assert!(settings.auto_triggers.copy && settings.auto_triggers.pin);
        assert!(!settings.auto_triggers.save && !settings.auto_triggers.ocr);
        assert_eq!(settings.auto_cleanup_days, Some(7));
        assert_eq!(
            expand(&settings.manual_template, &ctx()).unwrap(),
            "资料_项目-计_2025.png"
        );

        settings.apply(ENV_AUTO_TRIGGERS, "none");
        settings.apply(ENV_AFTER, "none");
        settings.apply(ENV_MANUAL_TEMPLATE, "");
        assert_eq!(
            settings.auto_triggers,
            AutoSaveTriggers {
                copy: false,
                pin: false,
                save: false,
                ocr: false
            }
        );
        assert_eq!(settings.after, SaveAfter::None);
        assert!(settings.manual_template.contains("资料"));
    }

    #[test]
    fn conflict_suffix_keeps_extension() {
        let dir = std::env::temp_dir().join(format!("iris-save-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("shot.png");
        for candidate in [&path, &dir.join("shot_1.png")] {
            let _ = std::fs::remove_file(candidate);
        }
        std::fs::write(&path, b"a").unwrap();
        assert_eq!(
            resolve_on_conflict(path.clone(), OnConflict::Suffix),
            dir.join("shot_1.png")
        );
        std::fs::write(dir.join("shot_1.png"), b"b").unwrap();
        assert_eq!(
            resolve_on_conflict(path.clone(), OnConflict::Suffix),
            dir.join("shot_2.png")
        );
        assert_eq!(
            resolve_on_conflict(path.clone(), OnConflict::Overwrite),
            path
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_only_removes_matching_extension() {
        let dir = std::env::temp_dir().join(format!("iris-cleanup-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let first = dir.join("old.png");
        let second = dir.join("another.png");
        let other = dir.join("keep.jpg");
        for path in [&first, &second, &other] {
            let _ = std::fs::remove_file(path);
            std::fs::write(path, b"x").unwrap();
        }
        // Files just written are "old" relative to a future clock, so no
        // platform-specific mtime manipulation is needed in this test.
        let future = SystemTime::now() + Duration::from_secs(30 * 86_400);
        let removed = cleanup_old(&dir, 7, "png", future).unwrap();
        assert_eq!(removed, 2);
        assert!(!first.exists() && !second.exists());
        assert!(other.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn write_png_creates_dirs_and_suffixes() {
        let dir = std::env::temp_dir().join(format!("iris-write-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let template = format!("{}/shot.png", dir.join("nested").display());
        let ctx = ctx();
        let first = write_image(&template, &ctx, OnConflict::Suffix, b"first", "png").unwrap();
        let second = write_image(&template, &ctx, OnConflict::Suffix, b"second", "png").unwrap();
        assert_eq!(first, dir.join("nested").join("shot.png"));
        assert_eq!(second, dir.join("nested").join("shot_1.png"));
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
        let overwritten =
            write_image(&template, &ctx, OnConflict::Overwrite, b"third", "png").unwrap();
        assert_eq!(overwritten, first);
        assert_eq!(std::fs::read(&first).unwrap(), b"third");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn save_after_is_one_choice() {
        let mut settings = SaveSettings::default();
        assert_eq!(settings.after, SaveAfter::None);
        settings.apply(ENV_AFTER, "file");
        assert_eq!(settings.after, SaveAfter::CopyFile);
        settings.apply(ENV_AFTER, "path");
        assert_eq!(settings.after, SaveAfter::CopyPath);
        settings.apply(ENV_AFTER, "bogus");
        assert_eq!(settings.after, SaveAfter::CopyPath);
        settings.apply(ENV_AFTER, "none");
        assert_eq!(settings.after, SaveAfter::None);
    }
    #[test]
    fn format_overrides_retarget_template_extensions() {
        let mut settings = SaveSettings::default();
        settings.apply(ENV_FORMAT, "jpg");
        settings.apply(ENV_QUALITY, "250");
        assert_eq!(settings.format, SaveFormat::Jpeg);
        assert_eq!(settings.quick_format, SaveFormat::Jpeg);
        assert_eq!(settings.auto_format, SaveFormat::Jpeg);
        assert_eq!(settings.quality, 100);
        assert!(settings.manual_template.ends_with(".jpg"));
        assert!(settings.quick_path.ends_with(".jpg"));
        assert!(settings.auto_path.ends_with(".jpg"));
        settings.validate().unwrap();

        settings.apply(ENV_QUICK_FORMAT, "webp");
        assert_eq!(settings.quick_format, SaveFormat::Webp);
        assert!(settings.quick_path.ends_with(".webp"));
        assert!(settings.manual_template.ends_with(".jpg"));
        assert!(settings.auto_path.ends_with(".jpg"));
        settings.apply(ENV_AUTO_FORMAT, "gif");
        assert_eq!(settings.auto_format, SaveFormat::Gif);
        assert!(settings.auto_path.ends_with(".gif"));
        assert!(settings.quick_path.ends_with(".webp"));
        settings.validate().unwrap();

        settings.apply(ENV_FORMAT, "bmp");
        assert_eq!(settings.format, SaveFormat::Bmp);
        assert!(settings.manual_template.ends_with(".bmp"));
        settings.apply(ENV_FORMAT, "bogus");
        assert_eq!(settings.format, SaveFormat::Bmp);
    }

    #[test]
    fn per_path_format_setters_only_retarget_their_template() {
        let mut settings = SaveSettings::default();
        settings.set_quick_format(SaveFormat::Jpeg);
        assert_eq!(settings.quick_format, SaveFormat::Jpeg);
        assert!(settings.quick_path.ends_with(".jpg"));
        assert!(settings.manual_template.ends_with(".png"));
        assert!(settings.auto_path.ends_with(".png"));

        settings.set_auto_format(SaveFormat::Webp);
        assert_eq!(settings.auto_format, SaveFormat::Webp);
        assert!(settings.auto_path.ends_with(".webp"));
        assert!(settings.quick_path.ends_with(".jpg"));

        settings.set_format(SaveFormat::Gif);
        assert_eq!(settings.format, SaveFormat::Gif);
        assert!(settings.manual_template.ends_with(".gif"));
        assert!(settings.quick_path.ends_with(".jpg"));
        assert!(settings.auto_path.ends_with(".webp"));
        settings.validate().unwrap();
    }

    #[test]
    fn legacy_settings_inherit_shared_format_for_quick_and_auto() {
        let json = r#"{
            "manual_template": "shot.jpg",
            "quick_path": "quick.jpg",
            "format": "jpeg",
            "auto_path": "auto.jpg"
        }"#;
        let settings: SaveSettings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.format, SaveFormat::Jpeg);
        assert_eq!(settings.quick_format, SaveFormat::Jpeg);
        assert_eq!(settings.auto_format, SaveFormat::Jpeg);
        settings.validate().unwrap();

        let json = r#"{"format":"jpeg","quick_format":"png"}"#;
        let settings: SaveSettings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.quick_format, SaveFormat::Png);
        assert_eq!(settings.auto_format, SaveFormat::Jpeg);
    }
    #[test]
    fn pictures_dir_context_overrides_fallback() {
        let mut context = ctx();
        context.pictures_dir = Some(PathBuf::from("D:/Pictures/IrisPick"));
        assert_eq!(
            expand("%IRISPICK_PICTURES%/shot.png", &context).unwrap(),
            "D:/Pictures/IrisPick/shot.png"
        );
    }
}
