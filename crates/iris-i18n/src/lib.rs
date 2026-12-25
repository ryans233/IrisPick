//! Interface translations for IrisPick.
//!
//! English source strings are the lookup keys. A language catalog maps those
//! keys to its own text; missing entries fall back to English automatically, so
//! a new language can be added incrementally:
//!
//! 1. add a variant to [`Language`] and its metadata;
//! 2. add a module with a `CATALOG: &[(&str, &str)]` table;
//! 3. register the module in [`lookup`].
//!
//! Format strings use named `{placeholder}` fields; use [`trf`]/[`tf`] so
//! translations keep the same placeholders regardless of word order.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

mod zh;

/// A supported interface language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Language {
    English = 0,
    SimplifiedChinese = 1,
}

impl Language {
    /// Every supported language, in selector order.
    pub const ALL: [Self; 2] = [Self::English, Self::SimplifiedChinese];

    /// Stable language code (also used by the settings file and env var).
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::SimplifiedChinese => "zh-CN",
        }
    }

    /// Language name shown in its own language.
    pub fn endonym(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::SimplifiedChinese => "简体中文",
        }
    }

    /// Map an OS locale tag (`en-US`, `zh_CN`, `zh-Hans-CN`, ...) to a
    /// supported language. Unsupported or traditional-Chinese-only locales
    /// return `None` so callers fall back to English.
    pub fn from_locale(tag: &str) -> Option<Self> {
        let normalized = tag.trim().to_ascii_lowercase().replace('_', "-");
        let mut parts = normalized.split('-').filter(|part| !part.is_empty());
        let primary = parts.next()?;
        match primary {
            "en" => Some(Self::English),
            "zh" => {
                let rest: Vec<&str> = parts.collect();
                let traditional = rest
                    .iter()
                    .any(|part| matches!(*part, "hant" | "tw" | "hk" | "mo" | "cht"));
                (!traditional).then_some(Self::SimplifiedChinese)
            }
            _ => None,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::SimplifiedChinese,
            _ => Self::English,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(Language::English as u8);

/// The language currently used by [`t`] / [`tf`].
pub fn current() -> Language {
    Language::from_u8(CURRENT.load(Ordering::Relaxed))
}

/// Switch the process-wide interface language.
pub fn set_language(language: Language) {
    CURRENT.store(language as u8, Ordering::Relaxed);
}

static ZH_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| zh::CATALOG.iter().copied().collect());

fn lookup(language: Language, key: &'static str) -> Option<&'static str> {
    match language {
        Language::English => None,
        Language::SimplifiedChinese => ZH_MAP.get(key).copied(),
    }
}

/// Translate `key` into `language`, falling back to the English key.
pub fn tr(language: Language, key: &'static str) -> &'static str {
    if language == Language::English {
        return key;
    }
    lookup(language, key).unwrap_or(key)
}

/// Translate `key` into the current language.
pub fn t(key: &'static str) -> &'static str {
    tr(current(), key)
}

/// Translate a template and substitute `{name}` placeholders from `args`.
pub fn trf(language: Language, key: &'static str, args: &[(&str, &str)]) -> String {
    interpolate(tr(language, key), args)
}

/// Translate a template into the current language and substitute placeholders.
pub fn tf(key: &'static str, args: &[(&str, &str)]) -> String {
    interpolate(t(key), args)
}

/// Replace `{name}` placeholders in `template` with the matching argument.
/// Unknown placeholders and unmatched braces are left untouched.
pub fn interpolate(template: &str, args: &[(&str, &str)]) -> String {
    if !template.contains('{') {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        let name = &after[..close];
        if let Some((_, value)) = args.iter().find(|(key, _)| *key == name) {
            out.push_str(value);
            rest = &after[close + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(template: &str) -> Vec<&str> {
        let mut names = Vec::new();
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                break;
            };
            names.push(&after[..close]);
            rest = &after[close + 1..];
        }
        names.sort_unstable();
        names
    }

    #[test]
    fn locale_matching_is_primary_language_first_and_hant_safe() {
        assert_eq!(Language::from_locale("en-US"), Some(Language::English));
        assert_eq!(Language::from_locale("EN_gb"), Some(Language::English));
        assert_eq!(
            Language::from_locale("zh-CN"),
            Some(Language::SimplifiedChinese)
        );
        assert_eq!(
            Language::from_locale("zh_CN"),
            Some(Language::SimplifiedChinese)
        );
        assert_eq!(
            Language::from_locale("zh-Hans-CN"),
            Some(Language::SimplifiedChinese)
        );
        assert_eq!(Language::from_locale("zh-Hant-TW"), None);
        assert_eq!(Language::from_locale("zh-TW"), None);
        assert_eq!(Language::from_locale("fr-FR"), None);
        assert_eq!(Language::from_locale(""), None);
    }

    #[test]
    fn translation_falls_back_to_english() {
        assert_eq!(tr(Language::English, "Save"), "Save");
        assert_eq!(tr(Language::SimplifiedChinese, "Save"), "保存");
        assert_eq!(
            tr(Language::SimplifiedChinese, "No such translation key"),
            "No such translation key"
        );
    }

    #[test]
    fn interpolation_keeps_unknown_placeholders() {
        assert_eq!(
            interpolate("Saved {path} ({missing})", &[("path", "/tmp/a.png")]),
            "Saved /tmp/a.png ({missing})"
        );
        assert_eq!(
            interpolate("No placeholders", &[("x", "1")]),
            "No placeholders"
        );
        assert_eq!(interpolate("{a}-{b}", &[("b", "2"), ("a", "1")]), "1-2");
        assert_eq!(interpolate("tail {", &[]), "tail {");
    }

    #[test]
    fn catalog_has_unique_keys_and_matching_placeholders() {
        let mut seen = std::collections::HashSet::new();
        for (key, value) in zh::CATALOG {
            assert!(seen.insert(*key), "duplicate catalog key: {key}");
            assert!(!key.is_empty() && !value.is_empty(), "empty catalog entry");
            let mut key_fields = placeholders(key);
            let mut value_fields = placeholders(value);
            key_fields.dedup();
            value_fields.dedup();
            assert_eq!(
                key_fields, value_fields,
                "placeholder mismatch for `{key}` -> `{value}`"
            );
        }
    }
}
