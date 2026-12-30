//! Update-check contracts shared by the app and the About window.
//!
//! Only pure logic lives here: the app fetches the GitHub release JSON and
//! passes it through [`release_status_from_json`]. Both sides share
//! [`UpdateStatus`] and [`UpdateStore`] so the About window can render progress
//! while the background check updates the store.

use std::cmp::Ordering;
use std::sync::{Arc, Mutex};

use serde::Deserialize;

/// Public releases page, used when a release has no `html_url`.
pub const RELEASES_URL: &str = "https://github.com/ryans233/IrisPick/releases";

/// GitHub's stable "latest release" endpoint (excludes drafts and prereleases).
pub const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/ryans233/IrisPick/releases/latest";

/// State of the updater as displayed by the About window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current: String,
        latest: String,
    },
    Available {
        current: String,
        version: String,
        url: String,
    },
    Failed {
        message: String,
    },
}

/// Latest known available release, kept visible while a recheck runs or
/// fails so a transient network error does not hide the release link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableRelease {
    pub version: String,
    pub url: String,
}

/// Consistent view of the updater state for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateSnapshot {
    pub status: UpdateStatus,
    pub available: Option<AvailableRelease>,
}

/// Cloneable handle shared between the background checker and the UI.
#[derive(Debug, Clone, Default)]
pub struct UpdateStore {
    state: Arc<Mutex<UpdateSnapshot>>,
}

impl UpdateStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read status and release link together under one lock.
    pub fn snapshot(&self) -> UpdateSnapshot {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set(&self, status: UpdateStatus) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match &status {
            UpdateStatus::Available { version, url, .. } => {
                state.available = Some(AvailableRelease {
                    version: version.clone(),
                    url: url.clone(),
                });
            }
            UpdateStatus::UpToDate { .. } => state.available = None,
            _ => {}
        }
        state.status = status;
    }

    /// Mark a check as running unless another one is already in flight.
    /// Returns `true` only for the caller that should spawn the check.
    pub fn begin_check(&self) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(state.status, UpdateStatus::Checking) {
            return false;
        }
        state.status = UpdateStatus::Checking;
        true
    }
}

/// Parsed release version: `major.minor.patch` with an optional `-prerelease`
/// suffix. Build metadata (`+...`) is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl Version {
    /// Accepts `1.2.3`, `v1.2.3`, `1.2.3-beta.1` and `1.2.3+build`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text
            .strip_prefix('v')
            .or_else(|| text.strip_prefix('V'))
            .unwrap_or(text);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre.to_string())),
            None => (text, None),
        };
        if pre.as_deref().is_some_and(str::is_empty) {
            return None;
        }
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| compare_pre(self.pre.as_deref(), other.pre.as_deref()))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_pre(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            let mut left = a.split('.');
            let mut right = b.split('.');
            loop {
                match (left.next(), right.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(a), Some(b)) => {
                        let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                            (Ok(a), Ok(b)) => a.cmp(&b),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => a.cmp(b),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                }
            }
        }
    }
}

/// Strip a leading `v` / `V` for display.
pub fn normalize_tag(tag: &str) -> String {
    let tag = tag.trim();
    tag.strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag)
        .to_string()
}

/// Compare two version strings; invalid versions never count as newer.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (Version::parse(latest), Version::parse(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

#[derive(Deserialize)]
struct ReleasePayload {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
}

/// Turn a GitHub `/releases/latest` response into an [`UpdateStatus`].
pub fn release_status_from_json(json: &str, current: &str) -> Result<UpdateStatus, String> {
    let current_version = Version::parse(current).ok_or_else(|| {
        iris_i18n::tf(
            "Invalid current version: {version}",
            &[("version", current)],
        )
    })?;
    let payload: ReleasePayload = serde_json::from_str(json).map_err(|err| {
        iris_i18n::tf(
            "Invalid release response: {err}",
            &[("err", &err.to_string())],
        )
    })?;
    let tag = payload.tag_name.trim();
    if tag.is_empty() {
        return Err(iris_i18n::t("GitHub release is missing a tag name").to_string());
    }
    let latest_version = Version::parse(tag)
        .ok_or_else(|| iris_i18n::tf("Unrecognized release tag: {tag}", &[("tag", tag)]))?;
    let latest = normalize_tag(tag);
    if latest_version > current_version {
        let url = if payload.html_url.trim().is_empty() {
            format!("{RELEASES_URL}/tag/{tag}")
        } else {
            payload.html_url.trim().to_string()
        };
        Ok(UpdateStatus::Available {
            current: current.to_string(),
            version: latest,
            url,
        })
    } else {
        Ok(UpdateStatus::UpToDate {
            current: current.to_string(),
            latest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_and_order_semantically() {
        let v = Version::parse("v1.2.3-beta.2+build.7").unwrap();
        assert_eq!((v.major, v.minor, v.patch), (1, 2, 3));
        assert_eq!(v.pre.as_deref(), Some("beta.2"));
        assert!(Version::parse("1.2").is_none());
        assert!(Version::parse("1.2.3.4").is_none());
        assert!(Version::parse("1.2.3-").is_none());
        assert!(Version::parse("nope").is_none());

        assert!(is_newer("v1.0.1", "1.0.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(!is_newer("1.0.0", "v1.0.0"));
        assert!(!is_newer("0.9.9", "1.0.0"));
        assert!(!is_newer("1.0.0-beta.1", "1.0.0"));
        assert!(is_newer("1.0.0", "1.0.0-beta.1"));
        assert!(is_newer("1.0.0-beta.2", "1.0.0-beta.1"));
        assert!(!is_newer("garbage", "1.0.0"));
    }

    #[test]
    fn release_status_detects_newer_versions_and_fallback_url() {
        let json = r#"{"tag_name":"v1.2.0","html_url":"https://github.com/ryans233/IrisPick/releases/tag/v1.2.0"}"#;
        assert_eq!(
            release_status_from_json(json, "1.0.0").unwrap(),
            UpdateStatus::Available {
                current: "1.0.0".into(),
                version: "1.2.0".into(),
                url: "https://github.com/ryans233/IrisPick/releases/tag/v1.2.0".into(),
            }
        );

        let fallback = release_status_from_json(r#"{"tag_name":"v1.2.0"}"#, "1.0.0").unwrap();
        assert_eq!(
            fallback,
            UpdateStatus::Available {
                current: "1.0.0".into(),
                version: "1.2.0".into(),
                url: format!("{RELEASES_URL}/tag/v1.2.0"),
            }
        );

        let same = release_status_from_json(r#"{"tag_name":"1.0.0"}"#, "1.0.0").unwrap();
        assert_eq!(
            same,
            UpdateStatus::UpToDate {
                current: "1.0.0".into(),
                latest: "1.0.0".into(),
            }
        );
    }

    #[test]
    fn release_status_rejects_malformed_payloads() {
        assert!(release_status_from_json("not json", "1.0.0").is_err());
        assert!(release_status_from_json(r#"{}"#, "1.0.0").is_err());
        assert!(release_status_from_json(r#"{"tag_name":"nightly"}"#, "1.0.0").is_err());
        assert!(release_status_from_json(r#"{"tag_name":"v1.0.1"}"#, "bad").is_err());
    }

    #[test]
    fn store_allows_only_one_in_flight_check() {
        let store = UpdateStore::new();
        assert_eq!(store.snapshot().status, UpdateStatus::Idle);
        assert!(store.begin_check());
        assert_eq!(store.snapshot().status, UpdateStatus::Checking);
        assert!(!store.begin_check());
        store.set(UpdateStatus::Failed {
            message: "offline".into(),
        });
        assert!(store.begin_check());
    }

    #[test]
    fn store_keeps_available_release_across_failed_recheck() {
        let store = UpdateStore::new();
        let available = UpdateStatus::Available {
            current: "1.0.0".into(),
            version: "1.2.0".into(),
            url: "https://example.test/release".into(),
        };
        store.set(available.clone());
        let expected = AvailableRelease {
            version: "1.2.0".into(),
            url: "https://example.test/release".into(),
        };
        assert_eq!(store.snapshot().available, Some(expected.clone()));
        assert!(store.begin_check());
        assert_eq!(store.snapshot().available, Some(expected.clone()));
        store.set(UpdateStatus::Failed {
            message: "offline".into(),
        });
        assert_eq!(store.snapshot().available, Some(expected));
        store.set(UpdateStatus::UpToDate {
            current: "1.2.0".into(),
            latest: "1.2.0".into(),
        });
        assert!(store.snapshot().available.is_none());
    }
}
