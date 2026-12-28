//! Resident Linux service:
//!
//! - Single-instance `flock` lock and Unix domain socket IPC
//!   (`$XDG_RUNTIME_DIR/irispick.{lock,sock}`)
//! - `org.kde.StatusNotifierItem` + `com.canonical.dbusmenu` tray icon
//! - `org.freedesktop.portal.GlobalShortcuts` listener (degrades cleanly when
//!   unavailable or declined)

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use iris_config::{Hotkey, HotkeyAction, HotkeySettings};
use iris_platform::{AppEvent, AppService};

use crate::tray::TrayCommand;

pub const APP_ID: &str = "io.github.irispick.IrisPick";

type Callback = Arc<dyn Fn(AppEvent) + Send + Sync + 'static>;

static INSTANCE_LOCK: OnceLock<File> = OnceLock::new();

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
    let (lock, sock, needs_private_dir) = runtime_ipc_paths_from(runtime.as_deref(), uid);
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

/// Ask an already-running resident instance to open a screenshot.
pub fn signal_existing_instance() {
    let Some((_, socket_path)) = runtime_ipc_paths() else {
        return;
    };
    for _ in 0..20 {
        if let Ok(mut stream) = UnixStream::connect(&socket_path)
            && stream.write_all(b"screenshot\n").is_ok()
        {
            log::info!(
                "signaled existing IrisPick instance via {}",
                socket_path.display()
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    log::warn!(
        "could not reach existing IrisPick instance at {}",
        socket_path.display()
    );
}

fn spawn_ipc_listener(
    socket_path: PathBuf,
    stop: Arc<AtomicBool>,
    callback: Callback,
) -> Option<JoinHandle<()>> {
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
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut buf = [0u8; 128];
                        if let Ok(n) = stream.read(&mut buf)
                            && let Ok(text) = std::str::from_utf8(&buf[..n])
                            && let Some(event) = parse_ipc_command(text)
                        {
                            callback(event);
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

async fn run_global_shortcuts(
    callback: Callback,
    hotkeys: HotkeySettings,
    stop_rx: async_channel::Receiver<()>,
) {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};

    register_host_portal_app().await;
    sync_gnome_stored_shortcuts(&hotkeys);

    let portal = match GlobalShortcuts::new().await {
        Ok(portal) => portal,
        Err(err) => {
            log::info!("GlobalShortcuts portal unavailable: {err}");
            return;
        }
    };
    let session = match portal.create_session().await {
        Ok(session) => session,
        Err(err) => {
            log::info!("GlobalShortcuts session unavailable: {err}");
            return;
        }
    };

    let mut defs = Vec::new();
    for (action, binding) in hotkeys.entries() {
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
    }

    let mut activated = match portal.receive_activated().await {
        Ok(stream) => stream,
        Err(err) => {
            log::info!("GlobalShortcuts receive_activated failed: {err}");
            let _ = session.close().await;
            return;
        }
    };

    match portal.bind_shortcuts(&session, &defs, None).await {
        Ok(req) => match req.response() {
            Ok(bound) => log::info!(
                "GlobalShortcuts bound {} shortcut(s): {}",
                bound.shortcuts().len(),
                bound
                    .shortcuts()
                    .iter()
                    .map(|shortcut| format!("{}={}", shortcut.id(), shortcut.trigger_description()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Err(err) => {
                log::info!("GlobalShortcuts bind declined/unsupported: {err}");
                let _ = session.close().await;
                return;
            }
        },
        Err(err) => {
            log::info!("GlobalShortcuts bind request failed: {err}");
            let _ = session.close().await;
            return;
        }
    }

    let mut last_fire: [Option<Instant>; 3] = [None, None, None];
    loop {
        enum Next {
            Signal(Option<ashpd::desktop::global_shortcuts::Activated>),
            Stop,
        }
        let next =
            futures_lite::future::or(async { Next::Signal(activated.next().await) }, async {
                let _ = stop_rx.recv().await;
                Next::Stop
            })
            .await;
        let Next::Signal(Some(signal)) = next else {
            break;
        };
        let id = signal.shortcut_id();
        let slot = match id {
            "screenshot" => 0,
            "pin_clipboard" => 1,
            "restore_pin" => 2,
            _ => continue,
        };
        let now = Instant::now();
        if last_fire[slot].is_some_and(|prev| now.duration_since(prev) < Duration::from_millis(200))
        {
            continue;
        }
        last_fire[slot] = Some(now);
        if let Some(event) = action_from_shortcut_id(id) {
            callback(event);
        }
    }
    let _ = session.close().await;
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
                        futures_lite::future::block_on(run_global_shortcuts(
                            sc_cb, sc_hotkeys, stop_rx,
                        ));
                    })
                    .ok();
                (Some(stop_tx), thread)
            } else {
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
