//! Shared-memory and DMA-BUF buffers plus pixel format conversion.

use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::sync::Arc;
use std::time::Instant;

use iris_core::color::ColorState;
use iris_core::frame::{CapturedFrame, FrameFormat, MonitorInfo};
use iris_platform::CaptureError;
use wayland_client::protocol::wl_output::Transform;
use wayland_client::protocol::wl_shm;

// ---------------------------------------------------------------------------
// RAII memfd + mmap shared-memory buffer
// ---------------------------------------------------------------------------

pub(super) struct ShmSlot {
    pub(super) fd: OwnedFd,
    ptr: *mut u8,
    len: usize,
}

impl ShmSlot {
    pub(super) fn new(len: usize) -> Result<Self, CaptureError> {
        if len == 0 || len > i32::MAX as usize {
            return Err(CaptureError::Backend("invalid shm buffer length".into()));
        }
        let raw_fd = unsafe { libc::memfd_create(c"irispick-shm".as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            return Err(CaptureError::Backend(format!(
                "memfd_create: {}",
                std::io::Error::last_os_error()
            )));
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let rc = unsafe { libc::ftruncate(raw_fd, len as libc::off_t) };
        if rc != 0 {
            return Err(CaptureError::Backend(format!(
                "ftruncate: {}",
                std::io::Error::last_os_error()
            )));
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                raw_fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(CaptureError::Backend(format!(
                "mmap: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(Self {
            fd,
            ptr: ptr.cast::<u8>(),
            len,
        })
    }

    pub(super) fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.len > 0 {
            unsafe {
                libc::munmap(self.ptr.cast::<libc::c_void>(), self.len);
            }
        }
    }
}

/// A Wayland or PipeWire frame can still have an outstanding implicit
/// writer fence. Wait for it before a CPU read or an explicit Vulkan import.
pub(super) fn wait_dmabuf(fd: RawFd, deadline: Instant) -> Result<(), String> {
    if fd < 0 {
        return Err("invalid DMA-BUF fd".into());
    }
    let mut poll_fd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let Some(time) = deadline.checked_duration_since(Instant::now()) else {
            return Err("DMA-BUF fence timed out".into());
        };
        let timeout = time.as_millis().clamp(1, i32::MAX as u128) as i32;
        // The caller keeps the exported allocation or PipeWire buffer alive.
        let ready = unsafe { libc::poll(&mut poll_fd, 1, timeout) };
        if ready > 0 {
            return if poll_fd.revents & libc::POLLIN != 0 {
                Ok(())
            } else {
                Err("DMA-BUF fence error".into())
            };
        }
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(format!("DMA-BUF fence: {err}"));
            }
        }
    }
}

pub(super) fn sync_dmabuf_read(fd: RawFd, end: bool, deadline: Instant) -> Result<(), String> {
    // linux/dma-buf.h: DMA_BUF_IOCTL_SYNC with READ and START/END.
    let flags = 1u64 | if end { 4 } else { 0 };
    loop {
        // The ioctl reads one u64 from a live stack slot.
        if unsafe { libc::ioctl(fd, libc::_IOW::<u64>(u32::from(b'b'), 0), &flags) } == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if !matches!(
            err.kind(),
            std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
        ) || Instant::now() >= deadline
        {
            return Err(format!("DMA-BUF sync: {err}"));
        }
    }
}

/// Check the producer fence and allocation bounds before either Vulkan
/// import or CPU mapping of a PipeWire plane.
pub(crate) fn validate_dmabuf(
    fd: RawFd,
    mapoffset: u32,
    len: usize,
    deadline: Instant,
) -> Result<(), String> {
    if len == 0 || len > isize::MAX as usize {
        return Err("invalid DMA-BUF size".into());
    }
    let end = u64::from(mapoffset)
        .checked_add(len as u64)
        .filter(|v| *v <= libc::off_t::MAX as u64)
        .ok_or("DMA-BUF mapping overflow")?;
    wait_dmabuf(fd, deadline)?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat fills the entire structure on success.
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
        return Err(format!(
            "DMA-BUF fstat: {}",
            std::io::Error::last_os_error()
        ));
    }
    if unsafe { stat.assume_init() }.st_size < end as libc::off_t {
        return Err("DMA-BUF mapping exceeds allocation".into());
    }
    Ok(())
}

/// Map one linear plane only for the duration of the CPU copy. mapoffset
/// locates the mapping in the fd, while a chunk offset is relative to it.
pub(crate) fn read_dmabuf<T>(
    fd: RawFd,
    mapoffset: u32,
    len: usize,
    deadline: Instant,
    copy: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Result<T, String> {
    validate_dmabuf(fd, mapoffset, len, deadline)?;
    // The mapping is held until after CPU access has ended. Only the
    // negotiated linear plane is read, never padding outside the plane.
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            mapoffset as libc::off_t,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(format!("DMA-BUF mmap: {}", std::io::Error::last_os_error()));
    }
    if ptr.is_null() {
        unsafe { libc::munmap(ptr, len) };
        return Err("DMA-BUF mmap returned a null address".into());
    }
    let result = sync_dmabuf_read(fd, false, deadline).and_then(|()| {
        let result = copy(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) });
        sync_dmabuf_read(fd, true, deadline)?;
        result
    });
    unsafe { libc::munmap(ptr, len) };
    result
}

// ---------------------------------------------------------------------------
// Pixel format selection & conversion -> Bgra8Srgb
// ---------------------------------------------------------------------------

pub(super) fn format_priority(format: wl_shm::Format) -> Option<u8> {
    match format {
        wl_shm::Format::Argb8888 => Some(0),
        wl_shm::Format::Xrgb8888 => Some(1),
        wl_shm::Format::Abgr8888 => Some(2),
        wl_shm::Format::Xbgr8888 => Some(3),
        wl_shm::Format::Argb2101010 => Some(4),
        wl_shm::Format::Xrgb2101010 => Some(5),
        wl_shm::Format::Abgr2101010 => Some(6),
        wl_shm::Format::Xbgr2101010 => Some(7),
        _ => None,
    }
}

pub(super) fn pick_shm_format(formats: &[wl_shm::Format]) -> Option<wl_shm::Format> {
    formats
        .iter()
        .copied()
        .filter_map(|fmt| format_priority(fmt).map(|prio| (prio, fmt)))
        .min_by_key(|(prio, _)| *prio)
        .map(|(_, fmt)| fmt)
}

#[inline]
pub(super) fn quantize_10bit(v: u32) -> u8 {
    (((v & 0x3FF) * 255 + 511) / 1023) as u8
}

#[inline]
pub(super) fn read_bgra_pixel(src: &[u8], off: usize, format: wl_shm::Format) -> [u8; 4] {
    match format {
        wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888 => {
            [src[off], src[off + 1], src[off + 2], 0xFF]
        }
        wl_shm::Format::Abgr8888 | wl_shm::Format::Xbgr8888 => {
            [src[off + 2], src[off + 1], src[off], 0xFF]
        }
        wl_shm::Format::Argb2101010 | wl_shm::Format::Xrgb2101010 => {
            let px = u32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]]);
            let b = quantize_10bit(px);
            let g = quantize_10bit(px >> 10);
            let r = quantize_10bit(px >> 20);
            [b, g, r, 0xFF]
        }
        wl_shm::Format::Abgr2101010 | wl_shm::Format::Xbgr2101010 => {
            let px = u32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]]);
            let r = quantize_10bit(px);
            let g = quantize_10bit(px >> 10);
            let b = quantize_10bit(px >> 20);
            [b, g, r, 0xFF]
        }
        _ => [0, 0, 0, 0xFF],
    }
}

/// Map an upright output coordinate `(dx, dy)` in `(out_w, out_h)` back to a
/// buffer coordinate `(sx, sy)` in `(src_w, src_h)` given the Wayland transform
/// that was applied to the buffer contents.
#[inline]
pub(super) fn inverse_transform_coords(
    dx: u32,
    dy: u32,
    src_w: u32,
    src_h: u32,
    transform: Transform,
) -> (u32, u32) {
    match transform {
        Transform::Normal => (dx, dy),
        Transform::_90 => (dy, src_h - 1 - dx),
        Transform::_180 => (src_w - 1 - dx, src_h - 1 - dy),
        Transform::_270 => (src_w - 1 - dy, dx),
        Transform::Flipped => (src_w - 1 - dx, dy),
        Transform::Flipped90 => (dy, dx),
        Transform::Flipped180 => (dx, src_h - 1 - dy),
        Transform::Flipped270 => (src_w - 1 - dy, src_h - 1 - dx),
        _ => (dx, dy),
    }
}

pub(super) fn convert_shm_to_bgra8(
    src: &[u8],
    width: u32,
    height: u32,
    src_stride: usize,
    format: wl_shm::Format,
    y_invert: bool,
    transform: Transform,
) -> Result<(u32, u32, Vec<u8>), CaptureError> {
    if format_priority(format).is_none() {
        return Err(CaptureError::Backend(format!(
            "unsupported wl_shm format: {format:?}"
        )));
    }
    let row_min = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| CaptureError::Backend("frame row overflow".into()))?;
    if width == 0 || height == 0 || src_stride < row_min {
        return Err(CaptureError::Backend("invalid shm geometry".into()));
    }
    let needed = src_stride
        .checked_mul(height as usize)
        .ok_or_else(|| CaptureError::Backend("frame size overflow".into()))?;
    if src.len() < needed {
        return Err(CaptureError::Backend("shm buffer truncated".into()));
    }

    let swaps_axes = matches!(
        transform,
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
    );
    let (out_w, out_h) = if swaps_axes {
        (height, width)
    } else {
        (width, height)
    };
    let out_stride = out_w as usize * 4;
    let mut dst = vec![0u8; out_stride * out_h as usize];

    if !swaps_axes && matches!(transform, Transform::Normal) {
        let copy_alpha_only = matches!(format, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888);
        for dy in 0..height {
            let sy = if y_invert { height - 1 - dy } else { dy };
            let src_row = &src[sy as usize * src_stride..sy as usize * src_stride + row_min];
            let dst_row = &mut dst[dy as usize * out_stride..(dy as usize + 1) * out_stride];
            if copy_alpha_only {
                dst_row.copy_from_slice(src_row);
                for px in dst_row.as_chunks_mut::<4>().0 {
                    px[3] = 0xFF;
                }
            } else {
                for (x, px) in dst_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    px.copy_from_slice(&read_bgra_pixel(src_row, x * 4, format));
                }
            }
        }
        return Ok((out_w, out_h, dst));
    }

    for dy in 0..out_h {
        let dst_row = &mut dst[dy as usize * out_stride..(dy as usize + 1) * out_stride];
        for (dx, px) in dst_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (sx, mut sy) = inverse_transform_coords(dx as u32, dy, width, height, transform);
            if y_invert {
                sy = height - 1 - sy;
            }
            let off = sy as usize * src_stride + sx as usize * 4;
            px.copy_from_slice(&read_bgra_pixel(src, off, format));
        }
    }
    Ok((out_w, out_h, dst))
}

pub(super) fn rgba_to_bgra_frame(
    rgba: &[u8],
    width: u32,
    height: u32,
    monitor: &MonitorInfo,
) -> CapturedFrame {
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    for (src, dst) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 0xFF;
    }
    CapturedFrame {
        width,
        height,
        stride: width as usize * 4,
        format: FrameFormat::Bgra8Srgb,
        bytes: Arc::from(bgra.into_boxed_slice()),
        shared: None,
        monitor: monitor.clone(),
        color_state: ColorState::SDR,
    }
}

pub(super) fn bgra_frame(
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    monitor: &MonitorInfo,
) -> CapturedFrame {
    CapturedFrame {
        width,
        height,
        stride: width as usize * 4,
        format: FrameFormat::Bgra8Srgb,
        bytes: Arc::from(bytes.into_boxed_slice()),
        shared: None,
        monitor: monitor.clone(),
        color_state: ColorState::SDR,
    }
}
