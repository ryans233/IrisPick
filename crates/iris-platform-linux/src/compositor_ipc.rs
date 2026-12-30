//! Shared IPC clients for Wayland compositor sockets (Niri, Hyprland, Sway).
//!
//! `wm`, `display` and `ui_detect` query the same compositors. Keeping socket
//! discovery and request framing here avoids three drifting copies of the
//! wire protocols.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Maximum accepted Sway/i3 reply payload.
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;

pub(crate) fn connect_ipc(path: &Path) -> Option<UnixStream> {
    crate::connect_unix(path, Some(Duration::from_millis(150))).ok()
}

pub(crate) fn niri_socket_path() -> Option<PathBuf> {
    std::env::var_os("NIRI_SOCKET")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

/// Candidate Hyprland command sockets, in lookup order.
pub(crate) fn hyprland_socket_candidates() -> Vec<PathBuf> {
    let Some(sig) = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty())
    else {
        return Vec::new();
    };
    let sig = sig.to_string_lossy();
    let mut candidates = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        candidates.push(
            PathBuf::from(runtime)
                .join("hypr")
                .join(sig.as_ref())
                .join(".socket.sock"),
        );
    }
    candidates.push(
        PathBuf::from("/tmp/hypr")
            .join(sig.as_ref())
            .join(".socket.sock"),
    );
    candidates
}

pub(crate) fn hyprland_socket_path() -> Option<PathBuf> {
    hyprland_socket_candidates()
        .into_iter()
        .find(|p| p.exists())
}

pub(crate) fn sway_socket_path() -> Option<PathBuf> {
    std::env::var_os("SWAYSOCK")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

/// Send one Niri request (`"Request"` plus newline) and read one reply line.
pub(crate) fn niri_request(socket: &Path, request: &str) -> Option<String> {
    let mut stream = connect_ipc(socket)?;
    stream.write_all(request.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    Some(line)
}

/// Send one Hyprland request and read the complete reply body.
pub(crate) fn hyprland_request(socket: &Path, request: &str) -> Option<String> {
    let mut stream = connect_ipc(socket)?;
    stream.write_all(request.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut body = String::new();
    stream.read_to_string(&mut body).ok()?;
    Some(body)
}

/// Send one `i3-ipc` message (Sway/i3) and return its UTF-8 reply payload.
pub(crate) fn sway_request(socket: &Path, msg_type: u32, payload: &[u8]) -> Option<String> {
    const MAGIC: &[u8; 6] = b"i3-ipc";
    let mut stream = connect_ipc(socket)?;
    let mut header = [0u8; 14];
    header[..6].copy_from_slice(MAGIC);
    header[6..10].copy_from_slice(&(payload.len() as u32).to_ne_bytes());
    header[10..14].copy_from_slice(&msg_type.to_ne_bytes());
    stream.write_all(&header).ok()?;
    if !payload.is_empty() {
        stream.write_all(payload).ok()?;
    }
    stream.flush().ok()?;
    stream.read_exact(&mut header).ok()?;
    if &header[..6] != MAGIC {
        return None;
    }
    let len = u32::from_ne_bytes([header[6], header[7], header[8], header[9]]) as usize;
    if len == 0 || len > MAX_REPLY_BYTES {
        return None;
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}
