//! Resident Linux service:
//!
//! - Single-instance `flock` lock and Unix domain socket IPC
//!   (`$XDG_RUNTIME_DIR/irispick.{lock,sock}`)
//! - `org.kde.StatusNotifierItem` + `com.canonical.dbusmenu` tray icon
//! - `org.freedesktop.portal.GlobalShortcuts` listener (degrades cleanly when
//!   unavailable or declined)

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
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

static INSTANCE_LOCK: OnceLock<File> = OnceLock::new();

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
            "{name} · {} · {}×{} · {:?}",
            frame.monitor.device_name, frame.width, frame.height, frame.format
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
pub(crate) fn record_import() {
    status().import = Some(CapabilityItem {
        name: "GPU zero-copy".into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("Vulkan DMA-BUF import succeeded").into(),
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

pub fn resident_running() -> bool {
    runtime_report().is_some()
}

/// CLI diagnostics run in a different process. Only report observed state
/// from a live daemon, never infer grants from the installed interfaces.
pub(crate) fn runtime_report() -> Option<Vec<CapabilityItem>> {
    let (_, path) = runtime_ipc_paths()?;
    let mut stream = UnixStream::connect(path).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(350)))
        .ok()?;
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

fn runtime_ipc_paths_from(runtime_dir: Option<&str>, uid: u32) -> (PathBuf, PathBuf, bool) {
    if let Some(dir) = runtime_dir.filter(|dir| !dir.is_empty()) {
        let base = PathBuf::from(dir);
        return (
            base.join("irispick.lock"),
            base.join("irispick.sock"),
            false,
        );
    }
    let private_dir = std::env::temp_dir().join(format!("irispick-{uid}"));
    (
        private_dir.join("irispick.lock"),
        private_dir.join("irispick.sock"),
        true,
    )
}

fn runtime_ipc_paths() -> Option<(PathBuf, PathBuf)> {
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok();
    let uid = unsafe { libc::getuid() };
    // Pin commands can contain private text or local file paths. An invalid
    // XDG_RUNTIME_DIR must not expose the socket in a shared directory.
    let private = runtime.as_deref().filter(|dir| {
        let path = Path::new(dir);
        path.is_absolute()
            && path
                .metadata()
                .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
    });
    let (lock, sock, needs_private_dir) = runtime_ipc_paths_from(private, uid);
    if needs_private_dir
        && let Some(parent) = lock.parent()
        && let Err(err) = ensure_private_ipc_dir(parent, uid)
    {
        log::warn!("refusing insecure fallback IPC directory: {err}");
        return None;
    }
    Some((lock, sock))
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

/// Acquire the per-user single-instance `flock` lock. Returns `false` when
/// another resident IrisPick instance is already running.
pub fn acquire_single_instance() -> bool {
    let Some((lock_path, _)) = runtime_ipc_paths() else {
        return true;
    };
    if let Some(parent) = lock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(file) = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
    else {
        return true;
    };
    let ok = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if ok {
        let _ = INSTANCE_LOCK.set(file);
    }
    ok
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
    let (_, path) = runtime_ipc_paths().ok_or("no IPC directory")?;
    for event in events {
        let command = wire_command(event)?;
        if command.len() as u64 >= MAX_COMMAND {
            return Err("IPC command too large".into());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match UnixStream::connect(&path) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(40))
                }
                Err(err) => return Err(format!("{}: {err}", path.display())),
            }
        };
        let timeout = Some(Duration::from_secs(2));
        stream
            .set_write_timeout(timeout)
            .map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(timeout)
            .map_err(|e| e.to_string())?;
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
    socket_path: PathBuf,
    stop: Arc<AtomicBool>,
    callback: Callback,
) -> Option<JoinHandle<()>> {
    if INSTANCE_LOCK.get().is_none() {
        log::error!("cannot serve IPC without a resident lock");
        return None;
    }
    let _ = std::fs::remove_file(&socket_path);
    if let Some(parent) = socket_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let listener = match UnixListener::bind(&socket_path) {
        Ok(listener) => listener,
        Err(err) => {
            log::warn!("IPC socket bind failed ({}): {err}", socket_path.display());
            return None;
        }
    };
    let _ = listener.set_nonblocking(true);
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
        .ok()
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
            watch_shortcut_owner(owners, shortcut_session(&portal, &callback, &defs, &ids)).await
        };
        match futures_lite::future::or(stop, run).await {
            Ok(true) => continue,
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
                break;
            }
        }
    }
}

fn waiting_for_shortcuts() {
    shortcut_status(
        CapabilityState::Fallback,
        iris_i18n::t("Waiting for shortcut registration").into(),
    );
}

/// Drop the old request as soon as its owner disappears. Retry only when
/// the bus reports a replacement. A closed session or refusal is final.
async fn watch_shortcut_owner<O>(
    mut owners: impl futures_util::Stream<Item = Option<O>> + Unpin,
    session: impl Future<Output = Result<(), ashpd::Error>>,
) -> Result<bool, ashpd::Error> {
    let change = futures_lite::future::or(async { Ok(owners.next().await) }, async {
        session.await.map(|()| None)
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

async fn shortcut_session(
    portal: &ashpd::desktop::global_shortcuts::GlobalShortcuts<'_>,
    callback: &Callback,
    defs: &[ashpd::desktop::global_shortcuts::NewShortcut],
    ids: &[&str],
) -> Result<(), ashpd::Error> {
    use futures_lite::future::or;

    let session = portal.create_session().await?;
    let mut closed = session.receive_closed().await?;
    let ended = async {
        let _ = closed.next().await;
        Ok(())
    };
    let bind_and_listen = async {
        let mut activated = portal.receive_activated().await?;
        let mut changed = portal.receive_shortcuts_changed().await?;
        let bound = portal
            .bind_shortcuts(&session, defs, None)
            .await?
            .response()?;
        report_shortcuts(bound.shortcuts(), ids);
        let mut last_fire: [Option<Instant>; 3] = [None, None, None];
        let listen = async {
            while let Some(signal) = activated.next().await {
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
                report_shortcuts(update.shortcuts(), ids);
            }
        };
        or(listen, changes).await;
        Ok(())
    };
    let result = or(ended, bind_and_listen).await;
    let _ = session.close().await;
    result
}

impl PlatformService {
    pub fn start(
        on_event: impl Fn(AppEvent) + Send + Sync + 'static,
        hotkeys: HotkeySettings,
    ) -> Result<Self, String> {
        crate::clipboard::RESIDENT_ACTIVE.store(true, Ordering::Release);
        let callback: Callback = Arc::new(on_event);
        let stop = Arc::new(AtomicBool::new(false));
        let socket_path = runtime_ipc_paths().map(|(_, sock)| sock);

        let ipc_thread = socket_path
            .as_ref()
            .and_then(|path| spawn_ipc_listener(path.clone(), stop.clone(), callback.clone()));

        if ipc_thread.is_none() {
            crate::clipboard::RESIDENT_ACTIVE.store(false, Ordering::Release);
            return Err("cannot start resident IPC listener".into());
        }
        let (tray_tx, tray_rx) = async_channel::bounded::<TrayCommand>(8);
        let tray_cb = callback.clone();
        let tray_hotkeys = hotkeys.clone();
        let tray_thread = std::thread::Builder::new()
            .name("iris-tray-linux".into())
            .spawn(move || {
                futures_lite::future::block_on(crate::tray::run_tray(
                    tray_cb,
                    tray_hotkeys,
                    tray_rx,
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
            ipc_thread,
            tray_thread,
            shortcut_thread,
            socket_path,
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
        let _ = self.tray_tx.try_send(TrayCommand::Shutdown);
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
        });
    }

    #[test]
    fn resolves_runtime_ipc_paths() {
        let (lock, sock, needs_private) = runtime_ipc_paths_from(Some("/run/user/1000"), 1000);
        assert_eq!(lock, PathBuf::from("/run/user/1000/irispick.lock"));
        assert_eq!(sock, PathBuf::from("/run/user/1000/irispick.sock"));
        assert!(!needs_private);

        let (fallback_lock, fallback_sock, needs_private) = runtime_ipc_paths_from(None, 42);
        assert!(fallback_lock.ends_with("irispick-42/irispick.lock"));
        assert!(fallback_sock.ends_with("irispick-42/irispick.sock"));
        assert!(needs_private);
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
