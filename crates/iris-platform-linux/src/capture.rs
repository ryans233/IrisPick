//! Multi-tier Wayland screen capture backend:
//!
//! 1. `ext-image-copy-capture-v1` + `ext-image-capture-source-v1`
//!    (DMA-BUF zero-copy when `shared == true`, otherwise `wl_shm`)
//! 2. `wlr-screencopy-unstable-v1` (DMA-BUF v3 when `shared == true`,
//!    otherwise `wl_shm`, v1–v3)
//! 3. KWin ScreenShot2 for CPU capture of SDR outputs or on ScreenCast failure
//! 4. `xdg-desktop-portal` (ScreenCast with native PipeWire and optional
//!    GStreamer, falling back to Screenshot on technical failures)
//!
//! `IRISPICK_LINUX_CAPTURE=auto|ext|wlr|portal` selects or pins a backend.

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use iris_core::color::ColorState;
use iris_core::frame::{CapturedFrame, FrameFormat, HdrCaptureEncoding, MonitorInfo};
use iris_core::geometry::RectI;
use iris_core::pin::decode_image_bytes;
use iris_platform::{Capture, CaptureError};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_output::{self, Transform, WlOutput};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::{
    self, ExtImageCopyCaptureFrameV1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
    ExtImageCopyCaptureManagerV1, Options as CaptureOptions,
};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::{
    self, ExtImageCopyCaptureSessionV1,
};
#[cfg(feature = "wgpu-backend")]
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::{
    self, Flags as DmabufFlags, ZwpLinuxBufferParamsV1,
};
#[cfg(feature = "wgpu-backend")]
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::{
    self, ZwpLinuxDmabufV1,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{
    self, Flags as ScreencopyFlags, ZwlrScreencopyFrameV1,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

#[cfg(feature = "wgpu-backend")]
use crate::gpu::{AllocatedDmabuf, DmabufAllocator, DmabufOffer};
use crate::wayland::{dispatch_before, registry_queue_init, roundtrip};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(feature = "wgpu-backend")]
const DMABUF_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_millis(250);
const KWIN_DBUS_TIMEOUT: Duration = Duration::from_secs(5);
const KWIN_PIPE_TIMEOUT: Duration = Duration::from_secs(2);
const PORTAL_AUTH_TIMEOUT: Duration = Duration::from_secs(100);
const GST_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CAPTURE_BYTES: usize = 64 * 1024 * 1024;
static WORKER_SEQ: AtomicU64 = AtomicU64::new(1);

fn block_on_timeout<T>(
    timeout: Duration,
    fut: impl std::future::Future<Output = Result<T, CaptureError>>,
) -> Result<T, CaptureError> {
    futures_lite::future::block_on(futures_lite::future::or(fut, async move {
        async_io::Timer::after(timeout).await;
        Err(CaptureError::Timeout)
    }))
}

fn read_limited<R: std::io::Read + AsFd>(
    mut reader: R,
    max_bytes: usize,
    deadline: Instant,
) -> Result<Vec<u8>, std::io::Error> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let mut fd = libc::pollfd {
        fd: reader.as_fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(std::io::ErrorKind::TimedOut)?;
        let timeout = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        // This reader owns the only read end. A hung writer must not keep
        // a capture thread alive after the corresponding request expires.
        match unsafe { libc::poll(&mut fd, 1, timeout) } {
            0 => continue,
            -1 => {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            _ => {}
        }
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(buf),
            Ok(n) => {
                if buf.len().saturating_add(n) > max_bytes {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("capture stream exceeded {max_bytes} bytes"),
                    ));
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn run_command_bounded(
    cmd: &mut Command,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + timeout;
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("spawn command: {err}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "missing command stdout".to_string())?;
    let bytes = match read_limited(stdout, max_bytes, deadline) {
        Ok(data) => data,
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            if err.kind() == std::io::ErrorKind::TimedOut {
                return Err("command timed out".into());
            }
            return Err(format!("read command stdout: {err}"));
        }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("command timed out".into());
            }
            Err(err) => return Err(format!("wait child: {err}")),
        }
    };
    if !status.success() {
        return Err(format!("command exited with status {status}"));
    }
    Ok(bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureMode {
    Auto,
    Ext,
    Wlr,
    Portal,
}

impl CaptureMode {
    fn from_env() -> Self {
        match std::env::var("IRISPICK_LINUX_CAPTURE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "ext" => Self::Ext,
            "wlr" => Self::Wlr,
            "portal" => Self::Portal,
            _ => Self::Auto,
        }
    }
}

pub(crate) type CaptureReply = SyncSender<Result<CapturedFrame, CaptureError>>;

struct CaptureRequest {
    monitor: MonitorInfo,
    shared: bool,
    deadline: Instant,
    reply: CaptureReply,
}

enum Job {
    Capture(Box<CaptureRequest>),
    WarmPortal,
    Release,
}

struct WorkerHandle {
    id: u64,
    tx: Sender<Job>,
    done: Receiver<()>,
    join: JoinHandle<()>,
}

pub struct LinuxCapture {
    worker: Mutex<Option<WorkerHandle>>,
}

impl Default for LinuxCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxCapture {
    pub fn new() -> Self {
        Self {
            worker: Mutex::new(None),
        }
    }

    fn ensure_worker(&self) -> Result<(u64, Sender<Job>), CaptureError> {
        let mut guard = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(handle) = guard.as_ref() {
            return Ok((handle.id, handle.tx.clone()));
        }
        let id = WORKER_SEQ.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel::<Job>();
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
        let join = std::thread::Builder::new()
            .name("iris-capture-linux".into())
            .spawn(move || {
                worker_loop(rx);
                let _ = done_tx.try_send(());
            })
            .map_err(|err| CaptureError::Backend(format!("spawn capture worker: {err}")))?;
        *guard = Some(WorkerHandle {
            id,
            tx: tx.clone(),
            done: done_rx,
            join,
        });
        Ok((id, tx))
    }

    fn detach_worker(&self, id: u64) {
        let mut guard = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.as_ref().is_some_and(|w| w.id == id) {
            // Drop sender + handle without joining so a wedged capture never
            // blocks future screenshots or shutdown.
            drop(guard.take());
        }
    }
}

impl Drop for LinuxCapture {
    fn drop(&mut self) {
        let handle = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            drop(handle.tx);
            if handle.done.recv_timeout(SHUTDOWN_JOIN_TIMEOUT).is_ok() {
                let _ = handle.join.join();
            } else {
                log::warn!("capture worker did not exit within timeout; detaching");
            }
        }
    }
}

impl Capture for LinuxCapture {
    fn warm_up(&self) {
        if matches!(
            CaptureMode::from_env(),
            CaptureMode::Auto | CaptureMode::Portal
        ) && let Ok((_, tx)) = self.ensure_worker()
        {
            let _ = tx.send(Job::WarmPortal);
        }
    }

    fn interactive_capture(&self) -> bool {
        true
    }

    fn monitors(&self) -> Vec<MonitorInfo> {
        crate::display::monitors()
    }

    fn monitor_at_pointer(&self) -> Option<MonitorInfo> {
        crate::display::monitor_at_pointer()
    }

    fn capture(&self, monitor: &MonitorInfo, shared: bool) -> Result<CapturedFrame, CaptureError> {
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        let (worker_id, tx) = self.ensure_worker()?;
        let (reply, rx) = mpsc::sync_channel(1);
        tx.send(Job::Capture(Box::new(CaptureRequest {
            monitor: monitor.clone(),
            shared,
            deadline,
            reply,
        })))
        .map_err(|_| {
            self.detach_worker(worker_id);
            CaptureError::Backend("capture worker stopped".into())
        })?;
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(result) => result,
            Err(_) => {
                self.detach_worker(worker_id);
                Err(CaptureError::Timeout)
            }
        }
    }

    fn discard(&self) {}

    fn release_idle(&self) {
        if let Ok(guard) = self.worker.lock()
            && let Some(handle) = guard.as_ref()
        {
            let _ = handle.tx.send(Job::Release);
        }
    }
}

#[cfg(feature = "wgpu-backend")]
type AllocatorSlot = Option<DmabufAllocator>;
#[cfg(not(feature = "wgpu-backend"))]
type AllocatorSlot = ();

#[derive(Default)]
struct WaylandCaptureCache {
    ext: Option<ExtConn>,
    wlr: Option<WlrConn>,
    // Cache only the D-Bus interface. A live ScreenCast session, PipeWire
    // remote or stream must never outlive the individual capture request.
    portal: Option<ashpd::desktop::screencast::Screencast<'static>>,
}

impl WaylandCaptureCache {
    fn clear(&mut self) {
        *self = Self::default();
    }

    async fn prepare_portal(&mut self) -> Result<(), CaptureError> {
        if self.portal.is_none() {
            crate::service::register_host_portal_app().await;
            self.portal = Some(
                ashpd::desktop::screencast::Screencast::new()
                    .await
                    .map_err(|err| portal_error("screencast proxy", err))?,
            );
        }
        Ok(())
    }
}

fn worker_loop(rx: Receiver<Job>) {
    let mut wl_cache = WaylandCaptureCache::default();
    #[cfg(feature = "wgpu-backend")]
    let mut allocator: AllocatorSlot = None;
    #[cfg(not(feature = "wgpu-backend"))]
    let mut allocator: AllocatorSlot = ();
    for job in rx {
        match job {
            Job::WarmPortal => {
                if CaptureMode::from_env() == CaptureMode::Portal
                    || crate::gnome_extension::is_gnome_session()
                    || crate::wm::is_kwin()
                {
                    let _ = block_on_timeout(Duration::from_millis(750), wl_cache.prepare_portal());
                }
            }
            Job::Capture(request) => {
                // A shared PipeWire frame is delivered while the worker
                // still holds its buffer. All other paths reply here.
                if let Some(result) =
                    capture_once(&request, &mut wl_cache, &mut allocator).transpose()
                {
                    let _ = request.reply.send(result);
                }
            }
            Job::Release => {
                wl_cache.clear();
                #[cfg(feature = "wgpu-backend")]
                {
                    allocator = None;
                }
            }
        }
    }
}

fn env_truthy(name: &str) -> bool {
    matches!(
        std::env::var(name)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(feature = "wgpu-backend")]
fn parse_dev_t(bytes: &[u8]) -> Option<u64> {
    if bytes.len() >= 8 {
        Some(u64::from_ne_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    } else if bytes.len() >= 4 {
        Some(u64::from(u32::from_ne_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3],
        ])))
    } else {
        None
    }
}

#[cfg(feature = "wgpu-backend")]
fn parse_modifiers(bytes: &[u8]) -> Vec<u64> {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| u64::from_ne_bytes(*chunk))
        .collect()
}

#[cfg(feature = "wgpu-backend")]
fn ensure_allocator(
    slot: &mut AllocatorSlot,
    target_dev_t: Option<u64>,
) -> Result<&DmabufAllocator, String> {
    let needs_new = match slot.as_ref() {
        Some(alloc) => target_dev_t.is_some() && !alloc.matches_device(target_dev_t),
        None => true,
    };
    if needs_new {
        *slot = Some(DmabufAllocator::new(target_dev_t)?);
    }
    Ok(slot.as_ref().expect("allocator initialized"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KwinCapture {
    Disabled,
    BeforePortal,
    AfterScreenCast,
}

fn kwin_route(auto_kwin: bool, shared: bool, hdr_output: bool) -> KwinCapture {
    if !auto_kwin {
        KwinCapture::Disabled
    } else if shared || hdr_output {
        // ScreenShot2 and ScreenCast can map the same HDR output to
        // different SDR colors. Keep CPU and GPU on ScreenCast even when
        // the caller explicitly requests 8-bit pixels.
        KwinCapture::AfterScreenCast
    } else {
        KwinCapture::BeforePortal
    }
}

fn requested_encoding(monitor: &MonitorInfo) -> Option<HdrCaptureEncoding> {
    monitor
        .hdr
        .filter(|_| !env_truthy("IRISPICK_FORCE_SDR"))
        .map(|hdr| hdr.capture_encoding)
}

fn capture_once(
    request: &CaptureRequest,
    wl_cache: &mut WaylandCaptureCache,
    allocator: &mut AllocatorSlot,
) -> Result<Option<CapturedFrame>, CaptureError> {
    let monitor = &request.monitor;
    let shared = request.shared;
    let deadline = request.deadline;
    if Instant::now() >= deadline {
        return Err(CaptureError::Timeout);
    }
    let mode = CaptureMode::from_env();
    let started = Instant::now();

    if matches!(mode, CaptureMode::Auto | CaptureMode::Ext) {
        match capture_ext_image_copy(
            monitor,
            shared,
            wl_cache,
            allocator,
            deadline.min(Instant::now() + CAPTURE_TIMEOUT),
        ) {
            Ok(frame) => {
                log::info!(
                    "capture (ext-image-copy-capture{}): {} {}x{} in {} ms",
                    if frame.shared.is_some() {
                        " dmabuf"
                    } else {
                        ""
                    },
                    monitor.device_name,
                    frame.width,
                    frame.height,
                    started.elapsed().as_millis()
                );
                return finish_capture("ext-image-copy-capture", frame).map(Some);
            }
            Err(err @ (CaptureError::NoMonitor | CaptureError::Timeout)) => return Err(err),
            Err(err) if mode == CaptureMode::Ext => return Err(err),
            Err(err) => {
                log::debug!("ext-image-copy-capture unavailable ({err}); trying next backend");
            }
        }
    }

    if matches!(mode, CaptureMode::Auto | CaptureMode::Wlr) {
        match capture_wlr_screencopy(
            monitor,
            shared,
            wl_cache,
            allocator,
            deadline.min(Instant::now() + CAPTURE_TIMEOUT),
        ) {
            Ok(frame) => {
                log::info!(
                    "capture (wlr-screencopy{}): {} {}x{} in {} ms",
                    if frame.shared.is_some() {
                        " dmabuf"
                    } else {
                        ""
                    },
                    monitor.device_name,
                    frame.width,
                    frame.height,
                    started.elapsed().as_millis()
                );
                return finish_capture("wlr-screencopy", frame).map(Some);
            }
            Err(err @ (CaptureError::NoMonitor | CaptureError::Timeout)) => return Err(err),
            Err(err) if mode == CaptureMode::Wlr => return Err(err),
            Err(err) => {
                log::debug!("wlr-screencopy unavailable ({err}); trying next backend");
            }
        }
    }

    let handoff = (shared && cfg!(feature = "wgpu-backend")).then_some(&request.reply);
    let kwin = kwin_route(
        mode == CaptureMode::Auto && crate::wm::is_kwin(),
        handoff.is_some(),
        monitor.hdr.is_some(),
    );
    if kwin == KwinCapture::BeforePortal {
        match try_capture_kwin_screenshot2(monitor, deadline) {
            Ok(frame) => {
                log::info!(
                    "capture (kwin-screenshot2): {} {}x{} in {} ms",
                    monitor.device_name,
                    frame.width,
                    frame.height,
                    started.elapsed().as_millis()
                );
                return finish_capture("KWin ScreenShot2", frame).map(Some);
            }
            Err(err) => {
                log::debug!("kwin-screenshot2 unavailable ({err}); falling back to portal");
            }
        }
    }

    let frame = capture_portal(monitor, deadline, wl_cache, handoff, kwin)?;
    log::info!(
        "capture (xdg-desktop-portal): {} in {} ms",
        if frame.is_none() {
            "DMA-BUF handoff"
        } else {
            "CPU"
        },
        started.elapsed().as_millis()
    );
    Ok(frame)
}

pub(crate) fn finish_capture(
    name: &str,
    frame: CapturedFrame,
) -> Result<CapturedFrame, CaptureError> {
    let bounds = frame.monitor.bounds_phys;
    if (frame.width, frame.height) != (bounds.width_u32(), bounds.height_u32()) {
        log::warn!(
            "{} returned {}x{} for {} (expected {}x{})",
            name,
            frame.width,
            frame.height,
            frame.monitor.device_name,
            bounds.w,
            bounds.h
        );
        return Err(CaptureError::NoMonitor);
    }
    crate::service::record_capture(name, &frame);
    Ok(frame)
}

// ---------------------------------------------------------------------------
// RAII memfd + mmap shared-memory buffer
// ---------------------------------------------------------------------------

struct ShmSlot {
    fd: OwnedFd,
    ptr: *mut u8,
    len: usize,
}

impl ShmSlot {
    fn new(len: usize) -> Result<Self, CaptureError> {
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

    fn as_slice(&self) -> &[u8] {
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
fn wait_dmabuf(fd: RawFd, deadline: Instant) -> Result<(), String> {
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

fn sync_dmabuf_read(fd: RawFd, end: bool, deadline: Instant) -> Result<(), String> {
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

fn format_priority(format: wl_shm::Format) -> Option<u8> {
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

fn pick_shm_format(formats: &[wl_shm::Format]) -> Option<wl_shm::Format> {
    formats
        .iter()
        .copied()
        .filter_map(|fmt| format_priority(fmt).map(|prio| (prio, fmt)))
        .min_by_key(|(prio, _)| *prio)
        .map(|(_, fmt)| fmt)
}

#[inline]
fn quantize_10bit(v: u32) -> u8 {
    (((v & 0x3FF) * 255 + 511) / 1023) as u8
}

#[inline]
fn read_bgra_pixel(src: &[u8], off: usize, format: wl_shm::Format) -> [u8; 4] {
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
fn inverse_transform_coords(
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

fn convert_shm_to_bgra8(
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

fn rgba_to_bgra_frame(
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

fn bgra_frame(bytes: Vec<u8>, width: u32, height: u32, monitor: &MonitorInfo) -> CapturedFrame {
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

// ---------------------------------------------------------------------------
// Shared output lookup state
// ---------------------------------------------------------------------------

struct OutputInfo {
    global_name: u32,
    output: WlOutput,
    name: Option<String>,
    transform: Transform,
}

fn find_target_output(outputs: &[OutputInfo], target: &MonitorInfo) -> Option<WlOutput> {
    outputs
        .iter()
        .find(|entry| output_matches(entry.name.as_deref(), entry.global_name, target))
        .map(|entry| entry.output.clone())
}

fn output_matches(name: Option<&str>, global_name: u32, target: &MonitorInfo) -> bool {
    // Reconnecting the same connector creates a new global. Re-enumerate
    // instead of reusing a stale output object with the same name.
    global_name as isize == target.native_handle
        && name.is_none_or(|name| name == target.device_name)
}

fn discovery_error(stage: &str, err: String, deadline: Instant) -> CaptureError {
    if Instant::now() >= deadline {
        CaptureError::Timeout
    } else {
        CaptureError::Backend(format!("{stage}: {err}"))
    }
}

// ---------------------------------------------------------------------------
// Tier 1: ext-image-copy-capture-v1 + ext-image-capture-source-v1
// ---------------------------------------------------------------------------

struct ExtState {
    outputs: Vec<OutputInfo>,
    width: u32,
    height: u32,
    shm_formats: Vec<wl_shm::Format>,
    #[cfg(feature = "wgpu-backend")]
    dmabuf_device: Option<u64>,
    #[cfg(feature = "wgpu-backend")]
    dmabuf_offers: Vec<DmabufOffer>,
    #[cfg(feature = "wgpu-backend")]
    buffer_created: Option<WlBuffer>,
    #[cfg(feature = "wgpu-backend")]
    buffer_failed: bool,
    constraints_done: bool,
    stopped: bool,
    transform: Transform,
    ready: bool,
    failed: bool,
}

impl Dispatch<WlOutput, u32> for ExtState {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: wl_output::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && !name.is_empty()
            && let Some(entry) = state
                .outputs
                .iter_mut()
                .find(|o| o.global_name == *global_name)
        {
            entry.name = Some(name);
        }
    }
}

delegate_noop!(ExtState: ignore WlShm);
delegate_noop!(ExtState: ignore WlShmPool);
delegate_noop!(ExtState: ignore WlBuffer);
delegate_noop!(ExtState: ignore ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(ExtState: ignore ExtImageCaptureSourceV1);
delegate_noop!(ExtState: ignore ExtImageCopyCaptureManagerV1);
#[cfg(feature = "wgpu-backend")]
delegate_noop!(ExtState: ignore ZwpLinuxDmabufV1);

#[cfg(feature = "wgpu-backend")]
impl Dispatch<ZwpLinuxBufferParamsV1, ()> for ExtState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpLinuxBufferParamsV1,
        event: zwp_linux_buffer_params_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_linux_buffer_params_v1::Event::Created { buffer } => {
                state.buffer_created = Some(buffer);
            }
            zwp_linux_buffer_params_v1::Event::Failed => {
                state.buffer_failed = true;
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(ExtState, ZwpLinuxBufferParamsV1, [
        zwp_linux_buffer_params_v1::EVT_CREATED_OPCODE => (WlBuffer, ()),
    ]);
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for ExtState {
    fn event(
        state: &mut Self,
        _proxy: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                state.width = width;
                state.height = height;
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat {
                format: WEnum::Value(fmt),
            } => {
                state.shm_formats.push(fmt);
            }
            #[cfg(feature = "wgpu-backend")]
            ext_image_copy_capture_session_v1::Event::DmabufDevice { device } => {
                state.dmabuf_device = parse_dev_t(&device);
            }
            #[cfg(feature = "wgpu-backend")]
            ext_image_copy_capture_session_v1::Event::DmabufFormat { format, modifiers } => {
                state.dmabuf_offers.push(DmabufOffer {
                    format,
                    modifiers: parse_modifiers(&modifiers),
                });
            }
            ext_image_copy_capture_session_v1::Event::Done => {
                state.constraints_done = true;
            }
            ext_image_copy_capture_session_v1::Event::Stopped => {
                state.stopped = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for ExtState {
    fn event(
        state: &mut Self,
        _proxy: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform {
                transform: WEnum::Value(t),
            } => {
                state.transform = t;
            }
            ext_image_copy_capture_frame_v1::Event::Ready => {
                state.ready = true;
            }
            ext_image_copy_capture_frame_v1::Event::Failed { .. } => {
                state.failed = true;
            }
            _ => {}
        }
    }
}

#[cfg(feature = "wgpu-backend")]
#[allow(clippy::too_many_arguments)]
fn try_ext_dmabuf_capture(
    monitor: &MonitorInfo,
    dmabuf: &ZwpLinuxDmabufV1,
    session: &ExtImageCopyCaptureSessionV1,
    queue: &mut wayland_client::EventQueue<ExtState>,
    qh: &QueueHandle<ExtState>,
    state: &mut ExtState,
    allocator_slot: &mut AllocatorSlot,
    deadline: Instant,
) -> Result<CapturedFrame, String> {
    if state.dmabuf_offers.is_empty() {
        return Err("compositor offered no DMA-BUF formats".into());
    }
    let want_hdr = requested_encoding(monitor) == Some(HdrCaptureEncoding::LinearSrgb);
    let allocator = ensure_allocator(allocator_slot, state.dmabuf_device)?;
    let (width, height) = (state.width, state.height);
    let alloc = allocator.allocate(width, height, &state.dmabuf_offers, want_hdr)?;

    state.buffer_created = None;
    state.buffer_failed = false;
    let params = dmabuf.create_params(qh, ());
    params.add(
        alloc.as_fd(),
        0,
        alloc.offset as u32,
        alloc.stride as u32,
        (alloc.modifier >> 32) as u32,
        alloc.modifier as u32,
    );
    params.create(
        state.width as i32,
        state.height as i32,
        alloc.drm_format,
        DmabufFlags::empty(),
    );

    while state.buffer_created.is_none() && !state.buffer_failed {
        if Instant::now() >= deadline {
            params.destroy();
            return Err("DMA-BUF wl_buffer creation timed out".into());
        }
        dispatch_before(queue, state, deadline)
            .map_err(|err| format!("DMA-BUF buffer dispatch: {err}"))?;
    }
    params.destroy();

    let Some(buffer) = state.buffer_created.take() else {
        return Err("compositor rejected DMA-BUF wl_buffer".into());
    };

    state.ready = false;
    state.failed = false;
    state.transform = Transform::Normal;
    if (state.width, state.height) != (width, height) || state.stopped {
        buffer.destroy();
        return Err("DMA-BUF capture constraints changed".into());
    }
    let frame = session.create_frame(qh, ());
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, state.width as i32, state.height as i32);
    frame.capture();

    while !state.ready && !state.failed && !state.stopped {
        if Instant::now() >= deadline {
            frame.destroy();
            buffer.destroy();
            return Err("ext DMA-BUF capture timed out".into());
        }
        dispatch_before(queue, state, deadline)
            .map_err(|err| format!("ext DMA-BUF wait: {err}"))?;
    }
    frame.destroy();
    buffer.destroy();

    if !state.ready {
        return Err("ext DMA-BUF frame failed".into());
    }
    if (state.width, state.height) != (width, height) {
        return Err("DMA-BUF capture dimensions changed".into());
    }
    if state.transform != Transform::Normal {
        return Err(format!(
            "ext DMA-BUF transform {:?} requires CPU rotation fallback",
            state.transform
        ));
    }

    captured_dmabuf(alloc, monitor, width, height, deadline)
}

#[cfg(feature = "wgpu-backend")]
fn captured_dmabuf(
    alloc: AllocatedDmabuf,
    monitor: &MonitorInfo,
    width: u32,
    height: u32,
    deadline: Instant,
) -> Result<CapturedFrame, String> {
    wait_dmabuf(alloc.as_fd().as_raw_fd(), deadline)?;
    let format = alloc.frame_format;
    let color_state = if format.is_hdr() {
        monitor
            .hdr
            .filter(|h| h.capture_encoding == HdrCaptureEncoding::LinearSrgb)
            .map(|h| h.color_state())
            .unwrap_or_else(|| format.default_color_state())
    } else {
        ColorState::SDR
    };
    let shared = alloc.into_shared_texture();
    Ok(CapturedFrame {
        width,
        height,
        stride: width as usize * format.bytes_per_pixel(),
        format,
        bytes: Arc::from([]),
        shared: Some(shared),
        monitor: monitor.clone(),
        color_state,
    })
}

// Reused per-worker Wayland connection and bound globals to avoid repeated
// `registry_queue_init` object accumulation on long-lived connections.
struct ExtConn {
    conn: Connection,
    queue: wayland_client::EventQueue<ExtState>,
    qh: QueueHandle<ExtState>,
    shm: WlShm,
    source_mgr: ExtOutputImageCaptureSourceManagerV1,
    capture_mgr: ExtImageCopyCaptureManagerV1,
    #[cfg(feature = "wgpu-backend")]
    dmabuf: Option<ZwpLinuxDmabufV1>,
    state: ExtState,
}

impl ExtConn {
    fn connect(want_dmabuf: bool, deadline: Instant) -> Result<Self, CaptureError> {
        let deadline = crate::wayland::setup_deadline().min(deadline);
        let conn = crate::wayland::connect()
            .map_err(|err| CaptureError::Backend(format!("wayland connect: {err}")))?;
        let (globals, mut queue) = registry_queue_init::<ExtState>(&conn, deadline)
            .map_err(|err| discovery_error("ext registry", err, deadline))?;
        let qh = queue.handle();

        let source_mgr: ExtOutputImageCaptureSourceManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| CaptureError::Unsupported)?;
        let capture_mgr: ExtImageCopyCaptureManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| CaptureError::Unsupported)?;
        let shm: WlShm = globals
            .bind(&qh, 1..=2, ())
            .map_err(|_| CaptureError::Unsupported)?;
        #[cfg(feature = "wgpu-backend")]
        let dmabuf: Option<ZwpLinuxDmabufV1> = if want_dmabuf {
            globals.bind(&qh, 3..=4, ()).ok()
        } else {
            None
        };
        #[cfg(not(feature = "wgpu-backend"))]
        let _ = want_dmabuf;

        let mut state = ExtState {
            outputs: Vec::new(),
            width: 0,
            height: 0,
            shm_formats: Vec::new(),
            #[cfg(feature = "wgpu-backend")]
            dmabuf_device: None,
            #[cfg(feature = "wgpu-backend")]
            dmabuf_offers: Vec::new(),
            #[cfg(feature = "wgpu-backend")]
            buffer_created: None,
            #[cfg(feature = "wgpu-backend")]
            buffer_failed: false,
            constraints_done: false,
            stopped: false,
            transform: Transform::Normal,
            ready: false,
            failed: false,
        };
        for global in globals.list() {
            if global.interface == "wl_output" {
                let output: WlOutput =
                    globals
                        .registry()
                        .bind(global.name, global.version.min(4), &qh, global.name);
                state.outputs.push(OutputInfo {
                    global_name: global.name,
                    output,
                    name: None,
                    transform: Transform::Normal,
                });
            }
        }
        roundtrip(&conn, &mut queue, &mut state, deadline)
            .map_err(|err| discovery_error("ext roundtrip outputs", err, deadline))?;

        Ok(Self {
            conn,
            queue,
            qh,
            shm,
            source_mgr,
            capture_mgr,
            #[cfg(feature = "wgpu-backend")]
            dmabuf,
            state,
        })
    }

    fn reset_per_capture(&mut self) {
        self.state.width = 0;
        self.state.height = 0;
        self.state.shm_formats.clear();
        #[cfg(feature = "wgpu-backend")]
        {
            self.state.dmabuf_device = None;
            self.state.dmabuf_offers.clear();
            self.state.buffer_created = None;
            self.state.buffer_failed = false;
        }
        self.state.constraints_done = false;
        self.state.stopped = false;
        self.state.transform = Transform::Normal;
        self.state.ready = false;
        self.state.failed = false;
    }
}

impl Drop for ExtConn {
    fn drop(&mut self) {
        self.capture_mgr.destroy();
        if self.shm.version() >= 2 {
            self.shm.release();
        }
        self.source_mgr.destroy();
        #[cfg(feature = "wgpu-backend")]
        if let Some(dmabuf) = self.dmabuf.take() {
            dmabuf.destroy();
        }
        for entry in self.state.outputs.drain(..) {
            if entry.output.version() >= 3 {
                entry.output.release();
            }
        }
        let _ = self.conn.flush();
    }
}

fn capture_ext_image_copy(
    monitor: &MonitorInfo,
    shared: bool,
    wl_cache: &mut WaylandCaptureCache,
    allocator_slot: &mut AllocatorSlot,
    deadline: Instant,
) -> Result<CapturedFrame, CaptureError> {
    if wl_cache
        .ext
        .as_ref()
        .is_none_or(|ext| find_target_output(&ext.state.outputs, monitor).is_none())
    {
        wl_cache.ext = Some(ExtConn::connect(shared, deadline)?);
    }
    #[cfg(feature = "wgpu-backend")]
    if shared
        && wl_cache
            .ext
            .as_ref()
            .is_some_and(|ext| ext.dmabuf.is_none())
    {
        wl_cache.ext = Some(ExtConn::connect(true, deadline)?);
    }
    let ext = wl_cache.ext.as_mut().expect("ext conn initialized");
    ext.reset_per_capture();

    let Some(target_output) = find_target_output(&ext.state.outputs, monitor) else {
        wl_cache.ext = None;
        return Err(CaptureError::NoMonitor);
    };
    let source = ext.source_mgr.create_source(&target_output, &ext.qh, ());
    let session = ext
        .capture_mgr
        .create_session(&source, CaptureOptions::empty(), &ext.qh, ());

    let mut fatal_conn = false;
    let result = (|| {
        while !ext.state.constraints_done && !ext.state.stopped {
            if Instant::now() >= deadline {
                return Err(CaptureError::Timeout);
            }
            dispatch_before(&mut ext.queue, &mut ext.state, deadline).map_err(|err| {
                fatal_conn = true;
                CaptureError::Backend(format!("ext constraints: {err}"))
            })?;
        }
        if ext.state.stopped || ext.state.width == 0 || ext.state.height == 0 {
            return Err(CaptureError::Backend("ext capture session stopped".into()));
        }

        #[cfg(feature = "wgpu-backend")]
        if shared && let Some(dmabuf_mgr) = ext.dmabuf.as_ref() {
            match try_ext_dmabuf_capture(
                monitor,
                dmabuf_mgr,
                &session,
                &mut ext.queue,
                &ext.qh,
                &mut ext.state,
                allocator_slot,
                deadline.min(Instant::now() + DMABUF_TIMEOUT),
            ) {
                Ok(frame) => return Ok(frame),
                Err(err) => {
                    log::debug!("ext DMA-BUF capture skipped ({err}); falling back to wl_shm");
                }
            }
        }
        #[cfg(not(feature = "wgpu-backend"))]
        let _ = (shared, allocator_slot);

        let format = pick_shm_format(&ext.state.shm_formats).ok_or_else(|| {
            CaptureError::Backend(format!(
                "ext capture offered no supported shm format: {:?}",
                ext.state.shm_formats
            ))
        })?;
        let (width, height) = (ext.state.width, ext.state.height);
        let stride = (width as usize)
            .checked_mul(4)
            .ok_or_else(|| CaptureError::Backend("ext shm stride overflow".into()))?;
        let len = stride
            .checked_mul(ext.state.height as usize)
            .ok_or_else(|| CaptureError::Backend("ext shm size overflow".into()))?;
        let slot = ShmSlot::new(len)?;
        let pool = ext
            .shm
            .create_pool(slot.fd.as_fd(), len as i32, &ext.qh, ());
        let buffer = pool.create_buffer(
            0,
            ext.state.width as i32,
            ext.state.height as i32,
            stride as i32,
            format,
            &ext.qh,
            (),
        );
        ext.state.ready = false;
        ext.state.failed = false;
        ext.state.transform = Transform::Normal;
        let frame = session.create_frame(&ext.qh, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, ext.state.width as i32, ext.state.height as i32);
        frame.capture();

        while !ext.state.ready && !ext.state.failed && !ext.state.stopped {
            if Instant::now() >= deadline {
                frame.destroy();
                buffer.destroy();
                pool.destroy();
                return Err(CaptureError::Timeout);
            }
            dispatch_before(&mut ext.queue, &mut ext.state, deadline).map_err(|err| {
                fatal_conn = true;
                CaptureError::Backend(format!("ext capture wait: {err}"))
            })?;
        }
        let converted = if (width, height) != (ext.state.width, ext.state.height) {
            Err(CaptureError::NoMonitor)
        } else if ext.state.ready {
            convert_shm_to_bgra8(
                slot.as_slice(),
                ext.state.width,
                ext.state.height,
                stride,
                format,
                false,
                ext.state.transform,
            )
            .map(|(w, h, bytes)| bgra_frame(bytes, w, h, monitor))
        } else {
            Err(CaptureError::Backend("ext capture frame failed".into()))
        };
        frame.destroy();
        buffer.destroy();
        pool.destroy();
        converted
    })();

    session.destroy();
    source.destroy();
    let _ = ext.conn.flush();
    if fatal_conn || matches!(result, Err(CaptureError::Timeout)) {
        wl_cache.ext = None;
    }
    result
}

// ---------------------------------------------------------------------------
// Tier 2: wlr-screencopy-unstable-v1 (v1–v3)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct WlrBufferOffer {
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

#[cfg(feature = "wgpu-backend")]
#[derive(Clone, Copy)]
struct WlrDmabufOffer {
    format: u32,
    width: u32,
    height: u32,
}

struct WlrState {
    outputs: Vec<OutputInfo>,
    offers: Vec<WlrBufferOffer>,
    #[cfg(feature = "wgpu-backend")]
    dmabuf_offers: Vec<WlrDmabufOffer>,
    #[cfg(feature = "wgpu-backend")]
    dmabuf_modifiers: std::collections::HashMap<u32, Vec<u64>>,
    #[cfg(feature = "wgpu-backend")]
    buffer_created: Option<WlBuffer>,
    #[cfg(feature = "wgpu-backend")]
    buffer_failed: bool,
    buffer_done: bool,
    y_invert: bool,
    ready: bool,
    failed: bool,
}

impl Dispatch<WlOutput, u32> for WlrState {
    fn event(
        state: &mut Self,
        _proxy: &WlOutput,
        event: wl_output::Event,
        global_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(entry) = state
            .outputs
            .iter_mut()
            .find(|o| o.global_name == *global_name)
        else {
            return;
        };
        match event {
            wl_output::Event::Name { name } if !name.is_empty() => entry.name = Some(name),
            wl_output::Event::Geometry {
                transform: WEnum::Value(transform),
                ..
            } => {
                entry.transform = transform;
            }
            _ => {}
        }
    }
}

delegate_noop!(WlrState: ignore WlShm);
delegate_noop!(WlrState: ignore WlShmPool);
delegate_noop!(WlrState: ignore WlBuffer);
delegate_noop!(WlrState: ignore ZwlrScreencopyManagerV1);

#[cfg(feature = "wgpu-backend")]
impl Dispatch<ZwpLinuxDmabufV1, ()> for WlrState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpLinuxDmabufV1,
        event: zwp_linux_dmabuf_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwp_linux_dmabuf_v1::Event::Modifier {
            format,
            modifier_hi,
            modifier_lo,
        } = event
        {
            let modifier = (u64::from(modifier_hi) << 32) | u64::from(modifier_lo);
            state
                .dmabuf_modifiers
                .entry(format)
                .or_default()
                .push(modifier);
        }
    }
}

#[cfg(feature = "wgpu-backend")]
impl Dispatch<ZwpLinuxBufferParamsV1, ()> for WlrState {
    fn event(
        state: &mut Self,
        _proxy: &ZwpLinuxBufferParamsV1,
        event: zwp_linux_buffer_params_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_linux_buffer_params_v1::Event::Created { buffer } => {
                state.buffer_created = Some(buffer);
            }
            zwp_linux_buffer_params_v1::Event::Failed => {
                state.buffer_failed = true;
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(WlrState, ZwpLinuxBufferParamsV1, [
        zwp_linux_buffer_params_v1::EVT_CREATED_OPCODE => (WlBuffer, ()),
    ]);
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for WlrState {
    fn event(
        state: &mut Self,
        _proxy: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format: WEnum::Value(fmt),
                width,
                height,
                stride,
            } => {
                state.offers.push(WlrBufferOffer {
                    format: fmt,
                    width,
                    height,
                    stride,
                });
            }
            #[cfg(feature = "wgpu-backend")]
            zwlr_screencopy_frame_v1::Event::LinuxDmabuf {
                format,
                width,
                height,
            } => {
                state.dmabuf_offers.push(WlrDmabufOffer {
                    format,
                    width,
                    height,
                });
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.buffer_done = true;
            }
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: WEnum::Value(f),
            } => {
                state.y_invert = f.contains(ScreencopyFlags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                state.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.failed = true;
            }
            _ => {}
        }
    }
}

#[cfg(feature = "wgpu-backend")]
#[allow(clippy::too_many_arguments)]
fn try_wlr_dmabuf_capture(
    monitor: &MonitorInfo,
    dmabuf: &ZwpLinuxDmabufV1,
    frame: &ZwlrScreencopyFrameV1,
    queue: &mut wayland_client::EventQueue<WlrState>,
    qh: &QueueHandle<WlrState>,
    state: &mut WlrState,
    allocator_slot: &mut AllocatorSlot,
    deadline: Instant,
) -> Result<CapturedFrame, String> {
    if state.dmabuf_offers.is_empty() {
        return Err("wlr screencopy offered no linux_dmabuf formats".into());
    }
    let width = state.dmabuf_offers[0].width;
    let height = state.dmabuf_offers[0].height;
    if width == 0 || height == 0 {
        return Err("wlr linux_dmabuf offered zero dimensions".into());
    }
    let offers: Vec<DmabufOffer> = state
        .dmabuf_offers
        .iter()
        .filter(|o| o.width == width && o.height == height)
        .map(|o| DmabufOffer {
            format: o.format,
            modifiers: state
                .dmabuf_modifiers
                .get(&o.format)
                .cloned()
                .unwrap_or_default(),
        })
        .collect();
    let want_hdr = requested_encoding(monitor) == Some(HdrCaptureEncoding::LinearSrgb);
    let allocator = ensure_allocator(allocator_slot, None)?;
    let alloc = allocator.allocate(width, height, &offers, want_hdr)?;

    state.buffer_created = None;
    state.buffer_failed = false;
    let params = dmabuf.create_params(qh, ());
    params.add(
        alloc.as_fd(),
        0,
        alloc.offset as u32,
        alloc.stride as u32,
        (alloc.modifier >> 32) as u32,
        alloc.modifier as u32,
    );
    params.create(
        width as i32,
        height as i32,
        alloc.drm_format,
        DmabufFlags::empty(),
    );

    while state.buffer_created.is_none() && !state.buffer_failed {
        if Instant::now() >= deadline {
            params.destroy();
            return Err("wlr DMA-BUF wl_buffer creation timed out".into());
        }
        dispatch_before(queue, state, deadline)
            .map_err(|err| format!("wlr DMA-BUF buffer dispatch: {err}"))?;
    }
    params.destroy();

    let Some(buffer) = state.buffer_created.take() else {
        return Err("compositor rejected wlr DMA-BUF wl_buffer".into());
    };

    state.ready = false;
    state.failed = false;
    state.y_invert = false;
    frame.copy(&buffer);

    while !state.ready && !state.failed {
        if Instant::now() >= deadline {
            buffer.destroy();
            return Err("wlr DMA-BUF capture timed out".into());
        }
        dispatch_before(queue, state, deadline)
            .map_err(|err| format!("wlr DMA-BUF wait: {err}"))?;
    }
    buffer.destroy();

    if !state.ready {
        return Err("wlr DMA-BUF frame failed".into());
    }
    if state.y_invert {
        return Err("wlr DMA-BUF frame is y-inverted; falling back to wl_shm".into());
    }

    captured_dmabuf(alloc, monitor, width, height, deadline)
}

struct WlrConn {
    conn: Connection,
    queue: wayland_client::EventQueue<WlrState>,
    qh: QueueHandle<WlrState>,
    shm: WlShm,
    manager: ZwlrScreencopyManagerV1,
    #[cfg(feature = "wgpu-backend")]
    dmabuf: Option<ZwpLinuxDmabufV1>,
    state: WlrState,
}

impl WlrConn {
    fn connect(want_dmabuf: bool, deadline: Instant) -> Result<Self, CaptureError> {
        let deadline = crate::wayland::setup_deadline().min(deadline);
        let conn = crate::wayland::connect()
            .map_err(|err| CaptureError::Backend(format!("wayland connect: {err}")))?;
        let (globals, mut queue) = registry_queue_init::<WlrState>(&conn, deadline)
            .map_err(|err| discovery_error("wlr registry", err, deadline))?;
        let qh = queue.handle();

        let manager: ZwlrScreencopyManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|_| CaptureError::Unsupported)?;
        let shm: WlShm = globals
            .bind(&qh, 1..=2, ())
            .map_err(|_| CaptureError::Unsupported)?;
        #[cfg(feature = "wgpu-backend")]
        let dmabuf: Option<ZwpLinuxDmabufV1> = if want_dmabuf && manager.version() >= 3 {
            globals.bind(&qh, 3..=3, ()).ok()
        } else {
            None
        };
        #[cfg(not(feature = "wgpu-backend"))]
        let _ = want_dmabuf;

        let mut state = WlrState {
            outputs: Vec::new(),
            offers: Vec::new(),
            #[cfg(feature = "wgpu-backend")]
            dmabuf_offers: Vec::new(),
            #[cfg(feature = "wgpu-backend")]
            dmabuf_modifiers: std::collections::HashMap::new(),
            #[cfg(feature = "wgpu-backend")]
            buffer_created: None,
            #[cfg(feature = "wgpu-backend")]
            buffer_failed: false,
            buffer_done: false,
            y_invert: false,
            ready: false,
            failed: false,
        };
        for global in globals.list() {
            if global.interface == "wl_output" {
                let output: WlOutput =
                    globals
                        .registry()
                        .bind(global.name, global.version.min(4), &qh, global.name);
                state.outputs.push(OutputInfo {
                    global_name: global.name,
                    output,
                    name: None,
                    transform: Transform::Normal,
                });
            }
        }
        roundtrip(&conn, &mut queue, &mut state, deadline)
            .map_err(|err| discovery_error("wlr roundtrip outputs", err, deadline))?;

        Ok(Self {
            conn,
            queue,
            qh,
            shm,
            manager,
            #[cfg(feature = "wgpu-backend")]
            dmabuf,
            state,
        })
    }

    fn reset_per_capture(&mut self) {
        self.state.offers.clear();
        #[cfg(feature = "wgpu-backend")]
        {
            self.state.dmabuf_offers.clear();
            self.state.buffer_created = None;
            self.state.buffer_failed = false;
        }
        self.state.buffer_done = false;
        self.state.y_invert = false;
        self.state.ready = false;
        self.state.failed = false;
    }
}

impl Drop for WlrConn {
    fn drop(&mut self) {
        self.manager.destroy();
        if self.shm.version() >= 2 {
            self.shm.release();
        }
        #[cfg(feature = "wgpu-backend")]
        if let Some(dmabuf) = self.dmabuf.take() {
            dmabuf.destroy();
        }
        for entry in self.state.outputs.drain(..) {
            if entry.output.version() >= 3 {
                entry.output.release();
            }
        }
        let _ = self.conn.flush();
    }
}

fn capture_wlr_screencopy(
    monitor: &MonitorInfo,
    shared: bool,
    wl_cache: &mut WaylandCaptureCache,
    allocator_slot: &mut AllocatorSlot,
    deadline: Instant,
) -> Result<CapturedFrame, CaptureError> {
    if wl_cache
        .wlr
        .as_ref()
        .is_none_or(|wlr| find_target_output(&wlr.state.outputs, monitor).is_none())
    {
        wl_cache.wlr = Some(WlrConn::connect(shared, deadline)?);
    }
    #[cfg(feature = "wgpu-backend")]
    if shared
        && wl_cache
            .wlr
            .as_ref()
            .is_some_and(|wlr| wlr.dmabuf.is_none() && wlr.manager.version() >= 3)
    {
        wl_cache.wlr = Some(WlrConn::connect(true, deadline)?);
    }
    let wlr = wl_cache.wlr.as_mut().expect("wlr conn initialized");
    wlr.reset_per_capture();

    let Some(target_output) = find_target_output(&wlr.state.outputs, monitor) else {
        wl_cache.wlr = None;
        return Err(CaptureError::NoMonitor);
    };
    #[cfg_attr(not(feature = "wgpu-backend"), allow(unused_mut))]
    let mut frame = wlr.manager.capture_output(0, &target_output, &wlr.qh, ());
    let wait_buffer_done = wlr.manager.version() >= 3;

    let mut fatal_conn = false;
    let result = (|| {
        if wait_buffer_done {
            while !wlr.state.buffer_done && !wlr.state.failed {
                if Instant::now() >= deadline {
                    return Err(CaptureError::Timeout);
                }
                dispatch_before(&mut wlr.queue, &mut wlr.state, deadline).map_err(|err| {
                    fatal_conn = true;
                    CaptureError::Backend(format!("wlr buffer_done: {err}"))
                })?;
            }
        } else {
            roundtrip(&wlr.conn, &mut wlr.queue, &mut wlr.state, deadline).map_err(|err| {
                fatal_conn = true;
                discovery_error("wlr buffer roundtrip", err, deadline)
            })?;
        }
        if wlr.state.failed {
            return Err(CaptureError::Backend("wlr screencopy failed".into()));
        }

        // wlr-screencopy, unlike ext-image-copy, has no per-frame transform.
        // Read it from the captured wl_output and rotate in the SHM path.
        let transform = wlr
            .state
            .outputs
            .iter()
            .find(|o| o.output == target_output)
            .map_or(Transform::Normal, |o| o.transform);
        #[cfg(feature = "wgpu-backend")]
        if shared
            && transform == Transform::Normal
            && let Some(dmabuf_mgr) = wlr.dmabuf.as_ref()
        {
            match try_wlr_dmabuf_capture(
                monitor,
                dmabuf_mgr,
                &frame,
                &mut wlr.queue,
                &wlr.qh,
                &mut wlr.state,
                allocator_slot,
                deadline.min(Instant::now() + DMABUF_TIMEOUT),
            ) {
                Ok(captured) => return Ok(captured),
                Err(err) => {
                    log::debug!("wlr DMA-BUF capture skipped ({err}); falling back to wl_shm");
                    // A screencopy frame cannot be reused after a copy attempt.
                    frame.destroy();
                    wlr.reset_per_capture();
                    frame = wlr.manager.capture_output(0, &target_output, &wlr.qh, ());
                    if wait_buffer_done {
                        while !wlr.state.buffer_done && !wlr.state.failed {
                            if Instant::now() >= deadline {
                                return Err(CaptureError::Timeout);
                            }
                            dispatch_before(&mut wlr.queue, &mut wlr.state, deadline).map_err(
                                |e| {
                                    fatal_conn = true;
                                    CaptureError::Backend(format!("wlr shm retry buffer_done: {e}"))
                                },
                            )?;
                        }
                    } else {
                        roundtrip(&wlr.conn, &mut wlr.queue, &mut wlr.state, deadline).map_err(
                            |e| {
                                fatal_conn = true;
                                discovery_error("wlr shm retry roundtrip", e, deadline)
                            },
                        )?;
                    }
                    if wlr.state.failed {
                        return Err(CaptureError::Backend("wlr screencopy retry failed".into()));
                    }
                }
            }
        }
        #[cfg(not(feature = "wgpu-backend"))]
        let _ = (shared, allocator_slot);

        let offer = wlr
            .state
            .offers
            .iter()
            .copied()
            .filter_map(|offer| format_priority(offer.format).map(|prio| (prio, offer)))
            .min_by_key(|(prio, _)| *prio)
            .map(|(_, offer)| offer)
            .ok_or_else(|| {
                CaptureError::Backend("wlr screencopy offered no supported shm format".into())
            })?;
        if offer.width == 0 || offer.width > offer.stride / 4 {
            return Err(CaptureError::Backend("invalid wlr shm stride".into()));
        }
        let len = (offer.stride as usize)
            .checked_mul(offer.height as usize)
            .ok_or_else(|| CaptureError::Backend("wlr shm size overflow".into()))?;
        let slot = ShmSlot::new(len)?;
        let pool = wlr
            .shm
            .create_pool(slot.fd.as_fd(), len as i32, &wlr.qh, ());
        let buffer = pool.create_buffer(
            0,
            offer.width as i32,
            offer.height as i32,
            offer.stride as i32,
            offer.format,
            &wlr.qh,
            (),
        );
        frame.copy(&buffer);

        while !wlr.state.ready && !wlr.state.failed {
            if Instant::now() >= deadline {
                buffer.destroy();
                pool.destroy();
                return Err(CaptureError::Timeout);
            }
            dispatch_before(&mut wlr.queue, &mut wlr.state, deadline).map_err(|err| {
                fatal_conn = true;
                CaptureError::Backend(format!("wlr capture wait: {err}"))
            })?;
        }
        let converted = if wlr.state.ready {
            convert_shm_to_bgra8(
                slot.as_slice(),
                offer.width,
                offer.height,
                offer.stride as usize,
                offer.format,
                wlr.state.y_invert,
                transform,
            )
            .map(|(w, h, bytes)| bgra_frame(bytes, w, h, monitor))
        } else {
            Err(CaptureError::Backend("wlr screencopy frame failed".into()))
        };
        buffer.destroy();
        pool.destroy();
        converted
    })();

    frame.destroy();
    let _ = wlr.conn.flush();
    if fatal_conn || matches!(result, Err(CaptureError::Timeout)) {
        wl_cache.wlr = None;
    }
    result
}

// ---------------------------------------------------------------------------
// Tier 2.5: org.kde.KWin.ScreenShot2 (KDE Plasma Wayland)
// ---------------------------------------------------------------------------

/// Normalize a KWin ScreenShot2 QImage buffer to packed BGRA8 in place:
/// rows are compacted forward when stride has padding, then alpha/red-blue
/// channels are fixed without allocating a second whole-frame buffer.
fn qimage_to_bgra8(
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

fn try_capture_kwin_screenshot2(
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

// ---------------------------------------------------------------------------
// Tier 3: xdg-desktop-portal (ScreenCast/PipeWire or Screenshot)
// ---------------------------------------------------------------------------

fn screencast_token_path(monitor: &MonitorInfo, single: bool) -> Option<PathBuf> {
    let dir = iris_core::color::app_data_dir()?;
    if single {
        return Some(dir.join("screencast_token"));
    }
    // Connector names come from the compositor. Encode the bytes to keep
    // each grant scoped to a single output without interpreting path syntax.
    let key: String = monitor
        .device_name
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some(dir.join(format!("screencast_token_{key}")))
}

fn load_screencast_token(path: Option<&PathBuf>) -> Option<String> {
    let token = std::fs::read_to_string(path?).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

fn save_screencast_token(path: Option<PathBuf>, token: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(path) = path {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
        {
            let _ = file.write_all(token.as_bytes());
        }
    }
}

fn portal_error(stage: &str, err: ashpd::Error) -> CaptureError {
    use ashpd::{Error, PortalError, desktop::ResponseError};
    // Some proxy calls return a raw D-Bus method error even for a known
    // portal response. Decode it before deciding whether another API may run.
    let err = match err {
        Error::Zbus(e) | Error::Portal(PortalError::ZBus(e)) => Error::Portal(PortalError::from(e)),
        err => err,
    };
    match &err {
        Error::NoResponse
        | Error::Response(ResponseError::Cancelled)
        | Error::Portal(PortalError::Cancelled(_) | PortalError::WindowDestroyed(_)) => {
            CaptureError::Cancelled
        }
        Error::Portal(PortalError::NotAllowed(_)) => CaptureError::PermissionDenied,
        Error::Portal(PortalError::ZBus(e)) if dbus_access_denied(e) => {
            CaptureError::PermissionDenied
        }
        // Code 2 represents an interaction that ended without granting access.
        // Do not open a second permission prompt in that case.
        Error::Response(ResponseError::Other) => CaptureError::PermissionDenied,
        _ => CaptureError::Backend(format!("{stage}: {err}")),
    }
}

fn dbus_access_denied(err: &zbus::Error) -> bool {
    match err {
        zbus::Error::MethodError(name, ..) => {
            name.as_str() == "org.freedesktop.DBus.Error.AccessDenied"
        }
        zbus::Error::FDO(inner) => matches!(**inner, zbus::fdo::Error::AccessDenied(_)),
        _ => false,
    }
}

fn remaining(deadline: Instant) -> Result<Duration, CaptureError> {
    deadline
        .checked_duration_since(Instant::now())
        .ok_or(CaptureError::Timeout)
}

/// Poll revocation first. A disappearing session can also make the pending
/// method fail, which must not be mistaken for permission to retry.
async fn portal_until<T>(
    deadline: Instant,
    cancelled: impl Future<Output = ()>,
    work: impl Future<Output = Result<T, CaptureError>>,
) -> Result<T, CaptureError> {
    use futures_lite::future::or;
    remaining(deadline)?;
    let stop = async {
        cancelled.await;
        Err(CaptureError::Cancelled)
    };
    let expired = async {
        async_io::Timer::at(deadline).await;
        Err(CaptureError::Timeout)
    };
    or(or(stop, expired), work).await
}

fn capture_portal(
    monitor: &MonitorInfo,
    deadline: Instant,
    cache: &mut WaylandCaptureCache,
    handoff: Option<&CaptureReply>,
    kwin: KwinCapture,
) -> Result<Option<CapturedFrame>, CaptureError> {
    // The user can select another output in the portal. Keep its identity
    // through any technical fallback and never silently switch back.
    let mut target = monitor.clone();
    let result = block_on_timeout(
        remaining(deadline)?,
        capture_portal_screencast(&mut target, deadline, cache, handoff),
    );
    if result.is_err() {
        cache.portal = None;
    }
    match result {
        Err(CaptureError::Backend(err)) => {
            log::debug!("ScreenCast portal capture unavailable ({err})");
            if kwin == KwinCapture::AfterScreenCast {
                // Only technical failure may switch backends, using the
                // output the user selected in the portal if it was resolved.
                match try_capture_kwin_screenshot2(&target, deadline) {
                    Ok(frame) => return finish_capture("KWin ScreenShot2", frame).map(Some),
                    Err(err) => log::debug!("KWin ScreenShot2 unavailable ({err})"),
                }
            }
            let deadline = deadline.min(Instant::now() + PORTAL_AUTH_TIMEOUT);
            block_on_timeout(
                remaining(deadline)?,
                capture_portal_screenshot(&target, deadline),
            )
            .map(Some)
        }
        result => result,
    }
}

/// ScreenCast positions and sizes use compositor coordinates. A missing
/// position is safe only when the remaining metadata identifies one output.
/// An opaque stream or mapping ID is not a connector name.
fn stream_monitor(
    monitors: &[MonitorInfo],
    position: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
) -> Option<&MonitorInfo> {
    let mut candidates = monitors.iter().filter(|monitor| {
        let r = crate::display::logical_bounds(monitor);
        position.is_none_or(|pos| pos == (r.x, r.y))
            && size.is_none_or(|dimensions| dimensions == (r.w, r.h))
    });
    let selected = candidates.next()?;
    candidates.next().is_none().then_some(selected)
}

/// An offered texture already defines the output, dimensions and color mode.
/// Read one new CPU frame from the authorized node without reopening the picker.
#[cfg(feature = "wgpu-backend")]
async fn retry_linear_capture(
    remote: impl Future<Output = Result<OwnedFd, CaptureError>>,
    mode: crate::pipewire_capture::CaptureMode,
    node_id: u32,
    monitor: &MonitorInfo,
    deadline: Instant,
) -> Result<Arc<[u8]>, String> {
    use crate::pipewire_capture::{self, Modifiers, Outcome};
    // Let the surrounding portal watcher process queued revocations.
    futures_lite::future::yield_now().await;
    let fd = remote.await.map_err(|e| e.to_string())?;
    let budget = remaining(deadline).map_err(|e| e.to_string())?;
    let outcome = pipewire_capture::capture(
        pipewire_capture::FormatRequest::Exact(mode),
        fd,
        node_id,
        monitor,
        budget,
        None,
        &Modifiers::default(),
    )
    .await?;
    futures_lite::future::yield_now().await;
    let Outcome::Cpu(frame) = outcome else {
        return Err("expected a CPU frame from PipeWire".into());
    };
    finish_capture("ScreenCast / PipeWire", frame)
        .map(|frame| frame.bytes)
        .map_err(|err| err.to_string())
}

async fn capture_portal_screencast(
    monitor: &mut MonitorInfo,
    deadline: Instant,
    cache: &mut WaylandCaptureCache,
    handoff: Option<&CaptureReply>,
) -> Result<Option<CapturedFrame>, CaptureError> {
    use ashpd::desktop::PersistMode;
    use ashpd::desktop::screencast::{CursorMode, SourceType};

    cache.prepare_portal().await?;
    let proxy = cache.portal.as_ref().expect("portal prepared");
    // Reserve part of the same request budget for closing the session even
    // if the picker stalls or a PipeWire remote never arrives.
    let deadline = deadline - Duration::from_secs(2);
    remaining(deadline)?;
    let mut owners = proxy
        .receive_owner_changed()
        .await
        .map_err(|err| portal_error("screencast owner", err.into()))?;
    let session = portal_until(
        deadline,
        async {
            owners.next().await;
        },
        async {
            proxy
                .create_session()
                .await
                .map_err(|err| portal_error("screencast session", err))
        },
    )
    .await?;
    let capture = async {
        let monitors = crate::display::monitors();
        if !monitors.iter().any(|m| {
            m.device_name == monitor.device_name && m.native_handle == monitor.native_handle
        }) {
            return Err(CaptureError::NoMonitor);
        }
        let token_path = screencast_token_path(monitor, monitors.len() == 1);
        let saved_token = load_screencast_token(token_path.as_ref());
        let authorize = async {
            proxy
                .select_sources(
                    &session,
                    CursorMode::Hidden,
                    SourceType::Monitor.into(),
                    false,
                    saved_token.as_deref(),
                    PersistMode::ExplicitlyRevoked,
                )
                .await
                .and_then(|request| request.response())
                .map_err(|err| portal_error("screencast select", err))?;
            proxy
                .start(&session, None)
                .await
                .and_then(|request| request.response())
                .map_err(|err| portal_error("screencast start", err))
        };
        let response = futures_lite::future::or(authorize, async {
            async_io::Timer::after(PORTAL_AUTH_TIMEOUT).await;
            Err(CaptureError::Timeout)
        })
        .await;
        // Restore tokens are single use. Store the replacement only after
        // resolving the authorized output, including when its position changed.
        if saved_token.is_some()
            && let Some(path) = token_path
        {
            let _ = std::fs::remove_file(path);
        }
        let response = response?;
        let [stream] = response.streams() else {
            return Err(CaptureError::NoMonitor);
        };
        if stream
            .source_type()
            .is_some_and(|ty| ty != SourceType::Monitor)
        {
            return Err(CaptureError::NoMonitor);
        }
        let monitors = crate::display::monitors();
        let selected = stream_monitor(&monitors, stream.position(), stream.size())
            .ok_or(CaptureError::NoMonitor)?;
        if saved_token.is_some() && selected.device_name != monitor.device_name {
            log::warn!(
                "restored ScreenCast output differs from requested monitor; select it again"
            );
            return Err(CaptureError::NoMonitor);
        }
        if let Some(token) = response.restore_token() {
            save_screencast_token(screencast_token_path(selected, monitors.len() == 1), token);
        }
        *monitor = selected.clone();
        let node_id = stream.pipe_wire_node_id();

        // A duplicated fd shares the same PipeWire protocol state. Reopen
        // the remote for every new client, including SDR and GStreamer.
        let open_remote = || async {
            proxy
                .open_pipe_wire_remote(&session)
                .await
                .map_err(|err| portal_error("open_pipe_wire_remote", err))
        };
        use crate::pipewire_capture::{self, Modifiers, Outcome};
        let encoding = requested_encoding(monitor);
        for &offer in pipewire_capture::FormatRequest::attempts(encoding) {
            #[cfg(feature = "wgpu-backend")]
            let mut modifiers = handoff
                .map(|_| Modifiers::for_monitor(offer, monitor))
                .unwrap_or_default();
            #[cfg(not(feature = "wgpu-backend"))]
            let mut modifiers = Modifiers::default();
            loop {
                let fd = open_remote().await?;
                let budget = remaining(deadline)?;
                match pipewire_capture::capture(
                    offer, fd, node_id, monitor, budget, handoff, &modifiers,
                )
                .await
                {
                    Ok(Outcome::Cpu(frame)) => {
                        return finish_capture("ScreenCast / PipeWire", frame).map(Some);
                    }
                    #[cfg(feature = "wgpu-backend")]
                    Ok(Outcome::Delivered) => return Ok(None),
                    #[cfg(feature = "wgpu-backend")]
                    Ok(Outcome::RetryLinear(request, reason, mode)) => {
                        log::debug!(
                            "retrying {} capture with CPU pixels after DMA-BUF import failed ({reason})",
                            mode.label()
                        );
                        let fallback =
                            retry_linear_capture(open_remote(), mode, node_id, monitor, deadline)
                                .await;
                        request.fallback(reason, fallback);
                        return Ok(None);
                    }
                    Err(err) => {
                        log::debug!("native PipeWire {} capture failed ({err})", offer.label());
                        if modifiers.is_empty() {
                            break;
                        }
                        // Retry a rejected layout in the same color mode
                        // before negotiating a lower precision stream.
                        modifiers = Modifiers::default();
                        futures_lite::future::yield_now().await;
                    }
                }
            }
        }
        let pw_fd = open_remote().await?;
        let remote_fd = pw_fd.as_raw_fd();
        let mut cmd = Command::new("gst-launch-1.0");
        // Make the portal fd inheritable only in this child, never in
        // concurrent clipboard helpers. fcntl is async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(remote_fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd.args([
            "-q",
            "pipewiresrc",
            &format!("fd={remote_fd}"),
            &format!("path={node_id}"),
            "num-buffers=1",
            "!",
            "videoconvert",
            "!",
            "pngenc",
            "snapshot=true",
            "!",
            "fdsink",
            "fd=1",
        ]);
        let stdout = run_command_bounded(
            &mut cmd,
            remaining(deadline)?.min(GST_TIMEOUT),
            MAX_CAPTURE_BYTES,
        )
        .map_err(|err| CaptureError::Backend(format!("gst-launch-1.0: {err}")))?;
        drop(pw_fd);
        let image = decode_image_bytes(&stdout).map_err(CaptureError::Backend)?;
        finish_capture(
            "ScreenCast / GStreamer",
            rgba_to_bgra_frame(&image.rgba, image.width, image.height, monitor),
        )
        .map(Some)
    };
    let watch = async {
        let mut closed = crate::portal::session_closed(proxy, &session)
            .await
            .map_err(|err| portal_error("screencast closed", err.into()))?;
        portal_until(
            deadline,
            async {
                closed.next().await;
            },
            async {
                let result = capture.await;
                // PipeWire and GStreamer perform a bounded synchronous read.
                // Drain revocations queued during it before deciding to retry.
                if !matches!(result, Ok(None)) {
                    futures_lite::future::yield_now().await;
                }
                result
            },
        )
        .await
    };
    let result = portal_until(
        deadline,
        async {
            owners.next().await;
        },
        watch,
    )
    .await;
    let close = portal_until(
        Instant::now() + Duration::from_millis(750),
        std::future::pending(),
        async {
            session
                .close()
                .await
                .map_err(|err| portal_error("screencast close", err))
        },
    )
    .await;
    if let Err(err) = close {
        log::debug!("closing ScreenCast session: {err}");
    }
    result
}

fn crop_rgba_to_monitor(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    bounds: RectI,
) -> Option<(u32, u32, Vec<u8>)> {
    let crop_x = u32::try_from(bounds.x).ok()?;
    let crop_y = u32::try_from(bounds.y).ok()?;
    let crop_w = bounds.width_u32();
    let crop_h = bounds.height_u32();
    if (img_w > crop_w || img_h > crop_h)
        && crop_w > 0
        && crop_h > 0
        && crop_x.checked_add(crop_w)? <= img_w
        && crop_y.checked_add(crop_h)? <= img_h
        && (img_w as usize)
            .checked_mul(img_h as usize)?
            .checked_mul(4)?
            <= rgba.len()
    {
        let mut cropped = vec![0u8; crop_w as usize * crop_h as usize * 4];
        let row_bytes = crop_w as usize * 4;
        for row in 0..crop_h as usize {
            let src_start = ((crop_y as usize + row) * img_w as usize + crop_x as usize) * 4;
            let dst_start = row * row_bytes;
            cropped[dst_start..dst_start + row_bytes]
                .copy_from_slice(&rgba[src_start..src_start + row_bytes]);
        }
        return Some((crop_w, crop_h, cropped));
    }
    None
}

/// A Screenshot portal image has no output metadata. Only crop when the
/// desktop extent agrees with the pixels and this output still exists.
fn screenshot_bounds(
    monitors: &[MonitorInfo],
    monitor: &MonitorInfo,
    width: u32,
    height: u32,
) -> Option<RectI> {
    let bounds = monitor.bounds_phys;
    let current = monitors.iter().find(|m| {
        m.device_name == monitor.device_name && m.native_handle == monitor.native_handle
    })?;
    if current.bounds_phys != bounds
        || monitors.iter().any(|m| {
            m.native_handle != monitor.native_handle && !m.bounds_phys.intersect(&bounds).is_empty()
        })
    {
        return None;
    }
    let left = monitors.iter().map(|m| m.bounds_phys.x).min()?;
    let top = monitors.iter().map(|m| m.bounds_phys.y).min()?;
    let right = monitors.iter().map(|m| m.bounds_phys.right()).max()?;
    let bottom = monitors.iter().map(|m| m.bounds_phys.bottom()).max()?;
    if (right.abs_diff(left), bottom.abs_diff(top)) != (width, height) {
        return None;
    }
    Some(RectI::new(
        bounds.x.checked_sub(left)?,
        bounds.y.checked_sub(top)?,
        bounds.w,
        bounds.h,
    ))
}

/// Keep the request handle while the picker is open. The high-level
/// Screenshot builder returns its handle only after receiving Response.
/// A dedicated connection also cancels a request if the initial method call
/// itself stalls, independently of long-lived GlobalShortcuts sessions.
async fn request_screenshot(
    conn: &zbus::Connection,
    deadline: Instant,
) -> Result<ashpd::desktop::screenshot::Screenshot, CaptureError> {
    use ashpd::desktop::{Response, screenshot::Screenshot};
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, Value};

    const DEST: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const REQUEST: &str = "org.freedesktop.portal.Request";
    let error = |err: zbus::Error| portal_error("screenshot portal", err.into());
    if !ashpd::is_sandboxed().await
        && let Err(err) = conn
            .call_method(
                Some(DEST),
                PATH,
                Some("org.freedesktop.host.portal.Registry"),
                "Register",
                &(crate::service::APP_ID, HashMap::<&str, Value<'_>>::new()),
            )
            .await
    {
        log::debug!("screenshot portal registration skipped: {err}");
    }
    let proxy = zbus::Proxy::new(conn, DEST, PATH, "org.freedesktop.portal.Screenshot")
        .await
        .map_err(error)?;
    let mut owners = proxy.receive_owner_changed().await.map_err(error)?;
    // Subscribe before Screenshot so even an immediate response is queued.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(DEST)
        .map_err(error)?
        .interface(REQUEST)
        .map_err(error)?
        .member("Response")
        .map_err(error)?
        .build();
    let mut responses = zbus::MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(error)?;
    let options = HashMap::from([
        ("modal", Value::Bool(false)),
        ("interactive", Value::Bool(false)),
    ]);
    let reply = proxy
        .call_method("Screenshot", &("", options))
        .await
        .map_err(error)?;
    let handle: OwnedObjectPath = reply.body().deserialize().map_err(error)?;
    let sender = reply
        .header()
        .sender()
        .cloned()
        .ok_or(CaptureError::Cancelled)?;
    let wait = async {
        while let Some(next) = responses.next().await {
            let msg = next.map_err(error)?;
            let header = msg.header();
            if header.path() == Some(&*handle) && header.sender() == Some(&sender) {
                return match msg
                    .body()
                    .deserialize::<Response<Screenshot>>()
                    .map_err(error)?
                {
                    Response::Ok(image) => Ok(image),
                    Response::Err(err) => Err(portal_error("screenshot portal", err.into())),
                };
            }
        }
        Err(CaptureError::Cancelled)
    };
    let result = portal_until(
        deadline,
        async {
            owners.next().await;
        },
        wait,
    )
    .await;
    if matches!(result, Err(CaptureError::Timeout)) {
        let _ = conn
            .call_method(Some(sender), handle, Some(REQUEST), "Close", &())
            .await;
    }
    result
}

async fn capture_portal_screenshot(
    monitor: &MonitorInfo,
    deadline: Instant,
) -> Result<CapturedFrame, CaptureError> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|err| portal_error("screenshot bus", err.into()))?;
    let response = portal_until(
        deadline - Duration::from_millis(250),
        std::future::pending(),
        request_screenshot(&conn, deadline - Duration::from_millis(750)),
    )
    .await;
    let _ = conn.close().await;
    let response = response?;
    let path = response
        .uri()
        .to_file_path()
        .map_err(|_| CaptureError::Backend("screenshot portal returned non-file URI".into()))?;
    use std::os::unix::fs::OpenOptionsExt;
    let bytes = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&path)
        .and_then(|file| read_limited(file, MAX_CAPTURE_BYTES, deadline))
        .map_err(|err| CaptureError::Backend(format!("read portal screenshot: {err}")));
    let _ = std::fs::remove_file(&path);
    let image = decode_image_bytes(&bytes?).map_err(CaptureError::Backend)?;

    let bounds = screenshot_bounds(
        &crate::display::monitors(),
        monitor,
        image.width,
        image.height,
    )
    .ok_or(CaptureError::NoMonitor)?;
    let frame = if (bounds.width_u32(), bounds.height_u32()) == (image.width, image.height) {
        rgba_to_bgra_frame(&image.rgba, image.width, image.height, monitor)
    } else {
        let (w, h, cropped) = crop_rgba_to_monitor(&image.rgba, image.width, image.height, bounds)
            .ok_or(CaptureError::NoMonitor)?;
        rgba_to_bgra_frame(&cropped, w, h, monitor)
    };
    finish_capture("Screenshot portal", frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_monitor(id: u32, bounds: RectI, scale: f32) -> MonitorInfo {
        MonitorInfo {
            id,
            device_name: format!("DP-{id}"),
            bounds_phys: bounds,
            work_phys: bounds,
            scale,
            hdr: None,
            native_handle: id as isize,
            adapter_luid: 0,
        }
    }

    #[test]
    fn output_identity_requires_current_connector_and_global() {
        let m = test_monitor(5, RectI::new(0, 0, 1280, 800), 1.0);
        assert!(output_matches(Some("DP-5"), 5, &m));
        assert!(output_matches(None, 5, &m));
        assert!(!output_matches(Some("DP-5"), 6, &m));
        assert!(!output_matches(Some("DP-6"), 5, &m));
        assert!(!output_matches(None, 6, &m));
    }

    #[test]
    fn portal_stream_uses_logical_coordinates_and_requires_a_unique_match() {
        let monitors = [
            test_monitor(1, RectI::new(0, 0, 3840, 2160), 2.0),
            test_monitor(2, RectI::new(-1920, 0, 1920, 1080), 1.0),
        ];
        assert_eq!(
            stream_monitor(&monitors, Some((-1920, 0)), Some((1920, 1080))),
            Some(&monitors[1])
        );
        assert_eq!(
            stream_monitor(&monitors, Some((0, 0)), Some((1920, 1080))),
            Some(&monitors[0])
        );
        assert_eq!(
            stream_monitor(&monitors, Some((0, 0)), Some((3840, 2160))),
            None
        );
        assert_eq!(stream_monitor(&monitors, None, Some((1920, 1080))), None);
        assert_eq!(stream_monitor(&monitors, None, None), None);
        assert_eq!(
            stream_monitor(&monitors[..1], None, None),
            Some(&monitors[0])
        );
        assert_eq!(stream_monitor(&monitors, Some((1920, 0)), None), None);
    }

    #[test]
    fn portal_denial_and_cancellation_do_not_request_another_grant() {
        use ashpd::{Error, PortalError, desktop::ResponseError};
        let call = zbus::Message::method_call("/", "Start")
            .unwrap()
            .build(&())
            .unwrap();
        let method_error = |name: &str| {
            let reply = zbus::Message::error(&call.header(), name)
                .unwrap()
                .build(&"")
                .unwrap();
            Error::Zbus(zbus::Error::from(reply))
        };
        for error in [
            Error::NoResponse,
            Error::Response(ResponseError::Cancelled),
            Error::Portal(PortalError::Cancelled(String::new())),
            Error::Portal(PortalError::WindowDestroyed(String::new())),
            method_error("org.freedesktop.portal.Error.Cancelled"),
            method_error("org.freedesktop.portal.Error.WindowDestroyed"),
        ] {
            assert!(matches!(
                portal_error("test", error),
                CaptureError::Cancelled
            ));
        }
        for error in [
            Error::Response(ResponseError::Other),
            Error::Portal(PortalError::NotAllowed(String::new())),
            method_error("org.freedesktop.portal.Error.NotAllowed"),
            method_error("org.freedesktop.DBus.Error.AccessDenied"),
            Error::Zbus(zbus::Error::FDO(Box::new(zbus::fdo::Error::AccessDenied(
                String::new(),
            )))),
        ] {
            assert!(matches!(
                portal_error("test", error),
                CaptureError::PermissionDenied
            ));
        }
        assert!(matches!(
            portal_error("test", Error::RequiresVersion(4, 1)),
            CaptureError::Backend(_)
        ));
    }

    #[test]
    fn portal_session_closure_precedes_fallback_and_stalls_time_out() {
        use futures_lite::future::{block_on, pending, ready};
        let deadline = Instant::now() + Duration::from_secs(1);
        let failed = ready(Err::<(), _>(CaptureError::Backend("disconnected".into())));
        assert!(matches!(
            block_on(portal_until(deadline, ready(()), failed)),
            Err(CaptureError::Cancelled)
        ));
        assert!(block_on(portal_until(deadline, pending(), ready(Ok(())))).is_ok());
        let short = Instant::now() + Duration::from_millis(5);
        assert!(matches!(
            block_on(portal_until::<()>(short, pending(), pending())),
            Err(CaptureError::Timeout)
        ));
    }

    #[test]
    fn screenshot_desktop_origin_includes_outputs_above_and_to_the_left() {
        let monitors = [
            test_monitor(1, RectI::new(0, 0, 2, 2), 1.0),
            test_monitor(2, RectI::new(-2, -1, 2, 2), 1.0),
        ];
        let mut image = vec![0; 4 * 3 * 4];
        image[24..28].copy_from_slice(&[1, 2, 3, 255]);
        let bounds = screenshot_bounds(&monitors, &monitors[0], 4, 3).unwrap();
        assert_eq!(bounds, RectI::new(2, 1, 2, 2));
        let (_, _, cropped) = crop_rgba_to_monitor(&image, 4, 3, bounds).unwrap();
        assert_eq!(&cropped[..4], &[1, 2, 3, 255]);
        assert_eq!(
            screenshot_bounds(&monitors, &monitors[1], 4, 3),
            Some(RectI::new(0, 0, 2, 2))
        );
        assert!(screenshot_bounds(&monitors, &monitors[0], 2, 2).is_none());
        assert!(screenshot_bounds(&monitors[..1], &monitors[1], 2, 2).is_none());
        assert!(crop_rgba_to_monitor(&image, 4, 3, monitors[1].bounds_phys).is_none());
        assert!(crop_rgba_to_monitor(&image[..32], 4, 3, bounds).is_none());
    }

    #[test]
    fn converts_8bit_formats_with_padded_stride_and_y_invert() {
        // 2x2 image, stride 12 (4 bytes padding per row).
        // Row 0: pixel(0,0)=(B=1,G=2,R=3,A=0), pixel(1,0)=(4,5,6,0)
        // Row 1: pixel(0,1)=(7,8,9,0),         pixel(1,1)=(10,11,12,0)
        let src = vec![
            1, 2, 3, 0, 4, 5, 6, 0, 0xAA, 0xBB, 0xCC, 0xDD, // row 0 + pad
            7, 8, 9, 0, 10, 11, 12, 0, 0xEE, 0xFF, 0x11, 0x22, // row 1 + pad
        ];

        let (w, h, out) = convert_shm_to_bgra8(
            &src,
            2,
            2,
            12,
            wl_shm::Format::Xrgb8888,
            false,
            Transform::Normal,
        )
        .unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&out[0..4], &[1, 2, 3, 0xFF]);
        assert_eq!(&out[12..16], &[10, 11, 12, 0xFF]);

        let (_, _, flipped) = convert_shm_to_bgra8(
            &src,
            2,
            2,
            12,
            wl_shm::Format::Xbgr8888,
            true,
            Transform::Normal,
        )
        .unwrap();
        // Top-left after Y invert is source row 1 col 0, R/B swapped.
        assert_eq!(&flipped[0..4], &[9, 8, 7, 0xFF]);
        // Bottom-right is source row 0 col 1, R/B swapped.
        assert_eq!(&flipped[12..16], &[6, 5, 4, 0xFF]);
    }

    #[test]
    fn converts_10bit_formats_and_90deg_rotation() {
        // Xrgb2101010: R=1023, G=512, B=0 -> [0, 128, 255, 255]
        let px_xrgb: u32 = (1023 << 20) | (512 << 10);
        // Xbgr2101010: B=1023, G=0, R=255 -> [255, 0, 64, 255]
        let px_xbgr: u32 = (1023 << 20) | 255;

        let (_, _, out_r) = convert_shm_to_bgra8(
            &px_xrgb.to_le_bytes(),
            1,
            1,
            4,
            wl_shm::Format::Xrgb2101010,
            false,
            Transform::Normal,
        )
        .unwrap();
        assert_eq!(out_r, vec![0, 128, 255, 255]);

        let (_, _, out_b) = convert_shm_to_bgra8(
            &px_xbgr.to_le_bytes(),
            1,
            1,
            4,
            wl_shm::Format::Xbgr2101010,
            false,
            Transform::Normal,
        )
        .unwrap();
        assert_eq!(out_b, vec![255, 0, 64, 255]);

        // The compositor has already rotated the buffer counter-clockwise.
        let src = vec![10, 20, 30, 0, 40, 50, 60, 0];
        let (w, h, rot) = convert_shm_to_bgra8(
            &src,
            2,
            1,
            8,
            wl_shm::Format::Argb8888,
            false,
            Transform::_90,
        )
        .unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(&rot[0..4], &[10, 20, 30, 255]);
        assert_eq!(&rot[4..8], &[40, 50, 60, 255]);
    }

    #[test]
    fn recovers_upright_opaque_pixels_from_each_wayland_transform() {
        // Original rows ABC / DEF. A flip mirrors left to right before rotation.
        for (transform, width, transformed) in [
            (Transform::Normal, 3, b"ABCDEF"),
            (Transform::_90, 2, b"CFBEAD"),
            (Transform::_180, 3, b"FEDCBA"),
            (Transform::_270, 2, b"DAEBFC"),
            (Transform::Flipped, 3, b"CBAFED"),
            (Transform::Flipped90, 2, b"ADBECF"),
            (Transform::Flipped180, 3, b"DEFABC"),
            (Transform::Flipped270, 2, b"FCEBDA"),
        ] {
            let raw: Vec<u8> = transformed.iter().flat_map(|&b| [b, 1, 2, 0]).collect();
            let (w, h, pixels) = convert_shm_to_bgra8(
                &raw,
                width,
                6 / width,
                width as usize * 4,
                wl_shm::Format::Xrgb8888,
                false,
                transform,
            )
            .unwrap();
            assert_eq!((w, h), (3, 2));
            let expected: Vec<u8> = b"ABCDEF".iter().flat_map(|&b| [b, 1, 2, 255]).collect();
            assert_eq!(pixels, expected, "{transform:?}");
        }
    }

    #[test]
    fn dmabuf_fence_wait_is_bounded() {
        use std::os::unix::net::UnixStream;
        let (reader, _writer) = UnixStream::pair().unwrap();
        assert!(wait_dmabuf(-1, Instant::now()).is_err());
        assert!(
            wait_dmabuf(
                reader.as_raw_fd(),
                Instant::now() + Duration::from_millis(5)
            )
            .is_err()
        );
    }

    #[test]
    fn dma_mapping_requires_in_bounds_storage_and_successful_sync() {
        let slot = ShmSlot::new(4096).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let read = |offset, len| {
            read_dmabuf::<()>(slot.fd.as_raw_fd(), offset, len, deadline, |_| {
                panic!("must not read a memfd as DMA-BUF")
            })
        };
        assert!(read(4096, 4).unwrap_err().contains("exceeds allocation"));
        assert!(read(0, 4).unwrap_err().contains("DMA-BUF sync"));
    }

    #[test]
    fn capture_reader_bounds_a_silent_or_oversized_stream() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let (reader, mut writer) = UnixStream::pair().unwrap();
        writer.write_all(b"1234").unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            read_limited(&reader, 3, deadline).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert_eq!(
            read_limited(&reader, 4, Instant::now() + Duration::from_millis(5))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn crops_vertically_stacked_equal_width_portal_screenshot() {
        // Two 2x2 monitors stacked vertically => 2x4 combined RGBA image.
        let mut img = vec![0u8; 2 * 4 * 4];
        // Bottom monitor starts at row 2: fill first pixel with red.
        let bottom_px = (2 * 2) * 4;
        img[bottom_px..bottom_px + 4].copy_from_slice(&[200, 10, 20, 255]);
        let (w, h, cropped) =
            crop_rgba_to_monitor(&img, 2, 4, iris_core::geometry::RectI::new(0, 2, 2, 2)).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&cropped[0..4], &[200, 10, 20, 255]);

        // Exact-size image does not crop.
        assert!(
            crop_rgba_to_monitor(&img, 2, 4, iris_core::geometry::RectI::new(0, 0, 2, 4)).is_none()
        );
    }

    #[test]
    fn hdr_output_alone_does_not_make_a_capture_pq_or_linear() {
        let mut monitor = test_monitor(2, RectI::new(0, 0, 1, 1), 1.0);
        monitor.hdr = Some(iris_core::frame::HdrDisplayInfo {
            max_nits: 456.0,
            max_full_frame_nits: 456.0,
            min_nits: 0.005,
            sdr_white_nits: 140.0,
            unit_nits: 80.0,
            capture_encoding: HdrCaptureEncoding::Unspecified,
        });
        assert_ne!(
            requested_encoding(&monitor),
            Some(HdrCaptureEncoding::PqBt2020)
        );
        assert_ne!(
            requested_encoding(&monitor),
            Some(HdrCaptureEncoding::LinearSrgb)
        );
        let frame = bgra_frame(vec![1, 2, 3, 255], 1, 1, &monitor);
        assert_eq!(frame.format, FrameFormat::Bgra8Srgb);
        assert_eq!(frame.color_state, ColorState::SDR);
        assert_eq!(frame.monitor.hdr, monitor.hdr);
    }

    #[test]
    fn plasma_keeps_cpu_and_gpu_on_screencast_for_hdr_outputs() {
        for (shared, hdr_output) in [(true, true), (true, false), (false, true)] {
            assert_eq!(
                kwin_route(true, shared, hdr_output),
                KwinCapture::AfterScreenCast
            );
            assert_eq!(kwin_route(false, shared, hdr_output), KwinCapture::Disabled);
        }
        assert_eq!(kwin_route(true, false, false), KwinCapture::BeforePortal);
        assert_eq!(kwin_route(false, false, false), KwinCapture::Disabled);
    }

    #[test]
    fn normalizes_kwin_qimage_in_place() {
        // BGRA with padded stride 16 for a 2-pixel row.
        let mut raw = vec![0u8; 32];
        raw[0..8].copy_from_slice(&[10, 20, 30, 0, 40, 50, 60, 1]);
        raw[16..24].copy_from_slice(&[70, 80, 90, 2, 100, 110, 120, 3]);
        let out = qimage_to_bgra8(raw, 2, 2, 16, 4).unwrap();
        assert_eq!(
            out,
            vec![
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255
            ]
        );

        // RGBA is swapped in place without changing compact rows.
        let rgba = vec![30, 20, 10, 0, 60, 50, 40, 1];
        for format in [16, 17, 18] {
            let out = qimage_to_bgra8(rgba.clone(), 2, 1, 8, format).unwrap();
            assert_eq!(out, vec![10, 20, 30, 255, 40, 50, 60, 255]);
        }

        assert!(qimage_to_bgra8(vec![0u8; 7], 2, 1, 8, 4).is_err());
        assert!(qimage_to_bgra8(vec![0u8; 8], 2, 1, 8, 99).is_err());
    }

    #[test]
    fn run_command_bounded_kills_timed_out_child() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 5"]);
        let err = run_command_bounded(&mut cmd, Duration::from_millis(80), 1024).unwrap_err();
        assert!(err.contains("timed out"), "unexpected error: {err}");
    }
}
