//! GNOME Shell helper extension lifecycle.
//!
//! GNOME does not expose a window-list protocol to ordinary Wayland clients.
//! The embedded shell extension publishes the compositor window list on the
//! session bus; this module checks its state, installs it into the user's
//! extension directory (falling back to a system-wide `pkexec` install only
//! when that directory cannot be written), and enables it in the user's GNOME
//! Shell settings.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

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
    /// Installing or enabling the extension failed (including a cancelled
    /// privileged fallback).
    Declined(String),
}

/// True when one desktop identifier names GNOME. Identifiers are
/// colon/semicolon-separated tokens (`ubuntu:GNOME`, `gnome-xorg`,
/// `pop:GNOME`); matching whole tokens keeps unrelated names that merely
/// contain those substrings from matching.
fn desktop_value_names_gnome(value: &str) -> bool {
    value.split([':', ';']).any(|token| {
        let token = token.trim().to_ascii_lowercase();
        token == "gnome" || token.starts_with("gnome-") || token == "ubuntu"
    })
}

fn env_names_gnome() -> bool {
    [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
    ]
    .into_iter()
    .filter_map(|key| std::env::var(key).ok())
    .any(|value| desktop_value_names_gnome(&value))
}

/// Whether `org.gnome.Shell` owns its session-bus name, or `None` when the
/// session bus is unavailable.
fn gnome_shell_on_bus() -> Option<bool> {
    block_on_timeout(DETECT_TIMEOUT, async {
        let conn = zbus::Connection::session().await.ok()?;
        let dbus = zbus::fdo::DBusProxy::new(&conn).await.ok()?;
        let name = zbus::names::BusName::try_from("org.gnome.Shell").ok()?;
        dbus.name_has_owner(name).await.ok()
    })
    .flatten()
}

/// True when the running session is GNOME Shell.
///
/// Desktops built on GNOME session plumbing without GNOME Shell (Budgie,
/// Unity, some Ubuntu variants) also expose `gnome`/`ubuntu` tokens, so when
/// the session bus is reachable `org.gnome.Shell` must actually own its bus
/// name. Without a bus (containers, early boot) the env tokens are trusted.
pub fn is_gnome_session() -> bool {
    static CANDIDATE: LazyLock<bool> = LazyLock::new(env_names_gnome);
    static SHELL: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    if !*CANDIDATE {
        return false;
    }
    // At login the bus can precede Shell. Keep a confirmed owner for the
    // session but let a later query discover a late-starting Shell.
    let mut cached = SHELL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, found)) = *cached
        && (found || at.elapsed() < Duration::from_secs(5))
    {
        return found;
    }
    let found = gnome_shell_on_bus().unwrap_or(true);
    *cached = Some((Instant::now(), found));
    found
}

fn extension_base_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(data_home) = user_data_home() {
        dirs.push(data_home);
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

/// True when any installed copy matches the embedded extension sources.
fn extension_files_current() -> bool {
    extension_dirs().iter().any(|dir| {
        std::fs::read(dir.join("metadata.json"))
            .ok()
            .is_some_and(|bytes| bytes == EXTENSION_METADATA.as_bytes())
            && std::fs::read(dir.join("extension.js"))
                .ok()
                .is_some_and(|bytes| bytes == EXTENSION_JS.as_bytes())
    })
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

pub(crate) fn block_on_timeout<F, T>(duration: Duration, future: F) -> Option<T>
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
        GnomeExtensionStatus::Active => !extension_files_current(),
        GnomeExtensionStatus::Disabled => {
            !(extension_files_current() && extension_enabled_in_gsettings())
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

/// Outcome of asking the GNOME Shell extension to present a native popup menu.
pub(crate) enum GnomeMenuOutcome {
    Unavailable,
    Cancelled,
    Selected(usize),
}

const MENU_TIMEOUT: Duration = Duration::from_secs(120);

fn close_gnome_menu() {
    let _ = block_on_timeout(Duration::from_millis(600), async {
        let Ok(conn) = zbus::Connection::session().await else {
            return None;
        };
        let Ok(proxy) = zbus::Proxy::new(
            &conn,
            GNOME_EXTENSION_BUS_NAME,
            GNOME_EXTENSION_OBJECT_PATH,
            GNOME_EXTENSION_INTERFACE,
        )
        .await
        else {
            return None;
        };
        let result: Result<(), _> = proxy.call("CloseMenu", &()).await;
        result.ok()
    });
}

/// Present labels in a native GNOME Shell popup and block until it closes.
pub(crate) fn show_pin_menu(labels: &[String]) -> GnomeMenuOutcome {
    if labels.is_empty() {
        return GnomeMenuOutcome::Cancelled;
    }
    let Ok(items) = serde_json::to_string(labels) else {
        return GnomeMenuOutcome::Unavailable;
    };
    let outcome = block_on_timeout(MENU_TIMEOUT, async move {
        use futures_util::StreamExt;

        let conn = zbus::Connection::session().await.ok()?;
        let proxy = zbus::Proxy::new(
            &conn,
            GNOME_EXTENSION_BUS_NAME,
            GNOME_EXTENSION_OBJECT_PATH,
            GNOME_EXTENSION_INTERFACE,
        )
        .await
        .ok()?;
        let mut signals = proxy.receive_signal("MenuClosed").await.ok()?;
        let call: Result<(), _> = proxy.call("ShowMenu", &(items.as_str(),)).await;
        if call.is_err() {
            return Some(GnomeMenuOutcome::Unavailable);
        }
        let message = signals.next().await?;
        let (value,): (String,) = message.body().deserialize().ok()?;
        if value.is_empty() {
            return Some(GnomeMenuOutcome::Cancelled);
        }
        Some(match value.parse::<usize>() {
            Ok(index) => GnomeMenuOutcome::Selected(index),
            Err(_) => GnomeMenuOutcome::Cancelled,
        })
    });
    match outcome {
        Some(Some(outcome)) => outcome,
        Some(None) => GnomeMenuOutcome::Unavailable,
        None => {
            close_gnome_menu();
            GnomeMenuOutcome::Cancelled
        }
    }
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

/// Pointer position in GNOME stage (compositor logical) coordinates.
pub(crate) fn cursor_position_from_extension() -> Option<(f64, f64)> {
    let payload: String = block_on_timeout(DETECT_TIMEOUT, async {
        let conn = zbus::Connection::session().await.ok()?;
        let proxy = zbus::Proxy::new(
            &conn,
            GNOME_EXTENSION_BUS_NAME,
            GNOME_EXTENSION_OBJECT_PATH,
            GNOME_EXTENSION_INTERFACE,
        )
        .await
        .ok()?;
        proxy.call("CursorPosition", &()).await.ok()
    })
    .flatten()?;
    parse_cursor_payload(&payload)
}

fn parse_cursor_payload(payload: &str) -> Option<(f64, f64)> {
    let value: Value = serde_json::from_str(payload).ok()?;
    Some((value.get("x")?.as_f64()?, value.get("y")?.as_f64()?))
}

/// Match the pin's unique title to a stable sequence id in this process.
pub(crate) fn pin_windows_from_extension() -> Option<Vec<(u64, u64, String)>> {
    block_on_timeout(Duration::from_millis(250), async {
        let conn = zbus::Connection::session().await.ok()?;
        let proxy = zbus::Proxy::new(
            &conn,
            GNOME_EXTENSION_BUS_NAME,
            GNOME_EXTENSION_OBJECT_PATH,
            GNOME_EXTENSION_INTERFACE,
        )
        .await
        .ok()?;
        let payload: String = proxy.call("ListPins", &()).await.ok()?;
        Some(parse_pin_windows(&payload))
    })
    .flatten()
}

fn parse_pin_windows(payload: &str) -> Vec<(u64, u64, String)> {
    let Some(value) = serde_json::from_str::<Value>(payload).ok() else {
        return Vec::new();
    };
    value
        .get("windows")
        .and_then(Value::as_array)
        .map(|windows| {
            windows
                .iter()
                .filter_map(|win| {
                    let id = win.get("id").and_then(Value::as_u64)?;
                    let pid = win.get("pid").and_then(Value::as_u64).unwrap_or(0);
                    let title = win.get("title").and_then(Value::as_str).unwrap_or_default();
                    Some((id, pid, title.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn set_pin_topmost_from_extension(id: u64, enabled: bool) -> bool {
    block_on_timeout(Duration::from_millis(250), async {
        let conn = zbus::Connection::session().await.ok()?;
        let proxy = zbus::Proxy::new(
            &conn,
            GNOME_EXTENSION_BUS_NAME,
            GNOME_EXTENSION_OBJECT_PATH,
            GNOME_EXTENSION_INTERFACE,
        )
        .await
        .ok()?;
        proxy.call("SetPinTopmost", &(id, enabled)).await.ok()
    })
    .flatten()
    .unwrap_or(false)
}

/// Move one pin window (matched by compositor stable sequence id) to GNOME
/// stage logical coordinates.
pub(crate) fn move_pin_from_extension(id: u64, x: i32, y: i32) -> bool {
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
        let moved: bool = proxy.call("MovePin", &(id, x, y)).await.ok()?;
        Some(moved)
    })
    .flatten()
    .unwrap_or(false)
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

fn enable_extension_in_gsettings() -> Result<(), String> {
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

fn write_extension_files(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    for (name, contents) in [
        ("metadata.json", EXTENSION_METADATA),
        ("extension.js", EXTENSION_JS),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, contents)
            .map_err(|err| format!("write {}: {err}", path.display()))?;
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
    write_extension_files(&dir)?;
    Ok(dir)
}

/// User data root (`$XDG_DATA_HOME` or `~/.local/share`) for user extensions.
fn user_data_home() -> Option<PathBuf> {
    if crate::sandbox::flatpak_app_id().is_some() {
        // Flatpak remaps the user data directory into the sandbox; GNOME
        // Shell only loads extensions from the host path exposed by the
        // manifest's xdg-data/gnome-shell/extensions permission.
        return std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| PathBuf::from(home).join(".local/share"));
    }
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(data_home));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".local/share"))
}

/// Install the extension for the current user without requiring root. This
/// works on immutable/atomic distributions where `/usr/share` is read-only.
fn install_extension_to_user_dir() -> Result<(), String> {
    let root = user_data_home()
        .ok_or_else(|| "no user data directory (XDG_DATA_HOME/HOME unset)".to_string())?;
    let dir = root.join(EXTENSION_BASE_DIR).join(GNOME_EXTENSION_UUID);
    write_extension_files(&dir)
}

fn install_extension_with_pkexec() -> Result<(), String> {
    if crate::sandbox::flatpak_app_id().is_some() {
        return Err(
            "Flatpak cannot install the GNOME extension system-wide; allow the user extension directory"
                .to_owned(),
        );
    }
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
    let status = extension_status();
    if matches!(status, GnomeExtensionStatus::Active) && extension_files_current() {
        return GnomeSetupOutcome::Ready;
    }
    match gsettings_get_bool(GNOME_EXTENSIONS_SETTINGS, DISABLE_USER_EXTENSIONS_KEY) {
        Ok(false) => {}
        Ok(true) => {
            return GnomeSetupOutcome::Declined(
                iris_i18n::t("User extensions are disabled in GNOME Shell.").into(),
            );
        }
        Err(err) => return GnomeSetupOutcome::Declined(err),
    }
    if matches!(status, GnomeExtensionStatus::Disabled)
        && extension_files_current()
        && extension_enabled_in_gsettings()
    {
        return if wait_until_active() {
            GnomeSetupOutcome::Ready
        } else {
            GnomeSetupOutcome::InstalledNeedsRelogin
        };
    }
    let was_active = matches!(status, GnomeExtensionStatus::Active);
    if let GnomeExtensionStatus::Error(err) = &status {
        log::warn!("GNOME extension state: {err}; reinstalling");
    }
    if !extension_files_current()
        && let Err(user_err) = install_extension_to_user_dir()
    {
        log::debug!("user-dir GNOME extension install unavailable: {user_err}");
        if let Err(err) = install_extension_with_pkexec() {
            log::warn!("install GNOME extension: {err}");
            return GnomeSetupOutcome::Declined(err);
        }
    }
    if let Err(err) = enable_extension_in_gsettings() {
        log::warn!("enable GNOME extension: {err}");
        return GnomeSetupOutcome::Declined(err);
    }
    if wait_until_active() && !was_active {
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
    fn parses_extension_cursor_and_pin_windows() {
        assert_eq!(
            parse_cursor_payload(r#"{"x":100.5,"y":200}"#),
            Some((100.5, 200.0))
        );
        assert_eq!(parse_cursor_payload("[]"), None);
        assert_eq!(
            parse_pin_windows(r#"{"windows":[{"id":7,"pid":42,"title":"Pin #2"},{"id":9}]}"#),
            vec![(7, 42, "Pin #2".into()), (9, 0, String::new())]
        );
        assert!(parse_pin_windows("not json").is_empty());
    }

    #[test]
    fn matches_gnome_desktop_tokens_only() {
        for value in ["GNOME", "ubuntu:GNOME", "pop:GNOME", "gnome-xorg", "Ubuntu"] {
            assert!(desktop_value_names_gnome(value), "{value}");
        }
        for value in [
            "KDE",
            "Hyprland",
            "sway",
            "niri",
            "Budgie",
            "Unity",
            "X-Cinnamon",
            "LXQt",
        ] {
            assert!(!desktop_value_names_gnome(value), "{value}");
        }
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
        assert!(script.contains("ShowMenu"));
        assert!(script.contains("CursorPosition"));
        assert!(script.contains("ListPins"));
        assert!(script.contains("MovePin"));
        assert!(script.contains("SetPinTopmost"));
    }

    #[test]
    fn writes_extension_files_into_any_directory() {
        let dir = std::env::temp_dir().join(format!(
            "irispick-gnome-extension-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        write_extension_files(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
            EXTENSION_METADATA
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("extension.js")).unwrap(),
            EXTENSION_JS
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
