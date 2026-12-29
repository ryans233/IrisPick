//! Resident Linux service:
//!
//! - A lock and Unix command socket for each graphical display
//! - `org.kde.StatusNotifierItem` + `com.canonical.dbusmenu` tray icon
//! - `org.freedesktop.portal.GlobalShortcuts` listener (degrades cleanly when
//!   unavailable or declined)

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use iris_config::{CapabilityItem, CapabilityState, Hotkey, HotkeyAction, HotkeySettings};
use iris_platform::{AppEvent, AppService};

use crate::tray::TrayCommand;

pub const APP_ID: &str = "io.github.irispick.IrisPick";

type Callback = Arc<dyn Fn(AppEvent) + Send + Sync + 'static>;

static INSTANCE_LOCK: OnceLock<(File, PathBuf)> = OnceLock::new();

#[derive(Default)]
struct RuntimeStatus {
    capture: Option<CapabilityItem>,
    import: Option<CapabilityItem>,
    shortcuts: Option<CapabilityItem>,
}
static STATUS: Mutex<RuntimeStatus> = Mutex::new(RuntimeStatus {
    capture: None,
    import: None,
    shortcuts: None,
});

fn status() -> std::sync::MutexGuard<'static, RuntimeStatus> {
    STATUS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn record_capture(name: &str, frame: &iris_core::frame::CapturedFrame) {
    let mut state = status();
    state.capture = Some(CapabilityItem {
        name: "Last capture".into(),
        state: CapabilityState::Active,
        detail: format!(
            "{name} · {} · {}×{} · {:?} ({})",
            frame.monitor.device_name,
            frame.width,
            frame.height,
            frame.format,
            if frame.format.is_hdr() { "HDR" } else { "SDR" }
        ),
    });
    state.import = Some(CapabilityItem {
        name: "GPU zero-copy".into(),
        state: CapabilityState::Fallback,
        detail: iris_i18n::t(if frame.shared.is_some() {
            "Waiting for DMA-BUF import"
        } else {
            "CPU upload"
        })
        .into(),
    });
}

#[cfg(feature = "wgpu-backend")]
pub(crate) fn record_import(modifier: Option<u64>) {
    let (state, detail) = match modifier {
        Some(value) => (
            CapabilityState::Active,
            format!(
                "{} · DRM {value:#018x}",
                iris_i18n::t("Vulkan DMA-BUF import succeeded")
            ),
        ),
        None => (CapabilityState::Fallback, iris_i18n::t("CPU upload").into()),
    };
    status().import = Some(CapabilityItem {
        name: "GPU zero-copy".into(),
        state,
        detail,
    });
}

pub(crate) fn shortcut_status(state: CapabilityState, detail: String) {
    status().shortcuts = Some(CapabilityItem {
        name: "Global shortcuts".into(),
        state,
        detail,
    });
}

fn local_report() -> Vec<CapabilityItem> {
    let state = status();
    [
        state.capture.clone(),
        state.import.clone(),
        state.shortcuts.clone(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The lock is held during renderer and font startup, before IPC can respond.
/// A caller that sees a lock owner will use the normal activation retry loop.
pub fn resident_running() -> Result<bool, String> {
    let (lock, _) = runtime_ipc_paths()?;
    Ok(try_instance_lock(&lock)?.is_none())
}

/// CLI diagnostics run in a different process. Only report observed state
/// from a live daemon, never infer grants from the installed interfaces.
pub(crate) fn runtime_report() -> Option<Vec<CapabilityItem>> {
    let path = ipc_path().ok()?;
    let mut stream = crate::connect_unix(&path, Some(Duration::from_millis(350))).ok()?;
    stream.write_all(b"diagnostics\n").ok()?;
    let mut line = String::new();
    BufReader::new(stream.take(65536))
        .read_line(&mut line)
        .ok()?;
    serde_json::from_str(&line).ok()
}

pub struct PlatformService {
    stop: Arc<AtomicBool>,
    tray_tx: async_channel::Sender<TrayCommand>,
    shortcut_stop_tx: Option<async_channel::Sender<()>>,
    ipc_thread: Option<JoinHandle<()>>,
    tray_thread: Option<JoinHandle<()>>,
    shortcut_thread: Option<JoinHandle<()>>,
    socket_path: Option<PathBuf>,
}

fn ensure_private_ipc_dir(dir: &Path, uid: u32) -> Result<(), String> {
    if !dir.exists() && std::fs::symlink_metadata(dir).is_err() {
        let mut builder = DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder
            .create(dir)
            .map_err(|err| format!("create ipc dir {}: {err}", dir.display()))?;
    }
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|err| format!("stat ipc dir {}: {err}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("ipc dir {} is not a real directory", dir.display()));
    }
    if meta.uid() != uid {
        return Err(format!(
            "ipc dir {} owned by uid {}, expected {uid}",
            dir.display(),
            meta.uid()
        ));
    }
    if (meta.mode() & 0o077) != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|err| format!("chmod ipc dir {}: {err}", dir.display()))?;
        let recheck = std::fs::symlink_metadata(dir)
            .map_err(|err| format!("restat ipc dir {}: {err}", dir.display()))?;
        if (recheck.mode() & 0o077) != 0 {
            return Err(format!(
                "ipc dir {} permissions are not private (mode {:o})",
                dir.display(),
                recheck.mode()
            ));
        }
    }
    Ok(())
}

fn display_key(backend: &str, display: &[u8]) -> String {
    if display.len() <= 48
        && display
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b":.-_".contains(c))
    {
        return format!("{backend}-{}", String::from_utf8_lossy(display));
    }
    // Absolute socket paths and non-UTF-8 names must remain one short filename.
    // '~' is reserved so a literal display name cannot alias an encoded name.
    let hash = display.iter().fold(0xcbf29ce484222325_u64, |h, &byte| {
        (h ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    format!("{backend}-~{hash:016x}")
}

fn wayland_key(display: &Path, runtime: Option<&Path>, private: bool) -> String {
    if let Some(dir) = runtime {
        if !private {
            // Two untrusted runtime directories can contain different sockets
            // with the same basename while sharing the private IPC fallback.
            return display_key("wl", dir.join(display).as_os_str().as_bytes());
        }
        // A compositor may advertise the same socket by absolute path or name.
        if let Ok(relative) = display.strip_prefix(dir) {
            return display_key("wl", relative.as_os_str().as_bytes());
        }
    }
    display_key("wl", display.as_os_str().as_bytes())
}

fn session_key(runtime: Option<&Path>, private: bool) -> Result<String, String> {
    // An inherited descriptor takes precedence over a named display.
    if let Some(id) = crate::wayland::socket_session_id() {
        return Ok(display_key("fd", id.as_bytes()));
    }
    if let Some(name) = std::env::var_os("WAYLAND_DISPLAY").filter(|s| !s.is_empty()) {
        return Ok(wayland_key(Path::new(&name), runtime, private));
    }
    if crate::is_x11()
        && let Some(name) = std::env::var_os("DISPLAY")
    {
        return Ok(display_key("x11", name.as_bytes()));
    }
    Err("cannot identify a graphical display for resident IPC".into())
}

fn runtime_ipc_paths_from(
    runtime_dir: Option<&Path>,
    uid: u32,
    key: &str,
) -> (PathBuf, PathBuf, bool) {
    let base = runtime_dir
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("irispick-{uid}")));
    (
        base.join(format!("irispick-{key}.lock")),
        base.join(format!("irispick-{key}.sock")),
        runtime_dir.is_none(),
    )
}

fn runtime_ipc_paths() -> Result<(PathBuf, PathBuf), String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|val| !val.is_empty())
        .map(PathBuf::from);
    let uid = unsafe { libc::getuid() };
    // Pin commands can contain private text or local file paths. An invalid
    // XDG_RUNTIME_DIR must not expose the socket in a shared directory.
    let private = runtime.as_deref().filter(|path| {
        path.is_absolute()
            && path
                .metadata()
                .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
    });
    let key = session_key(runtime.as_deref(), private.is_some())?;
    let (lock, sock, needs_private_dir) = runtime_ipc_paths_from(private, uid, &key);
    if needs_private_dir && let Some(parent) = lock.parent() {
        ensure_private_ipc_dir(parent, uid)?;
    }
    Ok((lock, sock))
}

pub fn ipc_path() -> Result<PathBuf, String> {
    runtime_ipc_paths().map(|(_, path)| path)
}

fn parse_ipc_command(raw: &str) -> Option<AppEvent> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "screenshot" => Some(AppEvent::Screenshot),
        "tray-pin-clipboard" => Some(AppEvent::TrayPinClipboard),
        "pin-clipboard" | "pin_clipboard" | "pin" => Some(AppEvent::PinClipboard),
        "restore-pin" | "restore_pin" | "restore" => Some(AppEvent::RestorePin),
        "toggle-pins" | "toggle_pins" => Some(AppEvent::TogglePins),
        "settings" => Some(AppEvent::Settings),
        "about" => Some(AppEvent::About),
        "quit" => Some(AppEvent::Quit),
        _ => None,
    }
}

/// Convert an IrisPick [`Hotkey`] to the XDG `GlobalShortcuts` trigger string
/// (`CTRL+ALT+SHIFT+LOGO+<keysym>`).
pub fn hotkey_to_xdg_trigger(hotkey: &Hotkey) -> Option<String> {
    if !hotkey.is_bound() {
        return None;
    }
    let mut parts = Vec::new();
    if hotkey.modifiers.control {
        parts.push("CTRL".to_string());
    }
    if hotkey.modifiers.alt {
        parts.push("ALT".to_string());
    }
    if hotkey.modifiers.shift {
        parts.push("SHIFT".to_string());
    }
    if hotkey.modifiers.command {
        parts.push("LOGO".to_string());
    }
    let key = hotkey.key.trim();
    let keysym = if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
        key.to_ascii_lowercase()
    } else if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() {
        key.to_string()
    } else {
        match key {
            "Esc" | "Escape" => "Escape".into(),
            "Enter" | "Return" => "Return".into(),
            "Space" => "space".into(),
            "Tab" => "Tab".into(),
            "PrintScreen" => "Print".into(),
            "Backspace" => "BackSpace".into(),
            "Delete" => "Delete".into(),
            "ArrowUp" => "Up".into(),
            "ArrowDown" => "Down".into(),
            "ArrowLeft" => "Left".into(),
            "ArrowRight" => "Right".into(),
            other if other.starts_with('F') && other[1..].parse::<u8>().is_ok() => {
                other.to_string()
            }
            _ => return None,
        }
    };
    parts.push(keysym);
    Some(parts.join("+"))
}

fn hotkey_to_gnome_accelerator(hotkey: &Hotkey) -> Option<String> {
    let trigger = hotkey_to_xdg_trigger(hotkey)?;
    let mut accelerator = String::new();
    let mut parts = trigger.split('+').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            accelerator.push_str(part);
            break;
        }
        match part {
            "CTRL" => accelerator.push_str("<Control>"),
            "ALT" => accelerator.push_str("<Alt>"),
            "SHIFT" => accelerator.push_str("<Shift>"),
            "LOGO" => accelerator.push_str("<Super>"),
            _ => return None,
        }
    }
    Some(accelerator)
}

fn gvariant_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('\'');
    out
}

/// GNOME's GlobalShortcuts provider keeps an app's bound shortcuts in dconf
/// and preserves those stored bindings on later `BindShortcuts` calls, ignoring
/// new `preferred_trigger` values. Write IrisPick's current settings back to
/// that store before binding so hotkey changes take effect after restart.
fn gnome_stored_shortcuts_value(hotkeys: &HotkeySettings) -> String {
    let mut entries = Vec::with_capacity(3);
    for (action, binding) in hotkeys.entries() {
        let description = match action {
            HotkeyAction::Screenshot => iris_i18n::t("Screenshot"),
            HotkeyAction::PinClipboard => iris_i18n::t("Pin Clipboard"),
            HotkeyAction::RestorePin => iris_i18n::t("Restore Last Pin"),
        };
        let shortcuts = match hotkey_to_gnome_accelerator(binding) {
            Some(accelerator) => format!("<[{}]>", gvariant_quote(&accelerator)),
            None => "<@as []>".to_string(),
        };
        entries.push(format!(
            "({}, {{'shortcuts': {}, 'description': <{}>}})",
            gvariant_quote(shortcut_id(action)),
            shortcuts,
            gvariant_quote(description),
        ));
    }
    format!("@a(sa{{sv}}) [{}]", entries.join(", "))
}

fn sync_gnome_stored_shortcuts(hotkeys: &HotkeySettings) {
    if !crate::gnome_extension::is_gnome_session() {
        return;
    }
    let path = format!("/org/gnome/settings-daemon/global-shortcuts/{APP_ID}/shortcuts");
    let value = gnome_stored_shortcuts_value(hotkeys);
    match std::process::Command::new("dconf")
        .args(["write", &path, &value])
        .status()
    {
        Ok(status) if status.success() => {
            log::info!("synced GNOME global shortcuts for {APP_ID}");
        }
        Ok(status) => log::warn!("dconf write GNOME global shortcuts failed: {status}"),
        Err(err) => log::debug!("dconf unavailable; GNOME shortcut sync skipped: {err}"),
    }
}

fn try_instance_lock(lock_path: &Path) -> Result<Option<File>, String> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(|e| format!("open resident lock {}: {e}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(format!("lock {}: {e}", lock_path.display())),
    }
}

/// Return `false` only when another resident owns this display.
pub fn acquire_single_instance() -> Result<bool, String> {
    let (lock, socket) = runtime_ipc_paths()?;
    let file = match try_instance_lock(&lock)? {
        Some(file) => file,
        None => {
            // A simultaneous standalone settings/about probe holds the file
            // briefly. Confirm contention before treating it as a resident.
            std::thread::sleep(Duration::from_millis(20));
            let Some(file) = try_instance_lock(&lock)? else {
                return Ok(false);
            };
            file
        }
    };
    INSTANCE_LOCK
        .set((file, socket))
        .map_err(|_| "resident lock already initialized")?;
    Ok(true)
}

const MAX_COMMAND: u64 = 4 * 1024 * 1024;

fn wire_command(event: &AppEvent) -> Result<String, String> {
    Ok(match event {
        AppEvent::Screenshot => "screenshot".into(),
        AppEvent::About => "about".into(),
        AppEvent::Settings => "settings".into(),
        AppEvent::TrayPinClipboard => "tray-pin-clipboard".into(),
        AppEvent::PinClipboard => "pin-clipboard".into(),
        AppEvent::PinText(text) => format!("pin-text {}", serde_json::json!(text)),
        AppEvent::PinFiles(files) => {
            // Resolve relative paths against the caller's working directory.
            // Unix filenames need not be UTF-8.
            let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            let paths: Vec<_> = files
                .iter()
                .map(|path| cwd.join(path).as_os_str().as_bytes().to_vec())
                .collect();
            format!("pin-files {}", serde_json::json!(paths))
        }
        _ => return Err("unsupported startup event".into()),
    })
}

fn decode_command(line: &str) -> Option<AppEvent> {
    if let Some(value) = line.strip_prefix("pin-text ") {
        return serde_json::from_str(value).ok().map(AppEvent::PinText);
    }
    if let Some(value) = line.strip_prefix("pin-files ") {
        let files: Vec<Vec<u8>> = serde_json::from_str(value).ok()?;
        let paths: Vec<_> = files
            .into_iter()
            .map(|p| PathBuf::from(std::ffi::OsString::from_vec(p)))
            .collect();
        return (!paths.is_empty() && paths.iter().all(|p| p.is_absolute()))
            .then_some(AppEvent::PinFiles(paths));
    }
    parse_ipc_command(line)
}

pub fn signal_existing_instance() {
    if let Err(err) = activate_resident(&[AppEvent::Screenshot]) {
        log::warn!("resident activation failed: {err}");
    }
}

pub fn activate_resident(events: &[AppEvent]) -> Result<(), String> {
    let path = ipc_path()?;
    for event in events {
        let command = wire_command(event)?;
        if command.len() as u64 >= MAX_COMMAND {
            return Err("IPC command too large".into());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match crate::connect_unix(&path, Some(Duration::from_secs(2))) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(40))
                }
                Err(err) => return Err(format!("{}: {err}", path.display())),
            }
        };
        writeln!(stream, "{command}").map_err(|e| e.to_string())?;
        let mut response = String::new();
        BufReader::new(stream.take(128))
            .read_line(&mut response)
            .map_err(|e| e.to_string())?;
        if response.trim() != "ok" {
            return Err(format!(
                "resident did not accept command: {}",
                response.trim()
            ));
        }
    }
    Ok(())
}

fn handle_ipc(mut stream: UnixStream, callback: &Callback) -> std::io::Result<()> {
    let timeout = Some(Duration::from_millis(500));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let mut line = String::new();
    let len = BufReader::new((&stream).take(MAX_COMMAND)).read_line(&mut line)?;
    if len as u64 >= MAX_COMMAND && !line.ends_with('\n') {
        return writeln!(stream, "error: command too large");
    }
    if line.trim() == "diagnostics" {
        return writeln!(stream, "{}", serde_json::json!(local_report()));
    }
    if let Some(event) = decode_command(line.trim_end()) {
        callback(event);
        writeln!(stream, "ok")
    } else {
        writeln!(stream, "error: unrecognized command")
    }
}

fn spawn_ipc_listener(
    socket_path: &Path,
    stop: Arc<AtomicBool>,
    callback: Callback,
) -> std::io::Result<JoinHandle<()>> {
    if socket_path
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_socket())
    {
        std::fs::remove_file(socket_path)?;
    }
    let listener = UnixListener::bind(socket_path)?;
    listener.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("iris-ipc-linux".into())
        .spawn(move || {
            while !stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(err) = handle_ipc(stream, &callback) {
                            log::debug!("IPC response: {err}");
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(40));
                    }
                    Err(err) => {
                        log::debug!("IPC accept error: {err}");
                        break;
                    }
                }
            }
        })
}

fn shortcut_id(action: HotkeyAction) -> &'static str {
    match action {
        HotkeyAction::Screenshot => "screenshot",
        HotkeyAction::PinClipboard => "pin_clipboard",
        HotkeyAction::RestorePin => "restore_pin",
    }
}

fn action_from_shortcut_id(id: &str) -> Option<AppEvent> {
    match id {
        "screenshot" => Some(AppEvent::Screenshot),
        "pin_clipboard" => Some(AppEvent::PinClipboard),
        "restore_pin" => Some(AppEvent::RestorePin),
        _ => None,
    }
}

/// Register this process with the right `app_id` so every portal request shares
/// the app's stored permissions and ScreenCast restore token.
pub(crate) async fn register_host_portal_app() {
    if let Ok(app_id) = APP_ID.parse::<ashpd::AppID>()
        && let Err(err) = ashpd::register_host_app(app_id).await
    {
        log::debug!("host portal registry register({APP_ID}) skipped: {err}");
    }
}

fn binding_state(count: usize, requested: usize) -> CapabilityState {
    if count == 0 {
        CapabilityState::Unavailable
    } else if count == requested {
        CapabilityState::Active
    } else {
        CapabilityState::Fallback
    }
}

fn report_shortcuts(shortcuts: &[ashpd::desktop::global_shortcuts::Shortcut], ids: &[&str]) {
    let bound: Vec<_> = ids
        .iter()
        .filter_map(|id| {
            let shortcut = shortcuts
                .iter()
                .find(|sc| sc.id() == *id && !sc.trigger_description().trim().is_empty())?;
            Some(format!("{id}={}", shortcut.trigger_description()))
        })
        .collect();
    let detail = format!(
        "GlobalShortcuts {}/{} · {}",
        bound.len(),
        ids.len(),
        bound.join(", ")
    );
    log::info!("{detail}");
    shortcut_status(binding_state(bound.len(), ids.len()), detail);
}

async fn run_global_shortcuts(
    callback: Callback,
    hotkeys: HotkeySettings,
    stop_rx: async_channel::Receiver<()>,
) {
    use ashpd::desktop::global_shortcuts::NewShortcut;
    let mut defs = Vec::new();
    let mut ids = Vec::new();
    for (action, binding) in hotkeys.entries() {
        if !binding.is_bound() {
            continue;
        }
        let desc = match action {
            HotkeyAction::Screenshot => iris_i18n::t("Screenshot"),
            HotkeyAction::PinClipboard => iris_i18n::t("Pin Clipboard"),
            HotkeyAction::RestorePin => iris_i18n::t("Restore Last Pin"),
        };
        let mut sc = NewShortcut::new(shortcut_id(action), desc);
        if let Some(trigger) = hotkey_to_xdg_trigger(binding) {
            sc = sc.preferred_trigger(trigger.as_str());
        }
        defs.push(sc);
        ids.push(shortcut_id(action));
    }
    if defs.is_empty() {
        shortcut_status(
            CapabilityState::Unavailable,
            iris_i18n::t("No shortcuts configured").into(),
        );
        return;
    }
    sync_gnome_stored_shortcuts(&hotkeys);
    let mut retry_delay = Duration::from_secs(1);
    loop {
        waiting_for_shortcuts();
        let stop = async {
            let _ = stop_rx.recv().await;
            Ok(false)
        };
        let run = async {
            register_host_portal_app().await;
            let portal = ashpd::desktop::global_shortcuts::GlobalShortcuts::new().await?;
            // Both CreateSession and BindShortcuts wait for a separate Response
            // signal which the old owner cannot send after a portal restart.
            let owners = portal.receive_owner_changed().await?;
            let mut active = None;
            let result = watch_shortcut_owner(owners, async {
                let session = active.insert(portal.create_session().await?);
                shortcut_session(&portal, session, &callback, &defs, &ids).await
            })
            .await;
            // Resolve permission errors before awaiting cleanup. A restart
            // during Close must not convert an explicit refusal into a retry.
            if result.is_err()
                && let Some(session) = active
            {
                let _ = session.close().await;
            }
            result
        };
        match futures_lite::future::or(stop, run).await {
            Ok(true) => retry_delay = Duration::from_secs(1),
            Ok(false) => {
                shortcut_status(
                    CapabilityState::Unavailable,
                    iris_i18n::t("Shortcut session closed").into(),
                );
                break;
            }
            Err(err) => {
                log::info!("GlobalShortcuts: {err}");
                shortcut_status(
                    CapabilityState::Unavailable,
                    format!("GlobalShortcuts · {err}"),
                );
                if !shortcut_error_is_transient(&err) {
                    break;
                }
                // The portal can start after the login service. Stop promptly
                // at shutdown even while waiting for the next attempt.
                let retry = async {
                    async_io::Timer::after(retry_delay).await;
                    true
                };
                let stopped = async {
                    let _ = stop_rx.recv().await;
                    false
                };
                if !futures_lite::future::or(stopped, retry).await {
                    break;
                }
                retry_delay = (retry_delay * 2).min(Duration::from_secs(60));
            }
        }
    }
}

/// Only retry transport and service discovery failures. A response from a
/// permission dialog, including cancellation, is final.
fn shortcut_error_is_transient(err: &ashpd::Error) -> bool {
    use zbus::DBusError;
    let dbus = match err {
        ashpd::Error::PortalNotFound(_) | ashpd::Error::NoResponse | ashpd::Error::IO(_) => {
            return true;
        }
        ashpd::Error::Zbus(e) | ashpd::Error::Portal(ashpd::PortalError::ZBus(e)) => e,
        _ => return false,
    };
    let name = match dbus {
        zbus::Error::InputOutput(_)
        | zbus::Error::Connection(..)
        | zbus::Error::InterfaceNotFound => return true,
        zbus::Error::MethodError(name, ..) => name.as_ref(),
        zbus::Error::FDO(e) => e.name(),
        _ => return false,
    };
    matches!(
        name.as_str(),
        "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.NoReply"
            | "org.freedesktop.DBus.Error.Disconnected"
            | "org.freedesktop.DBus.Error.NoServer"
            | "org.freedesktop.DBus.Error.Timeout"
            | "org.freedesktop.DBus.Error.TimedOut"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownMethod"
    )
}

fn waiting_for_shortcuts() {
    shortcut_status(
        CapabilityState::Fallback,
        iris_i18n::t("Waiting for shortcut registration").into(),
    );
}

/// Drop the old request as soon as its owner disappears. Wait for the bus
/// to report a replacement before registering with the new owner.
async fn watch_shortcut_owner<O>(
    mut owners: impl futures_util::Stream<Item = Option<O>> + Unpin,
    session: impl Future<Output = Result<(), ashpd::Error>>,
) -> Result<bool, ashpd::Error> {
    // A completed refusal or Closed signal wins even if a replacement
    // owner is already waiting in the D-Bus queue.
    let change = futures_lite::future::or(async { session.await.map(|()| None) }, async {
        Ok(owners.next().await)
    })
    .await?;
    match change {
        None => Ok(false),
        Some(Some(_)) => Ok(true),
        Some(None) => {
            waiting_for_shortcuts();
            while let Some(owner) = owners.next().await {
                if owner.is_some() {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

async fn shortcut_session<'a>(
    portal: &ashpd::desktop::global_shortcuts::GlobalShortcuts<'a>,
    session: &ashpd::desktop::Session<'a, ashpd::desktop::global_shortcuts::GlobalShortcuts<'a>>,
    callback: &Callback,
    defs: &[ashpd::desktop::global_shortcuts::NewShortcut],
    ids: &[&str],
) -> Result<(), ashpd::Error> {
    use futures_lite::future::or;

    let path = crate::portal::session_path(session)?;
    let mut closed = crate::portal::session_closed(portal, session).await?;
    let ended = async {
        // A lost stream without a Closed signal is a transport failure.
        closed
            .next()
            .await
            .map(|_| ())
            .ok_or(ashpd::Error::NoResponse)
    };
    let bind_and_listen = async {
        let mut activated = portal.receive_activated().await?;
        let mut changed = portal.receive_shortcuts_changed().await?;
        let bound = portal
            .bind_shortcuts(session, defs, None)
            .await?
            .response()?;
        report_shortcuts(bound.shortcuts(), ids);
        let mut last_fire: [Option<Instant>; 3] = [None, None, None];
        let listen = async {
            while let Some(signal) = activated.next().await {
                if signal.session_handle() != path.as_ref() {
                    continue;
                }
                let id = signal.shortcut_id();
                let Some(slot) = ids.iter().position(|&key| key == id) else {
                    continue;
                };
                let now = Instant::now();
                if last_fire[slot]
                    .is_some_and(|prev| now.duration_since(prev) < Duration::from_millis(200))
                {
                    continue;
                }
                last_fire[slot] = Some(now);
                if let Some(event) = action_from_shortcut_id(id) {
                    callback(event);
                }
            }
        };
        let changes = async {
            while let Some(update) = changed.next().await {
                if update.session_handle() == path.as_ref() {
                    report_shortcuts(update.shortcuts(), ids);
                }
            }
        };
        or(listen, changes).await;
        Err(ashpd::Error::NoResponse)
    };
    or(ended, bind_and_listen).await
}

impl PlatformService {
    pub fn start(
        on_event: impl Fn(AppEvent) + Send + Sync + 'static,
        hotkeys: HotkeySettings,
    ) -> Result<Self, String> {
        let callback: Callback = Arc::new(on_event);
        let stop = Arc::new(AtomicBool::new(false));
        let (_, socket_path) = INSTANCE_LOCK
            .get()
            .ok_or("cannot serve IPC without a resident lock")?;
        let ipc_thread = spawn_ipc_listener(socket_path, stop.clone(), callback.clone())
            .map_err(|e| format!("start resident IPC listener {}: {e}", socket_path.display()))?;
        crate::clipboard::RESIDENT_ACTIVE.store(true, Ordering::Release);
        let (tray_tx, tray_rx) = async_channel::bounded::<TrayCommand>(8);
        let tray_shutdown = tray_tx.clone();
        let tray_cb = callback.clone();
        let tray_hotkeys = hotkeys.clone();
        let tray_thread = std::thread::Builder::new()
            .name("iris-tray-linux".into())
            .spawn(move || {
                // Allow shutdown to cancel a pending D-Bus operation as well
                // as a wait for the next command.
                futures_lite::future::block_on(futures_lite::future::or(
                    tray_shutdown.closed(),
                    crate::tray::run_tray(tray_cb, tray_hotkeys, tray_rx),
                ));
            })
            .ok();

        let (shortcut_stop_tx, shortcut_thread) =
            if std::env::var_os("IRISPICK_DISABLE_GLOBAL_SHORTCUTS").is_none() {
                let (stop_tx, stop_rx) = async_channel::bounded::<()>(1);
                let sc_cb = callback;
                let sc_hotkeys = hotkeys;
                let thread = std::thread::Builder::new()
                    .name("iris-shortcuts-linux".into())
                    .spawn(move || {
                        if crate::is_x11() {
                            crate::x11_hotkeys::run(sc_cb, sc_hotkeys, stop_rx);
                        } else {
                            futures_lite::future::block_on(run_global_shortcuts(
                                sc_cb, sc_hotkeys, stop_rx,
                            ));
                        }
                    })
                    .ok();
                (Some(stop_tx), thread)
            } else {
                shortcut_status(
                    CapabilityState::Unavailable,
                    "IRISPICK_DISABLE_GLOBAL_SHORTCUTS".into(),
                );
                (None, None)
            };

        Ok(Self {
            stop,
            tray_tx,
            shortcut_stop_tx,
            ipc_thread: Some(ipc_thread),
            tray_thread,
            shortcut_thread,
            socket_path: Some(socket_path.clone()),
        })
    }
}

impl AppService for PlatformService {
    fn native_handle(&self) -> isize {
        0
    }

    fn refresh_language(&self) {
        let _ = self.tray_tx.try_send(TrayCommand::RefreshLanguage);
    }
}

impl Drop for PlatformService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Closing cannot be lost when the refresh queue is full.
        self.tray_tx.close();
        if let Some(tx) = self.shortcut_stop_tx.take() {
            let _ = tx.try_send(());
        }
        crate::clipboard::RESIDENT_ACTIVE.store(false, Ordering::Release);
        crate::clipboard::release_owner();
        if let Some(socket_path) = self.socket_path.take() {
            let _ = std::fs::remove_file(&socket_path);
        }
        if let Some(handle) = self.ipc_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.tray_thread.take() {
            let _ = handle.join();
        }
        // GlobalShortcuts may still be waiting on a user portal dialog; don't hang exit.
        drop(self.shortcut_thread.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iris_config::Modifier;

    #[test]
    fn distinguishes_actual_partial_and_missing_shortcut_grants() {
        assert_eq!(binding_state(0, 0), CapabilityState::Unavailable);
        assert_eq!(binding_state(0, 3), CapabilityState::Unavailable);
        assert_eq!(binding_state(1, 3), CapabilityState::Fallback);
        assert_eq!(binding_state(2, 2), CapabilityState::Active);
    }

    #[test]
    fn shortcut_registration_waits_for_a_replacement_owner() {
        use futures_lite::future::{block_on, pending, poll_once};
        block_on(async {
            let (tx, rx) = async_channel::unbounded();
            let mut registration = std::pin::pin!(watch_shortcut_owner(Box::pin(rx), pending()));
            assert!(poll_once(&mut registration).await.is_none());
            tx.try_send(None).unwrap();
            assert!(poll_once(&mut registration).await.is_none());
            tx.try_send(Some(":1.23")).unwrap();
            assert!(poll_once(&mut registration).await.unwrap().unwrap());

            let replaced = futures_util::stream::iter([Some(":1.24")]);
            assert!(watch_shortcut_owner(replaced, pending()).await.unwrap());
            let disconnected = futures_util::stream::iter([None::<&str>]);
            assert!(!watch_shortcut_owner(disconnected, pending()).await.unwrap());
        });
    }

    #[test]
    fn shortcut_registration_does_not_retry_closed_or_refused_sessions() {
        use futures_lite::future::{block_on, ready};
        block_on(async {
            let owners = || futures_util::stream::pending::<Option<&str>>();
            assert!(!watch_shortcut_owner(owners(), ready(Ok(()))).await.unwrap());
            let refusal = ashpd::PortalError::NotAllowed("declined".into());
            let result = watch_shortcut_owner(owners(), ready(Err(refusal.into()))).await;
            assert!(matches!(
                result,
                Err(ashpd::Error::Portal(ashpd::PortalError::NotAllowed(_)))
            ));
            let replaced = || futures_util::stream::iter([Some(":1.55")]);
            assert!(
                !watch_shortcut_owner(replaced(), ready(Ok(())))
                    .await
                    .unwrap()
            );
            let denied = ashpd::desktop::ResponseError::Cancelled;
            let result = watch_shortcut_owner(replaced(), ready(Err(denied.into()))).await;
            assert!(!shortcut_error_is_transient(&result.unwrap_err()));
        });
    }

    #[test]
    fn shortcut_retries_are_limited_to_service_and_transport_errors() {
        use ashpd::{Error, PortalError};
        assert!(shortcut_error_is_transient(&Error::NoResponse));
        assert!(shortcut_error_is_transient(&Error::PortalNotFound(
            "org.freedesktop.portal.GlobalShortcuts".try_into().unwrap()
        )));
        assert!(shortcut_error_is_transient(
            &zbus::fdo::Error::ServiceUnknown("starting".into()).into()
        ));
        assert!(shortcut_error_is_transient(
            &PortalError::ZBus(zbus::fdo::Error::NoReply("restarting".into()).into()).into()
        ));
        assert!(!shortcut_error_is_transient(
            &zbus::fdo::Error::AccessDenied("denied".into()).into()
        ));
        assert!(!shortcut_error_is_transient(
            &PortalError::NotAllowed("declined".into()).into()
        ));
        assert!(!shortcut_error_is_transient(
            &PortalError::Cancelled("cancelled".into()).into()
        ));
    }

    #[test]
    fn resolves_runtime_ipc_paths() {
        let runtime = Some(Path::new("/run/user/1000"));
        let desktop = display_key("wl", b"wayland-0");
        assert_eq!(
            wayland_key(Path::new("/run/user/1000/wayland-0"), runtime, true),
            desktop
        );
        let fallback = |dir: &str| wayland_key(Path::new("wayland-0"), Some(Path::new(dir)), false);
        assert_ne!(fallback("/tmp/session-a"), fallback("/tmp/session-b"));
        let (lock, sock, needs_private) = runtime_ipc_paths_from(runtime, 1000, &desktop);
        assert_eq!(
            lock,
            PathBuf::from("/run/user/1000/irispick-wl-wayland-0.lock")
        );
        assert_eq!(
            sock,
            PathBuf::from("/run/user/1000/irispick-wl-wayland-0.sock")
        );
        assert!(!needs_private);
        for remote in [
            display_key("x11", b":0"),
            display_key("wl", b"wayland-1"),
            display_key("fd", b"0"),
        ] {
            let (other_lock, other_sock, _) = runtime_ipc_paths_from(runtime, 1000, &remote);
            assert_ne!(lock, other_lock);
            assert_ne!(sock, other_sock);
        }
        let x11 = display_key("x11", b":0.0");
        let (fallback_lock, fallback_sock, needs_private) = runtime_ipc_paths_from(None, 42, &x11);
        assert!(fallback_lock.ends_with("irispick-42/irispick-x11-:0.0.lock"));
        assert!(fallback_sock.ends_with("irispick-42/irispick-x11-:0.0.sock"));
        assert!(needs_private);
        let unusual = display_key("wl", b"/tmp/session/../name\xff");
        assert!(!unusual.contains('/'));
        assert_eq!(unusual, display_key("wl", b"/tmp/session/../name\xff"));
        assert_ne!(unusual, display_key("wl", b"/tmp/session/../name\xfe"));
        assert!(display_key("wl", &[b'x'; 200]).len() < 48);
    }

    #[test]
    fn full_listen_backlog_does_not_block_a_client() {
        let path = std::env::temp_dir().join(format!("iris-busy-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        rustix::net::listen(&listener, 1).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let target = path.clone();
        let worker = std::thread::spawn(move || {
            let mut pending = Vec::new();
            for _ in 0..8 {
                match crate::connect_unix(&target, Some(Duration::from_millis(100))) {
                    Ok(client) => pending.push(client),
                    Err(err) => {
                        let _ = tx.send((pending.len(), err.kind()));
                        break;
                    }
                }
            }
        });
        let result = rx.recv_timeout(Duration::from_secs(2));
        drop(listener);
        std::fs::remove_file(path).unwrap();
        worker.join().unwrap();
        let (queued, error) = result.unwrap();
        assert!(queued > 0);
        assert_eq!(error, std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn lock_detects_startup_before_ipc_and_reports_actual_failures() {
        let dir = std::env::temp_dir().join(format!("iris-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.lock");
        let owner = try_instance_lock(&path).unwrap().unwrap();
        assert!(try_instance_lock(&path).unwrap().is_none());
        assert!(try_instance_lock(&dir).is_err());
        let stop = Arc::new(AtomicBool::new(false));
        assert!(spawn_ipc_listener(&path, stop, Arc::new(|_| {})).is_err());
        assert!(path.is_file());
        drop(owner);
        assert!(try_instance_lock(&path).unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shutdown_closes_even_a_full_tray_queue() {
        let (tray_tx, tray_rx) = async_channel::bounded(1);
        assert!(tray_tx.try_send(TrayCommand::RefreshLanguage).is_ok());
        let observer = tray_tx.clone();
        drop(PlatformService {
            stop: Arc::new(AtomicBool::new(false)),
            tray_tx,
            shortcut_stop_tx: None,
            ipc_thread: None,
            tray_thread: None,
            shortcut_thread: None,
            socket_path: None,
        });
        assert!(observer.is_closed());
        assert!(tray_rx.try_recv().is_ok());
        assert!(matches!(
            tray_rx.try_recv(),
            Err(async_channel::TryRecvError::Closed)
        ));
    }

    #[test]
    fn ensures_private_ipc_dir_and_rejects_symlink() {
        let uid = unsafe { libc::getuid() };
        let base = std::env::temp_dir().join(format!("irispick-svc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let real_dir = base.join("private");
        ensure_private_ipc_dir(&real_dir, uid).unwrap();
        let meta = std::fs::symlink_metadata(&real_dir).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o700);

        let link = base.join("link");
        std::os::unix::fs::symlink(&real_dir, &link).unwrap();
        assert!(ensure_private_ipc_dir(&link, uid).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ipc_payloads_roundtrip_without_shell_or_utf8_conversion() {
        for event in [
            AppEvent::TrayPinClipboard,
            AppEvent::PinText("图\\示\ntext".repeat(100)),
            AppEvent::PinFiles(vec![PathBuf::from(std::ffi::OsString::from_vec(vec![
                b'/', 255,
            ]))]),
        ] {
            let wire = wire_command(&event).unwrap();
            assert!(!wire.contains('\n'));
            assert_eq!(decode_command(&wire), Some(event));
        }
        assert_eq!(decode_command("pin-files [[97]]"), None);
        assert_eq!(decode_command("pin-text missing"), None);
    }

    #[test]
    fn ipc_accepts_one_framed_action_and_reports_without_activation() {
        let (tx, rx) = std::sync::mpsc::channel();
        let callback: Callback = Arc::new(move |event| tx.send(event).unwrap());
        let send = |line: &str| {
            let (mut client, server) = UnixStream::pair().unwrap();
            writeln!(client, "{line}").unwrap();
            handle_ipc(server, &callback).unwrap();
            let mut reply = String::new();
            client.read_to_string(&mut reply).unwrap();
            reply
        };
        let event = AppEvent::PinText("two\nlines".into());
        assert_eq!(send(&wire_command(&event).unwrap()), "ok\n");
        assert_eq!(rx.try_recv().unwrap(), event);
        assert!(send("pin-files [[97]]").starts_with("error:"));
        serde_json::from_str::<Vec<CapabilityItem>>(&send("diagnostics")).unwrap();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn parses_ipc_commands() {
        assert_eq!(
            parse_ipc_command("screenshot\n"),
            Some(AppEvent::Screenshot)
        );
        assert_eq!(
            parse_ipc_command("pin-clipboard"),
            Some(AppEvent::PinClipboard)
        );
        assert_eq!(parse_ipc_command("restore_pin"), Some(AppEvent::RestorePin));
        assert_eq!(parse_ipc_command("toggle-pins"), Some(AppEvent::TogglePins));
        assert_eq!(parse_ipc_command("settings"), Some(AppEvent::Settings));
        assert_eq!(parse_ipc_command("about"), Some(AppEvent::About));
        assert_eq!(parse_ipc_command("quit"), Some(AppEvent::Quit));
        assert_eq!(parse_ipc_command("unknown"), None);
    }

    #[test]
    fn converts_hotkey_to_xdg_trigger() {
        let alt_shift_1 = Hotkey {
            modifiers: Modifier {
                alt: true,
                shift: true,
                ..Modifier::NONE
            },
            key: "1".into(),
        };
        assert_eq!(
            hotkey_to_xdg_trigger(&alt_shift_1).as_deref(),
            Some("ALT+SHIFT+1")
        );

        let ctrl_a = Hotkey {
            modifiers: Modifier {
                control: true,
                ..Modifier::NONE
            },
            key: "A".into(),
        };
        assert_eq!(hotkey_to_xdg_trigger(&ctrl_a).as_deref(), Some("CTRL+a"));

        let f1 = Hotkey {
            modifiers: Modifier::NONE,
            key: "F1".into(),
        };
        assert_eq!(hotkey_to_xdg_trigger(&f1).as_deref(), Some("F1"));

        let empty = Hotkey {
            modifiers: Modifier::NONE,
            key: String::new(),
        };
        assert_eq!(hotkey_to_xdg_trigger(&empty), None);
    }

    #[test]
    fn formats_gnome_stored_shortcuts() {
        let hotkeys = HotkeySettings {
            screenshot: Hotkey {
                modifiers: Modifier {
                    control: true,
                    alt: true,
                    ..Modifier::NONE
                },
                key: "A".into(),
            },
            pin_clipboard: Hotkey {
                modifiers: Modifier {
                    control: true,
                    alt: true,
                    ..Modifier::NONE
                },
                key: "Q".into(),
            },
            restore_pin: Hotkey {
                modifiers: Modifier::NONE,
                key: String::new(),
            },
        };
        let value = gnome_stored_shortcuts_value(&hotkeys);
        assert!(value.starts_with("@a(sa{sv}) ["));
        assert!(value.contains(
            "('screenshot', {'shortcuts': <['<Control><Alt>a']>, 'description': <'Screenshot'>})"
        ));
        assert!(value.contains("('pin_clipboard', {'shortcuts': <['<Control><Alt>q']>, 'description': <'Pin Clipboard'>})"));
        assert!(value.contains(
            "('restore_pin', {'shortcuts': <@as []>, 'description': <'Restore Last Pin'>})"
        ));
        assert_eq!(gvariant_quote("a'b"), "'a\\'b'");
    }
}
