//! KWin ScreenShot2 capture and QImage normalization.

use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::sync::mpsc;
use std::time::Instant;

use iris_core::frame::{CapturedFrame, MonitorInfo};
use iris_platform::CaptureError;

use super::buffers::bgra_frame;
use super::portal::remaining;
use super::{
    KWIN_DBUS_TIMEOUT, KWIN_PIPE_TIMEOUT, MAX_CAPTURE_BYTES, block_on_timeout, read_limited,
};

// ---------------------------------------------------------------------------
// Tier 2.5: org.kde.KWin.ScreenShot2 (KDE Plasma Wayland)
// ---------------------------------------------------------------------------

/// Normalize a KWin ScreenShot2 QImage buffer to packed BGRA8 in place:
/// rows are compacted forward when stride has padding, then alpha/red-blue
/// channels are fixed without allocating a second whole-frame buffer.
pub(super) fn qimage_to_bgra8(
    mut raw: Vec<u8>,
    width: u32,
    height: u32,
    stride: usize,
    qformat: u32,
) -> Result<Vec<u8>, String> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| "KWin screenshot row overflow".to_string())?;
    let height = height as usize;
    if width == 0 || height == 0 {
        return Err("KWin screenshot has zero size".into());
    }
    let packed_len = row_bytes
        .checked_mul(height)
        .ok_or_else(|| "KWin screenshot size overflow".to_string())?;
    let required = stride
        .checked_mul(height)
        .ok_or_else(|| "KWin screenshot stride overflow".to_string())?;
    if stride < row_bytes || raw.len() < required {
        return Err("KWin screenshot buffer truncated".into());
    }
    let is_rgba = matches!(qformat, 16..=18); // RGBX8888, RGBA8888, RGBA8888_Premultiplied
    let is_bgra = matches!(qformat, 4..=6); // Format_RGB32 / ARGB32 / ARGB32_Premultiplied
    if !is_rgba && !is_bgra {
        return Err(format!("unsupported KWin QImage format {qformat}"));
    }
    if stride != row_bytes {
        for y in 0..height {
            let src_start = y * stride;
            let dst_start = y * row_bytes;
            raw.copy_within(src_start..src_start + row_bytes, dst_start);
        }
    }
    raw.truncate(packed_len);
    for row in raw.chunks_exact_mut(row_bytes) {
        if is_bgra {
            for px in row.as_chunks_mut::<4>().0 {
                px[3] = 0xFF;
            }
        } else {
            for px in row.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
                px[3] = 0xFF;
            }
        }
    }
    Ok(raw)
}

pub(super) fn try_capture_kwin_screenshot2(
    monitor: &MonitorInfo,
    deadline: Instant,
) -> Result<CapturedFrame, CaptureError> {
    use std::collections::HashMap;
    use zbus::zvariant::{Fd, OwnedValue, Value};

    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(CaptureError::Backend(format!(
            "pipe2: {}",
            std::io::Error::last_os_error()
        )));
    }
    let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };

    let deadline = deadline.min(Instant::now() + KWIN_DBUS_TIMEOUT + KWIN_PIPE_TIMEOUT);
    let (pipe_tx, pipe_rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let file = std::fs::File::from(read_fd);
        let _ = pipe_tx.send(read_limited(file, MAX_CAPTURE_BYTES, deadline));
    });

    let device_name = monitor.device_name.clone();
    let meta: HashMap<String, OwnedValue> =
        block_on_timeout(remaining(deadline)?.min(KWIN_DBUS_TIMEOUT), async move {
            let conn = zbus::Connection::session()
                .await
                .map_err(|e| CaptureError::Backend(format!("kwin dbus connect: {e}")))?;
            let proxy = zbus::Proxy::new(
                &conn,
                "org.kde.KWin",
                "/org/kde/KWin/ScreenShot2",
                "org.kde.KWin.ScreenShot2",
            )
            .await
            .map_err(|e| CaptureError::Backend(format!("kwin screenshot2 proxy: {e}")))?;
            let mut options: HashMap<&str, Value<'_>> = HashMap::new();
            options.insert("include-cursor", Value::Bool(false));
            options.insert("native-resolution", Value::Bool(true));
            let fd_arg = Fd::from(write_fd.as_fd());
            let reply: HashMap<String, OwnedValue> = proxy
                .call("CaptureScreen", &(device_name.as_str(), options, fd_arg))
                .await
                .map_err(|e| CaptureError::Backend(format!("kwin CaptureScreen: {e}")))?;
            drop(write_fd);
            Ok(reply)
        })?;

    let raw = pipe_rx
        .recv_timeout(remaining(deadline)?.min(KWIN_PIPE_TIMEOUT))
        .map_err(|_| CaptureError::Timeout)?
        .map_err(|err| CaptureError::Backend(format!("kwin screenshot read: {err}")))?;
    let get_u32 = |key: &str| -> Option<u32> {
        let v = meta.get(key)?;
        v.downcast_ref::<u32>().ok().or_else(|| {
            v.downcast_ref::<i32>()
                .ok()
                .and_then(|n| u32::try_from(n).ok())
        })
    };
    let width =
        get_u32("width").ok_or_else(|| CaptureError::Backend("kwin missing width".into()))?;
    let height =
        get_u32("height").ok_or_else(|| CaptureError::Backend("kwin missing height".into()))?;
    let stride = get_u32("stride")
        .or_else(|| width.checked_mul(4))
        .ok_or_else(|| CaptureError::Backend("kwin stride overflow".into()))?
        as usize;
    let qformat = get_u32("format").unwrap_or(4);
    let bgra =
        qimage_to_bgra8(raw, width, height, stride, qformat).map_err(CaptureError::Backend)?;
    Ok(bgra_frame(bgra, width, height, monitor))
}
