//! Flatpak sandbox detection and shared runtime directory selection.

use std::path::PathBuf;

const FLATPAK_INFO_PATH: &str = "/.flatpak-info";

fn parse_flatpak_app_id(info: &str) -> Option<String> {
    let mut in_application = false;
    for raw in info.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_application = line == "[Application]";
            continue;
        }
        if !in_application {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "name" {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

/// Flatpak application ID when running inside a Flatpak sandbox.
pub(crate) fn flatpak_app_id() -> Option<String> {
    let info = std::fs::read_to_string(FLATPAK_INFO_PATH).ok()?;
    parse_flatpak_app_id(&info)
}

fn runtime_dir_for(runtime: PathBuf, flatpak_app_id: Option<&str>) -> PathBuf {
    match flatpak_app_id {
        // Flatpak gives each invocation a private XDG_RUNTIME_DIR; the
        // per-app subdirectory is shared with other instances and visible to
        // host processes such as KWin.
        Some(app_id) => runtime.join("app").join(app_id),
        None => runtime,
    }
}

/// Runtime directory shared by instances of the app, and visible to host
/// desktop services when the app is sandboxed.
pub(crate) fn runtime_dir() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)?;
    if !runtime.is_absolute() {
        return None;
    }
    let app_id = flatpak_app_id();
    Some(runtime_dir_for(runtime, app_id.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flatpak_application_id() {
        assert_eq!(
            parse_flatpak_app_id(
                "[Application]\nname=io.github.irispick.IrisPick\nruntime=org.freedesktop.Platform\n"
            ),
            Some("io.github.irispick.IrisPick".to_owned())
        );
        assert_eq!(parse_flatpak_app_id("[Instance]\nname=ignored\n"), None);
        assert_eq!(parse_flatpak_app_id("name=before-section\n"), None);
        assert_eq!(parse_flatpak_app_id("[Application]\nname=\n"), None);
        assert_eq!(parse_flatpak_app_id("not an ini file"), None);
    }

    #[test]
    fn flatpak_runtime_dir_is_the_shared_app_directory() {
        assert_eq!(
            runtime_dir_for(
                PathBuf::from("/run/user/1000"),
                Some("io.github.irispick.IrisPick")
            ),
            PathBuf::from("/run/user/1000/app/io.github.irispick.IrisPick")
        );
        assert_eq!(
            runtime_dir_for(PathBuf::from("/run/user/1000"), None),
            PathBuf::from("/run/user/1000")
        );
    }
}
