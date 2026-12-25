//! Interface language preference.
//!
//! `System` follows the OS language and falls back to English when IrisPick
//! does not support it; the explicit variants override that choice.

use iris_i18n::Language;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LanguageSetting {
    #[default]
    System,
    English,
    SimplifiedChinese,
}

impl LanguageSetting {
    pub const ALL: [Self; 3] = [Self::System, Self::English, Self::SimplifiedChinese];

    pub fn code(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::English => Language::English.code(),
            Self::SimplifiedChinese => Language::SimplifiedChinese.code(),
        }
    }

    /// Parse a setting, environment override or file value. Invalid values
    /// return `None` so callers can keep the previous/default setting.
    pub fn parse(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        let lower = trimmed.to_ascii_lowercase();
        if matches!(lower.as_str(), "system" | "auto" | "default") {
            return Some(Self::System);
        }
        if lower == "english" {
            return Some(Self::English);
        }
        if matches!(
            lower.as_str(),
            "chinese" | "simplified-chinese" | "中文" | "简体中文"
        ) {
            return Some(Self::SimplifiedChinese);
        }
        Language::from_locale(trimmed).map(Self::from_language)
    }

    fn from_language(language: Language) -> Self {
        match language {
            Language::English => Self::English,
            Language::SimplifiedChinese => Self::SimplifiedChinese,
        }
    }

    /// Resolve the effective language, given the OS locale tag when known.
    pub fn resolve(self, system_locale: Option<&str>) -> Language {
        match self {
            Self::System => system_locale
                .and_then(Language::from_locale)
                .unwrap_or(Language::English),
            Self::English => Language::English,
            Self::SimplifiedChinese => Language::SimplifiedChinese,
        }
    }

    /// Label for the settings selector (endonyms stay in their own language).
    pub fn label(self) -> &'static str {
        match self {
            Self::System => iris_i18n::t("System (follow OS)"),
            Self::English => Language::English.endonym(),
            Self::SimplifiedChinese => Language::SimplifiedChinese.endonym(),
        }
    }
}

impl Serialize for LanguageSetting {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for LanguageSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Ok(Self::parse(&value).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_env_values_and_serializes_stable_codes() {
        for (value, expected) in [
            ("system", LanguageSetting::System),
            ("auto", LanguageSetting::System),
            ("en", LanguageSetting::English),
            ("EN-US", LanguageSetting::English),
            ("english", LanguageSetting::English),
            ("zh-CN", LanguageSetting::SimplifiedChinese),
            ("zh_CN", LanguageSetting::SimplifiedChinese),
            ("zh-Hans", LanguageSetting::SimplifiedChinese),
            ("中文", LanguageSetting::SimplifiedChinese),
        ] {
            assert_eq!(
                LanguageSetting::parse(value),
                Some(expected),
                "value {value}"
            );
        }
        assert_eq!(LanguageSetting::parse("zh-Hant"), None);
        assert_eq!(LanguageSetting::parse("fr"), None);
        assert_eq!(LanguageSetting::parse(""), None);
        assert_eq!(LanguageSetting::System.code(), "system");
        assert_eq!(LanguageSetting::English.code(), "en");
        assert_eq!(LanguageSetting::SimplifiedChinese.code(), "zh-CN");
    }

    #[test]
    fn system_preference_falls_back_to_english() {
        assert_eq!(
            LanguageSetting::System.resolve(Some("zh-Hans-CN")),
            Language::SimplifiedChinese
        );
        assert_eq!(
            LanguageSetting::System.resolve(Some("en-US")),
            Language::English
        );
        assert_eq!(
            LanguageSetting::System.resolve(Some("fr-FR")),
            Language::English
        );
        assert_eq!(LanguageSetting::System.resolve(None), Language::English);
        assert_eq!(
            LanguageSetting::SimplifiedChinese.resolve(Some("en-US")),
            Language::SimplifiedChinese
        );
        assert_eq!(
            LanguageSetting::English.resolve(Some("zh-CN")),
            Language::English
        );
    }

    #[test]
    fn serde_roundtrip_uses_codes_and_defaults_unknown() {
        for setting in LanguageSetting::ALL {
            let json = serde_json::to_string(&setting).unwrap();
            assert_eq!(json, format!("\"{}\"", setting.code()));
            let back: LanguageSetting = serde_json::from_str(&json).unwrap();
            assert_eq!(back, setting);
        }
        let unknown: LanguageSetting = serde_json::from_str("\"xx\"").unwrap();
        assert_eq!(unknown, LanguageSetting::System);
    }
}
