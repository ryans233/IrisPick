//! GNOME Shell helper extension lifecycle.
//!
//! GNOME does not expose a window-list protocol to ordinary Wayland clients.
//! The embedded shell extension publishes the compositor window list on the
//! session bus; this module checks its state, installs it through `pkexec`
//! when missing, and enables it in the user's GNOME Shell settings.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;
use zbus::zvariant::OwnedValue;

pub const GNOME_EXTENSION_UUID: &str = "irispick-window-list@irispick.github.io";
pub const GNOME_EXTENSION_BUS_NAME: &str = "io.github.irispick.IrisPick.GnomeWindowList";
pub const GNOME_EXTENSION_OBJECT_PATH: &str = "/io/github/irispick/IrisPick/GnomeWindowList";
pub const GNOME_EXTENSION_INTERFACE: &str = "io.github.irispick.IrisPick.GnomeWindowList";

const EXTENSION_METADATA: &str = include_str!("../assets/gnome-extension/metadata.json");
const EXTENSION_JS: &str = include_str!("../assets/gnome-extension/extension.js");

const EXTENSION_BASE_DIR: &str = "gnome-shell/extensions";
const GNOME_EXTENSIONS_SETTINGS: &str = "org.gnome.shell";
const ENABLED_EXTENSIONS_KEY: &str = "enabled-extensions";
const DISABLED_EXTENSIONS_KEY: &str = "disabled-extensions";
const DISABLE_USER_EXTENSIONS_KEY: &str = "disable-user-extensions";
const DETECT_TIMEOUT: Duration = Duration::from_millis(1200);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GnomeExtensionStatus {
    /// Loaded and active in the current GNOME Shell session.
    Active,
    /// Installed but not active in the current session.
    Disabled,
    /// No extension directory was found.
    Missing,
    /// The shell reported an extension error or an unknown state.
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GnomeSetupOutcome {
    /// This is not a GNOME session; other compositors do not need the helper.
    NotGnome,
    /// The extension is active and window detection can be used now.
    Ready,
    /// Installed/enabled, but GNOME Shell must be restarted (logout/login).
    InstalledNeedsRelogin,
    /// The administrator authentication prompt was cancelled or failed.
    Declined(String),
}

pub fn is_gnome_session() -> bool {
    for key in [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
    ] {
        if let Ok(value) = std::env::var(key) {
            let lower = value.to_ascii_lowercase();
            if lower.contains("gnome") || lower.contains("ubuntu") {
                return true;
            }
        }
    }
    false
}

fn extension_base_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(data_home));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(home).join(".local/share"));
    }
    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        dirs.extend(std::env::split_paths(&data_dirs));
    }
    for fixed in ["/usr/local/share", "/usr/share"] {
        let path = PathBuf::from(fixed);
        if !dirs.contains(&path) {
            dirs.push(path);
        }
    }
    dirs
}

fn extension_dirs() -> Vec<PathBuf> {
    extension_base_dirs()
        .into_iter()
        .map(|base| base.join(EXTENSION_BASE_DIR).join(GNOME_EXTENSION_UUID))
        .collect()
}

fn extension_files_present() -> bool {
    extension_dirs()
        .iter()
        .any(|dir| dir.join("metadata.json").is_file() && dir.join("extension.js").is_file())
}

fn object_value_to_i64(v: &OwnedValue) -> Option<i64> {
    v.downcast_ref::<f64>()
        .ok()
        .map(|value| value as i64)
        .or_else(|| v.downcast_ref::<i64>().ok())
        .or_else(|| v.downcast_ref::<u32>().ok().map(i64::from))
        .or_else(|| v.downcast_ref::<i32>().ok().map(i64::from))
}

fn object_value_to_bool(v: &OwnedValue) -> Option<bool> {
    v.downcast_ref::<bool>().ok()
}

fn object_value_to_string(v: &OwnedValue) -> Option<String> {
    v.downcast_ref::<String>()
        .ok()
        .or_else(|| v.downcast_ref::<&str>().ok().map(str::to_owned))
}

async fn query_extension_info() -> Option<HashMap<String, OwnedValue>> {
    let conn = zbus::Connection::session().await.ok()?;
    let proxy = zbus::Proxy::new(
        &conn,
        "org.gnome.Shell.Extensions",
        "/org/gnome/Shell/Extensions",
        "org.gnome.Shell.Extensions",
    )
    .await
    .ok()?;
    let info: HashMap<String, OwnedValue> = proxy
        .call("GetExtensionInfo", &(GNOME_EXTENSION_UUID,))
        .await
        .ok()?;
    (!info.is_empty()).then_some(info)
}

fn block_on_timeout<F, T>(duration: Duration, future: F) -> Option<T>
where
    F: Future<Output = T>,
{
    futures_lite::future::block_on(async {
        let timer = async_io::Timer::after(duration);
        futures_lite::future::or(async { Some(future.await) }, async {
            timer.await;
            None
        })
        .await
    })
}

fn status_from_info(info: Option<HashMap<String, OwnedValue>>) -> GnomeExtensionStatus {
    let Some(info) = info else {
        return if extension_files_present() {
            GnomeExtensionStatus::Disabled
        } else {
            GnomeExtensionStatus::Missing
        };
    };
    let state = info.get("state").and_then(object_value_to_i64).unwrap_or(0);
    let enabled = info
        .get("enabled")
        .and_then(object_value_to_bool)
        .unwrap_or(false);
    let error = info
        .get("error")
        .and_then(object_value_to_string)
        .unwrap_or_default();
    if state == 1 && enabled {
        GnomeExtensionStatus::Active
    } else if state == 3 || state == 4 {
        GnomeExtensionStatus::Error(if error.is_empty() {
            format!("GNOME Shell extension state {state}")
        } else {
            error
        })
    } else {
        GnomeExtensionStatus::Disabled
    }
}

pub fn extension_status() -> GnomeExtensionStatus {
    let info = block_on_timeout(DETECT_TIMEOUT, query_extension_info()).flatten();
    status_from_info(info)
}

fn extension_enabled_in_gsettings() -> bool {
    let Ok(enabled) = gsettings_get_list(GNOME_EXTENSIONS_SETTINGS, ENABLED_EXTENSIONS_KEY) else {
        return false;
    };
    if !enabled.iter().any(|uuid| uuid == GNOME_EXTENSION_UUID) {
        return false;
    }
    let disabled =
        gsettings_get_list(GNOME_EXTENSIONS_SETTINGS, DISABLED_EXTENSIONS_KEY).unwrap_or_default();
    if disabled.iter().any(|uuid| uuid == GNOME_EXTENSION_UUID) {
        return false;
    }
    !gsettings_get_bool(GNOME_EXTENSIONS_SETTINGS, DISABLE_USER_EXTENSIONS_KEY).unwrap_or(false)
}

/// True when GNOME element detection needs an interactive install/enable step
/// (as opposed to merely waiting for a logout/login to activate an already
/// installed and enabled extension).
pub fn setup_required() -> bool {
    if !is_gnome_session() {
        return false;
    }
    match extension_status() {
        GnomeExtensionStatus::Active => false,
        GnomeExtensionStatus::Disabled => {
            !(extension_files_present() && extension_enabled_in_gsettings())
        }
        GnomeExtensionStatus::Missing | GnomeExtensionStatus::Error(_) => true,
    }
}

fn shell_bus_has_extension() -> bool {
    block_on_timeout(DETECT_TIMEOUT, async {
        let Ok(conn) = zbus::Connection::session().await else {
            return false;
        };
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
            return false;
        };
        let Ok(name) = zbus::names::BusName::try_from(GNOME_EXTENSION_BUS_NAME) else {
            return false;
        };
        dbus.name_has_owner(name).await.unwrap_or(false)
    })
    .unwrap_or(false)
}

pub(crate) fn windows_from_extension() -> Option<Vec<Value>> {
    block_on_timeout(DETECT_TIMEOUT, async {
        let conn = zbus::Connection::session().await.ok()?;
        let proxy = zbus::Proxy::new(
            &conn,
            GNOME_EXTENSION_BUS_NAME,
            GNOME_EXTENSION_OBJECT_PATH,
            GNOME_EXTENSION_INTERFACE,
        )
        .await
        .ok()?;
        let payload: String = proxy.call("ListWindows", &()).await.ok()?;
        let value: Value = serde_json::from_str(&payload).ok()?;
        value.get("windows")?.as_array().cloned()
    })?
}

fn gsettings_get_list(schema: &str, key: &str) -> Result<Vec<String>, String> {
    let output = Command::new("gsettings")
        .args(["get", schema, key])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("run gsettings get {schema} {key}: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "gsettings get {schema} {key} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(parse_gvariant_strings(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

fn quote_gvariant_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        match ch {
            '\'' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push('\'');
    out
}

fn gsettings_set_list(schema: &str, key: &str, values: &[String]) -> Result<(), String> {
    let list = values
        .iter()
        .map(|value| quote_gvariant_string(value))
        .collect::<Vec<_>>()
        .join(", ");
    let output = Command::new("gsettings")
        .args(["set", schema, key, &format!("[{list}]")])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("run gsettings set {schema} {key}: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "gsettings set {schema} {key} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn gsettings_get_bool(schema: &str, key: &str) -> Result<bool, String> {
    let output = Command::new("gsettings")
        .args(["get", schema, key])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("run gsettings get {schema} {key}: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "gsettings get {schema} {key} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim() == "true")
}

fn gsettings_set_bool(schema: &str, key: &str, value: bool) -> Result<(), String> {
    let output = Command::new("gsettings")
        .args(["set", schema, key, if value { "true" } else { "false" }])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("run gsettings set {schema} {key}: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "gsettings set {schema} {key} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn enable_extension_in_gsettings() -> Result<(), String> {
    if gsettings_get_bool(GNOME_EXTENSIONS_SETTINGS, DISABLE_USER_EXTENSIONS_KEY).unwrap_or(false) {
        gsettings_set_bool(
            GNOME_EXTENSIONS_SETTINGS,
            DISABLE_USER_EXTENSIONS_KEY,
            false,
        )?;
    }
    let mut enabled = gsettings_get_list(GNOME_EXTENSIONS_SETTINGS, ENABLED_EXTENSIONS_KEY)?;
    if !enabled.iter().any(|uuid| uuid == GNOME_EXTENSION_UUID) {
        enabled.push(GNOME_EXTENSION_UUID.to_string());
        gsettings_set_list(GNOME_EXTENSIONS_SETTINGS, ENABLED_EXTENSIONS_KEY, &enabled)?;
    }
    let mut disabled = gsettings_get_list(GNOME_EXTENSIONS_SETTINGS, DISABLED_EXTENSIONS_KEY)?;
    if disabled.iter().any(|uuid| uuid == GNOME_EXTENSION_UUID) {
        disabled.retain(|uuid| uuid != GNOME_EXTENSION_UUID);
        gsettings_set_list(
            GNOME_EXTENSIONS_SETTINGS,
            DISABLED_EXTENSIONS_KEY,
            &disabled,
        )?;
    }
    Ok(())
}

fn write_staging_dir() -> Result<PathBuf, String> {
    let unique = format!(
        "irispick-gnome-extension-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).map_err(|err| format!("create staging dir: {err}"))?;
    std::fs::write(dir.join("metadata.json"), EXTENSION_METADATA)
        .map_err(|err| format!("write extension metadata: {err}"))?;
    std::fs::write(dir.join("extension.js"), EXTENSION_JS)
        .map_err(|err| format!("write extension.js: {err}"))?;
    Ok(dir)
}

fn install_extension_with_pkexec() -> Result<(), String> {
    let staging = write_staging_dir()?;
    let target = Path::new("/usr/share/gnome-shell/extensions").join(GNOME_EXTENSION_UUID);
    let script = r#"
set -e
dst="$1"
src="$2"
mkdir -p "$dst"
install -m 644 "$src/metadata.json" "$dst/metadata.json"
install -m 644 "$src/extension.js" "$dst/extension.js"
chmod 755 "$dst"
"#;
    let output = Command::new("pkexec")
        .arg("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("irispick-gnome-extension")
        .arg(target.as_os_str())
        .arg(staging.as_os_str())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let _ = std::fs::remove_dir_all(&staging);
    let output = output.map_err(|err| format!("run pkexec: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let status = output.status;
        Err(if stderr.is_empty() {
            format!("pkexec failed ({status})")
        } else {
            stderr
        })
    }
}

fn wait_until_active() -> bool {
    for _ in 0..12 {
        if matches!(extension_status(), GnomeExtensionStatus::Active) && shell_bus_has_extension() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    matches!(extension_status(), GnomeExtensionStatus::Active)
}

/// Ensure the GNOME helper extension is installed and enabled.
pub fn ensure_gnome_extension() -> GnomeSetupOutcome {
    if !is_gnome_session() {
        return GnomeSetupOutcome::NotGnome;
    }
    match extension_status() {
        GnomeExtensionStatus::Active => return GnomeSetupOutcome::Ready,
        GnomeExtensionStatus::Disabled => {
            if let Err(err) = enable_extension_in_gsettings() {
                log::warn!("enable GNOME extension: {err}");
                return GnomeSetupOutcome::Declined(err);
            }
            return if wait_until_active() {
                GnomeSetupOutcome::Ready
            } else {
                GnomeSetupOutcome::InstalledNeedsRelogin
            };
        }
        GnomeExtensionStatus::Error(err) => {
            log::warn!("GNOME extension state: {err}; reinstalling");
        }
        GnomeExtensionStatus::Missing => {}
    }

    if !extension_files_present()
        && let Err(err) = install_extension_with_pkexec()
    {
        log::warn!("install GNOME extension: {err}");
        return GnomeSetupOutcome::Declined(err);
    }
    if let Err(err) = enable_extension_in_gsettings() {
        log::warn!("enable GNOME extension: {err}");
        return GnomeSetupOutcome::Declined(err);
    }
    if wait_until_active() {
        GnomeSetupOutcome::Ready
    } else {
        GnomeSetupOutcome::InstalledNeedsRelogin
    }
}

fn parse_gvariant_strings(text: &str) -> Vec<String> {
    let mut chars = text.chars();
    let mut values = Vec::new();
    while let Some(ch) = chars.next() {
        if ch != '\'' {
            continue;
        }
        let mut value = String::new();
        let mut escaped = false;
        for ch in chars.by_ref() {
            if escaped {
                value.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                break;
            } else {
                value.push(ch);
            }
        }
        values.push(value);
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gsettings_lists_and_quotes_values() {
        assert_eq!(
            parse_gvariant_strings("['a', 'b@x', 'c\\'d']"),
            vec!["a", "b@x", "c'd"]
        );
        assert_eq!(quote_gvariant_string("a'b"), "'a\\'b'");
    }

    #[test]
    fn embeds_extension_assets() {
        let dir = write_staging_dir().unwrap();
        let metadata = std::fs::read_to_string(dir.join("metadata.json")).unwrap();
        let script = std::fs::read_to_string(dir.join("extension.js")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(metadata.contains(GNOME_EXTENSION_UUID));
        assert!(script.contains(GNOME_EXTENSION_INTERFACE));
        assert!(script.contains("ListWindows"));
    }
}
