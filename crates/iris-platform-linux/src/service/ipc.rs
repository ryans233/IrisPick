//! Per-display resident lock, Unix command socket and IPC framing.

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use iris_platform::AppEvent;

use super::{Callback, INSTANCE_LOCK, local_report};

pub(super) fn ensure_private_ipc_dir(dir: &Path, uid: u32) -> Result<(), String> {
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

pub(super) fn display_key(backend: &str, display: &[u8]) -> String {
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

pub(super) fn wayland_key(display: &Path, runtime: Option<&Path>, private: bool) -> String {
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

pub(super) fn session_key(runtime: Option<&Path>, private: bool) -> Result<String, String> {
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

pub(super) fn runtime_ipc_paths_from(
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

pub(super) fn runtime_ipc_paths() -> Result<(PathBuf, PathBuf), String> {
    let runtime = crate::sandbox::runtime_dir();
    let uid = unsafe { libc::getuid() };
    if crate::sandbox::flatpak_app_id().is_some()
        && let Some(app_runtime) = runtime.as_deref()
    {
        // Other instances of the same Flatpak share this host directory even
        // though each invocation has a private XDG_RUNTIME_DIR.
        ensure_private_ipc_dir(app_runtime, uid)?;
    }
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

pub(super) fn parse_ipc_command(raw: &str) -> Option<AppEvent> {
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

pub(super) fn try_instance_lock(lock_path: &Path) -> Result<Option<File>, String> {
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

pub(super) fn wire_command(event: &AppEvent) -> Result<String, String> {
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

pub(super) fn decode_command(line: &str) -> Option<AppEvent> {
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

pub(super) fn handle_ipc(mut stream: UnixStream, callback: &Callback) -> std::io::Result<()> {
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

pub(super) fn spawn_ipc_listener(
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
