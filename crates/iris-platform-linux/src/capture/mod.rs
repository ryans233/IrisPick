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

use std::os::fd::{AsFd, AsRawFd};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use iris_core::frame::{CapturedFrame, HdrCaptureEncoding, MonitorInfo};
use iris_platform::{Capture, CaptureError};

#[cfg(feature = "wgpu-backend")]
use crate::gpu::DmabufAllocator;

mod buffers;
mod kwin;
mod portal;
mod wayland_direct;

pub(crate) use buffers::read_dmabuf;
#[cfg(feature = "wgpu-backend")]
pub(crate) use buffers::validate_dmabuf;
use kwin::try_capture_kwin_screenshot2;
use portal::{capture_portal, portal_error};
use wayland_direct::{ExtConn, WlrConn, capture_ext_image_copy, capture_wlr_screencopy};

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

#[cfg(test)]
mod tests;
