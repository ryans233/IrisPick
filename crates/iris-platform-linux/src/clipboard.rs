//! Wayland data-control and X11/XWayland clipboard ownership.
//!
//! In resident mode (`RESIDENT_ACTIVE == true`), selections are served on an
//! in-process background thread. In one-shot CLI mode (`--overlay`), a tiny
//! self-reexec helper (`IRISPICK_INTERNAL_CLIPBOARD_SERVE=1`) holds the
//! selection alive after the main process exits.

use std::borrow::Cow;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use arboard::{ImageData, SetExtLinux};
use iris_core::export::encode_sdr_png;
use iris_core::pin::{PinImage, decode_image_bytes};
use iris_platform::Clipboard;
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use wl_clipboard_rs::copy::{MimeSource, MimeType as CopyMimeType, Options as CopyOptions, Source};
use wl_clipboard_rs::paste::{
    ClipboardType, Error as PasteError, MimeType as PasteMimeType, Seat, get_contents,
};

/// Set to `true` once the resident `PlatformService` is running so clipboard
/// offers stay alive in-process instead of spawning a one-shot helper.
pub(crate) static RESIDENT_ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) const HELPER_ENV: &str = "IRISPICK_INTERNAL_CLIPBOARD_SERVE";

const URI_PATH_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

// The resident may release its capture backend as soon as an overlay closes.
// X11 selection ownership must outlive that backend, including with park_secs=0.
static FALLBACK: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

pub(crate) fn release_owner() {
    FALLBACK.lock().unwrap_or_else(|e| e.into_inner()).take();
}

pub struct LinuxClipboard;

impl Default for LinuxClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxClipboard {
    pub fn new() -> Self {
        Self
    }

    fn with_fallback<T>(
        &self,
        f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
    ) -> Result<T, String> {
        let mut guard = FALLBACK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.is_none() {
            *guard = Some(arboard::Clipboard::new().map_err(|err| err.to_string())?);
        }
        let clipboard = guard.as_mut().expect("clipboard initialized");
        f(clipboard).map_err(|err| err.to_string())
    }
}

/// Encode a filesystem path into a `file://` URI, percent-encoding unsafe
/// characters and non-ASCII bytes while keeping `/` intact.
pub fn file_to_uri(path: &Path) -> Result<String, String> {
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::fs::canonicalize(path)
            .map_err(|err| format!("canonicalize {}: {err}", path.display()))?
    };
    let text = resolved
        .to_str()
        .ok_or_else(|| "file path is not valid UTF-8".to_string())?;
    if !text.starts_with('/') {
        return Err(format!("expected absolute POSIX path, got {text}"));
    }
    let encoded: String = text
        .split('/')
        .map(|segment| utf8_percent_encode(segment, URI_PATH_ENCODE_SET).to_string())
        .collect::<Vec<_>>()
        .join("/");
    Ok(format!("file://{encoded}"))
}

/// Parse `text/uri-list` or `x-special/gnome-copied-files` payloads into local
/// filesystem paths.
pub fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "copy" || trimmed == "cut" {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("file://") else {
            continue;
        };
        let path_part = if let Some(after_localhost) = rest.strip_prefix("localhost/") {
            format!("/{after_localhost}")
        } else if rest.starts_with('/') {
            rest.to_owned()
        } else {
            continue;
        };
        if let Ok(decoded) = percent_decode_str(&path_part).decode_utf8() {
            out.push(PathBuf::from(decoded.into_owned()));
        }
    }
    out
}

fn encode_entries(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let count = u32::try_from(entries.len()).map_err(|_| "too many MIME entries".to_string())?;
    buf.extend_from_slice(&count.to_le_bytes());
    for (mime, data) in entries {
        let mime_len = u32::try_from(mime.len()).map_err(|_| "MIME type too long".to_string())?;
        let data_len =
            u32::try_from(data.len()).map_err(|_| "clipboard payload too large".to_string())?;
        buf.extend_from_slice(&mime_len.to_le_bytes());
        buf.extend_from_slice(mime.as_bytes());
        buf.extend_from_slice(&data_len.to_le_bytes());
        buf.extend_from_slice(data);
    }
    Ok(buf)
}

fn decode_entries(mut reader: impl Read) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .map_err(|err| format!("read count: {err}"))?;
    let count = u32::from_le_bytes(len_buf) as usize;
    if count > 64 {
        return Err(format!("invalid MIME entry count: {count}"));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        reader
            .read_exact(&mut len_buf)
            .map_err(|err| format!("read mime len: {err}"))?;
        let mime_len = u32::from_le_bytes(len_buf) as usize;
        if mime_len == 0 || mime_len > 256 {
            return Err(format!("invalid MIME len: {mime_len}"));
        }
        let mut mime_bytes = vec![0u8; mime_len];
        reader
            .read_exact(&mut mime_bytes)
            .map_err(|err| format!("read mime: {err}"))?;
        let mime =
            String::from_utf8(mime_bytes).map_err(|err| format!("invalid MIME UTF-8: {err}"))?;

        reader
            .read_exact(&mut len_buf)
            .map_err(|err| format!("read data len: {err}"))?;
        let data_len = u32::from_le_bytes(len_buf) as usize;
        if data_len > 256 * 1024 * 1024 {
            return Err(format!("clipboard payload too large: {data_len}"));
        }
        let mut data = vec![0u8; data_len];
        reader
            .read_exact(&mut data)
            .map_err(|err| format!("read data: {err}"))?;
        entries.push((mime, data));
    }
    Ok(entries)
}

fn build_sources(entries: Vec<(String, Vec<u8>)>) -> Vec<MimeSource> {
    entries
        .into_iter()
        .map(|(mime, data)| MimeSource {
            source: Source::Bytes(data.into_boxed_slice()),
            mime_type: CopyMimeType::Specific(mime),
        })
        .collect()
}

fn copy_multi_wl(entries: Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let mut opts = CopyOptions::new();
    opts.omit_additional_text_mime_types(true);
    opts.copy_multi(build_sources(entries))
        .map_err(|err| err.to_string())
}

fn spawn_clipboard_helper(entries: &[(String, Vec<u8>)]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|err| format!("current_exe: {err}"))?;
    let payload = encode_entries(entries)?;
    let mut child = Command::new(exe)
        .env(HELPER_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("spawn clipboard helper: {err}"))?;
    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "clipboard helper stdin missing".to_string())?;
        stdin
            .write_all(&payload)
            .map_err(|err| format!("write clipboard payload: {err}"))?;
    }
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "clipboard helper stdout missing".to_string())?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut ack = [0u8; 1];
        let ok = stdout.read_exact(&mut ack).is_ok() && ack[0] == b'1';
        let _ = tx.send(ok);
    });
    match rx.recv_timeout(Duration::from_secs(4)) {
        Ok(true) => Ok(()),
        Ok(false) => {
            let _ = child.kill();
            let _ = child.wait();
            Err("clipboard helper declined ownership".into())
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Err("clipboard helper timed out".into())
        }
    }
}

fn acknowledge_ownership() -> Result<(), String> {
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(b"1")
        .and_then(|()| stdout.flush())
        .map_err(|err| format!("clipboard acknowledgement: {err}"))
}

enum X11Payload {
    Image(PinImage),
    Files(Vec<PathBuf>),
    Text(String),
}

fn x11_payload(entries: Vec<(String, Vec<u8>)>) -> Result<X11Payload, String> {
    // File offers also carry a text fallback. Preserve attachment semantics.
    for (mime, data) in &entries {
        if mime == "image/png" {
            return decode_image_bytes(data).map(X11Payload::Image);
        }
        if mime == "text/uri-list" {
            let files = parse_uri_list(std::str::from_utf8(data).map_err(|e| e.to_string())?);
            return if files.is_empty() {
                Err("no local files in clipboard offer".into())
            } else {
                Ok(X11Payload::Files(files))
            };
        }
    }
    let (_, bytes) = entries
        .into_iter()
        .find(|(mime, _)| mime == "text/plain;charset=utf-8" || mime == "text/plain")
        .ok_or_else(|| "unsupported clipboard offer".to_owned())?;
    String::from_utf8(bytes)
        .map(X11Payload::Text)
        .map_err(|err| err.to_string())
}

/// arboard's wait mode serves requests until the next owner takes over. Its
/// setter then returns, so a separate connection observes the initial claim.
fn serve_x11(entries: Vec<(String, Vec<u8>)>) -> Result<(), String> {
    use x11rb::protocol::xproto::ConnectionExt;
    let payload = x11_payload(entries)?;
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let (conn, _) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let selection = conn
        .intern_atom(false, b"CLIPBOARD")
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?
        .atom;
    let owner = move || {
        conn.get_selection_owner(selection)
            .ok()?
            .reply()
            .ok()
            .map(|r| r.owner)
    };
    let previous = owner().ok_or_else(|| "cannot query X11 clipboard owner".to_owned())?;
    std::thread::spawn(move || {
        while let Some(current) = owner() {
            if current != x11rb::NONE && current != previous {
                let _ = acknowledge_ownership();
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let setter = clipboard.set().wait();
    match payload {
        X11Payload::Image(image) => setter.image(ImageData {
            width: image.width as usize,
            height: image.height as usize,
            bytes: Cow::Owned(image.rgba),
        }),
        X11Payload::Files(files) => setter.file_list(&files),
        X11Payload::Text(text) => setter.text(text),
    }
    .map_err(|e| e.to_string())
}

/// Entry point invoked by [`crate::init_process`] for one-shot clipboard ownership.
pub(crate) fn run_clipboard_helper_and_exit() -> ! {
    let res = (|| -> Result<(), String> {
        let entries = decode_entries(std::io::stdin().lock())?;
        if crate::is_x11() || wl_clipboard_rs::utils::is_primary_selection_supported().is_err() {
            return serve_x11(entries);
        }
        let mut opts = CopyOptions::new();
        opts.foreground(true).omit_additional_text_mime_types(true);
        let prepared = opts
            .prepare_copy_multi(build_sources(entries))
            .map_err(|err| err.to_string())?;
        acknowledge_ownership()?;
        let _ = prepared.serve();
        Ok(())
    })();
    if let Err(err) = res {
        log::debug!("clipboard helper exit: {err}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn copy_entries(
    entries: Vec<(String, Vec<u8>)>,
    fallback: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if !RESIDENT_ACTIVE.load(Ordering::Acquire) {
        return spawn_clipboard_helper(&entries);
    }
    if crate::is_x11() || copy_multi_wl(entries).is_err() {
        return fallback();
    }
    Ok(())
}

const CLIPBOARD_READ_TIMEOUT: Duration = Duration::from_millis(800);
const MAX_CLIPBOARD_TEXT_BYTES: usize = 4 * 1024 * 1024;
const MAX_CLIPBOARD_IMAGE_BYTES: usize = 64 * 1024 * 1024;

fn read_fd_bounded<R: Read + AsRawFd>(
    mut reader: R,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let fd = reader.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags >= 0 {
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    }
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(out),
            Ok(n) => {
                if out.len().saturating_add(n) > max_bytes {
                    return Err(format!("clipboard payload exceeded {max_bytes} bytes"));
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    return Err("clipboard read timed out".into());
                };
                if rem.is_zero() {
                    return Err("clipboard read timed out".into());
                }
                let wait_ms = rem.as_millis().clamp(1, i32::MAX as u128) as i32;
                let mut pfd = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
                if rc < 0 {
                    let os_err = std::io::Error::last_os_error();
                    if os_err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(format!("clipboard poll: {os_err}"));
                }
                if rc == 0 {
                    return Err("clipboard read timed out".into());
                }
            }
            Err(err) => return Err(format!("clipboard read: {err}")),
        }
    }
}

enum WlReadError {
    Empty,
    Other(String),
}

fn read_wl_mime(mime: PasteMimeType<'_>, max_bytes: usize) -> Result<Vec<u8>, WlReadError> {
    if crate::is_x11() {
        return Err(WlReadError::Other("X11 session".into()));
    }
    let (pipe, _) =
        get_contents(ClipboardType::Regular, Seat::Unspecified, mime).map_err(|err| match err {
            PasteError::ClipboardEmpty | PasteError::NoMimeType => WlReadError::Empty,
            other => WlReadError::Other(other.to_string()),
        })?;
    read_fd_bounded(pipe, CLIPBOARD_READ_TIMEOUT, max_bytes).map_err(WlReadError::Other)
}

impl Clipboard for LinuxClipboard {
    fn copy_image(
        &self,
        _owner: Option<isize>,
        width: u32,
        height: u32,
        rgba: &[u8],
        png: &[u8],
    ) -> Result<(), String> {
        let fallback = || {
            self.with_fallback(|clipboard| {
                clipboard.set_image(ImageData {
                    width: width as usize,
                    height: height as usize,
                    bytes: Cow::Borrowed(rgba),
                })
            })
        };
        if crate::is_x11() && RESIDENT_ACTIVE.load(Ordering::Acquire) {
            return fallback();
        }
        let png_bytes = if !png.is_empty() {
            png.to_vec()
        } else {
            encode_sdr_png(width, height, rgba)?
        };
        copy_entries(vec![("image/png".into(), png_bytes)], fallback)
    }

    fn copy_text(&self, text: &str) -> Result<(), String> {
        let bytes = text.as_bytes().to_vec();
        let entries = vec![
            ("text/plain;charset=utf-8".into(), bytes.clone()),
            ("text/plain".into(), bytes.clone()),
            ("UTF8_STRING".into(), bytes.clone()),
            ("STRING".into(), bytes),
        ];
        copy_entries(entries, || {
            self.with_fallback(|clipboard| clipboard.set_text(text))
        })
    }

    fn copy_file(&self, path: &Path) -> Result<(), String> {
        let uri = file_to_uri(path)?;
        let uri_list = format!("{uri}\r\n");
        let gnome = format!("copy\n{uri}");
        let plain = path.to_string_lossy().into_owned();
        let entries = vec![
            ("text/uri-list".into(), uri_list.into_bytes()),
            ("x-special/gnome-copied-files".into(), gnome.into_bytes()),
            ("text/plain;charset=utf-8".into(), plain.into_bytes()),
        ];
        copy_entries(entries, || {
            self.with_fallback(|clipboard| clipboard.set().file_list(&[path]))
        })
    }

    fn read_text(&self) -> Result<String, String> {
        match read_wl_mime(PasteMimeType::Text, MAX_CLIPBOARD_TEXT_BYTES) {
            Ok(bytes) => return String::from_utf8(bytes).map_err(|err| err.to_string()),
            Err(WlReadError::Empty) => {
                return Err("clipboard has no text".into());
            }
            Err(WlReadError::Other(err)) => {
                log::debug!("wl-clipboard read_text failed ({err}); falling back to arboard");
            }
        }
        self.with_fallback(|clipboard| clipboard.get_text())
    }

    fn read_image(&self) -> Result<PinImage, String> {
        for mime in ["image/png", "image/webp", "image/jpeg", "image/bmp"] {
            match read_wl_mime(PasteMimeType::Specific(mime), MAX_CLIPBOARD_IMAGE_BYTES) {
                Ok(bytes) if !bytes.is_empty() => return decode_image_bytes(&bytes),
                Ok(_) | Err(WlReadError::Empty) => continue,
                Err(WlReadError::Other(err)) => {
                    log::debug!("wl-clipboard read_image({mime}) failed ({err})");
                    break;
                }
            }
        }
        let image = self.with_fallback(|clipboard| clipboard.get_image())?;
        Ok(PinImage {
            width: image.width as u32,
            height: image.height as u32,
            rgba: image.bytes.into_owned(),
        })
    }

    fn read_files(&self) -> Vec<PathBuf> {
        for mime in ["text/uri-list", "x-special/gnome-copied-files"] {
            if let Ok(bytes) = read_wl_mime(PasteMimeType::Specific(mime), MAX_CLIPBOARD_TEXT_BYTES)
                && let Ok(text) = String::from_utf8(bytes)
            {
                let files = parse_uri_list(&text);
                if !files.is_empty() {
                    return files;
                }
            }
        }
        self.with_fallback(|clipboard| clipboard.get().file_list())
            .unwrap_or_default()
            .into_iter()
            .filter(|path| path.is_absolute())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_helper_preserves_files_text_and_images() {
        let path = Path::new("/tmp/截图 #1.png");
        let offer = vec![
            ("text/plain".into(), b"path".to_vec()),
            (
                "text/uri-list".into(),
                file_to_uri(path).unwrap().into_bytes(),
            ),
        ];
        assert!(matches!(x11_payload(offer), Ok(X11Payload::Files(paths)) if paths == [path]));
        let remote = vec![("text/uri-list".into(), b"file://host/path".to_vec())];
        assert!(x11_payload(remote).is_err());
        let text = vec![(
            "text/plain;charset=utf-8".into(),
            "文字".as_bytes().to_vec(),
        )];
        assert!(matches!(x11_payload(text), Ok(X11Payload::Text(t)) if t == "文字"));
        let rgba = [240, 30, 10, 125];
        let png = encode_sdr_png(1, 1, &rgba).unwrap();
        let image = vec![("image/png".into(), png)];
        assert!(matches!(x11_payload(image), Ok(X11Payload::Image(i)) if i.rgba == rgba));
    }

    #[test]
    fn encodes_and_parses_file_uris_with_spaces_and_cjk() {
        let path = Path::new("/home/alice/图片/截图 1.png");
        let uri = file_to_uri(path).unwrap();
        assert_eq!(
            uri,
            "file:///home/alice/%E5%9B%BE%E7%89%87/%E6%88%AA%E5%9B%BE%201.png"
        );

        let uri_list = format!("# comment\r\n{uri}\r\nfile://localhost/tmp/a%20b.png\r\n");
        let parsed = parse_uri_list(&uri_list);
        assert_eq!(
            parsed,
            vec![
                PathBuf::from("/home/alice/图片/截图 1.png"),
                PathBuf::from("/tmp/a b.png"),
            ]
        );

        let gnome = format!("copy\n{uri}\n");
        assert_eq!(parse_uri_list(&gnome), vec![path.to_path_buf()]);
    }

    #[test]
    fn frames_and_decodes_clipboard_entries_roundtrip() {
        let entries = vec![
            ("image/png".to_string(), vec![0x89, b'P', b'N', b'G']),
            ("text/plain;charset=utf-8".to_string(), b"hello".to_vec()),
        ];
        let encoded = encode_entries(&entries).unwrap();
        let decoded = decode_entries(encoded.as_slice()).unwrap();
        assert_eq!(decoded, entries);
    }

    #[test]
    fn read_fd_bounded_handles_data_cap_and_timeout() {
        use std::os::fd::FromRawFd;

        fn make_pipe() -> (std::fs::File, std::fs::File) {
            let mut fds = [0i32; 2];
            assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
            unsafe {
                (
                    std::fs::File::from_raw_fd(fds[0]),
                    std::fs::File::from_raw_fd(fds[1]),
                )
            }
        }

        // Normal read
        let (r, mut w) = make_pipe();
        w.write_all(b"hello wayland").unwrap();
        drop(w);
        assert_eq!(
            read_fd_bounded(r, Duration::from_millis(200), 64).unwrap(),
            b"hello wayland"
        );

        // Size cap
        let (r, mut w) = make_pipe();
        w.write_all(&[1u8; 32]).unwrap();
        drop(w);
        assert!(read_fd_bounded(r, Duration::from_millis(200), 16).is_err());

        // Timeout on stalled writer
        let (r, _w) = make_pipe();
        let err = read_fd_bounded(r, Duration::from_millis(50), 64).unwrap_err();
        assert!(err.contains("timed out"), "unexpected error: {err}");
    }
}
