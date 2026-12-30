//! Windows Graphics Capture service: adapter-bound D3D11 devices, FP16 scRGB
//! capture with SDR fallback, tight staging readback and strict lifecycle.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::display::luid_to_u64;
use iris_core::color::ColorState;
use iris_core::frame::{CapturedFrame, FrameFormat, MonitorInfo, SharedTexture};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS, D3D11_FENCE_FLAG_NONE,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_RESOURCE_MISC_SHARED,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11Device5,
    ID3D11DeviceContext, ID3D11DeviceContext4, ID3D11Fence, ID3D11Resource, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIAdapter1,
    IDXGIDevice, IDXGIDevice3, IDXGIFactory1, IDXGIFactory6, IDXGIResource1,
};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::{Interface, PCWSTR, factory};

/// Idle poll interval. The worker keeps the frame pool drained between
/// requests; WGC only queues a frame while a pool buffer is free, so a tick
/// that never closes frames would freeze every later capture on old pixels.
const TICK: Duration = Duration::from_millis(16);

static WGC_SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Whether Windows Graphics Capture is supported on this system. Probed once
/// per process: `IsSupported` can block on later threads once a session has
/// been torn down.
pub fn wgc_supported() -> bool {
    *WGC_SUPPORTED.get_or_init(|| GraphicsCaptureSession::IsSupported().unwrap_or(false))
}

pub use iris_platform::CaptureError;

pub struct CaptureRequest {
    pub monitor: MonitorInfo,
    /// Copy into a shared NT-handle texture instead of reading back to CPU.
    pub shared: bool,
    pub reply: SyncSender<Result<CapturedFrame, CaptureError>>,
}

enum Job {
    Capture(Box<CaptureRequest>),
    /// Close the retained frame so the next capture cannot reuse it.
    Discard,
    /// Close the WGC session and frame pool, keeping the D3D11 device warm.
    /// One-shot/probe paths only; the resident keeps the session alive for its
    /// park window and sends `Release` at expiry.
    EndCapture,
    /// Release the session, devices and driver allocations (park expiry/quit).
    Release,
}

pub struct CaptureHandle {
    tx: Option<Sender<Job>>,
    join: Option<JoinHandle<()>>,
}

impl CaptureHandle {
    pub fn start() -> Result<Self, CaptureError> {
        let (tx, rx) = mpsc::channel::<Job>();
        let join = std::thread::Builder::new()
            .name("iris-capture".into())
            .spawn(move || worker(rx))
            .map_err(|e| CaptureError::Backend(format!("spawn capture thread: {e}")))?;
        Ok(Self {
            tx: Some(tx),
            join: Some(join),
        })
    }

    pub fn capture(&self, monitor: &MonitorInfo) -> Result<CapturedFrame, CaptureError> {
        self.capture_with(monitor, false)
    }

    pub fn capture_with(
        &self,
        monitor: &MonitorInfo,
        shared: bool,
    ) -> Result<CapturedFrame, CaptureError> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .as_ref()
            .ok_or(CaptureError::Unsupported)?
            .send(Job::Capture(Box::new(CaptureRequest {
                monitor: monitor.clone(),
                shared,
                reply,
            })))
            .map_err(|_| CaptureError::Unsupported)?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| CaptureError::Timeout)?
    }

    /// Drop the frame retained for the next capture. Call this when the screen
    /// changed for a reason the capture pool never saw — e.g. the overlay window
    /// was just hidden — so the next screenshot waits for a post-change frame.
    pub fn discard(&self) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(Job::Discard);
        }
    }

    /// Drop the WGC session and its FP16 frame pool. The D3D11 device stays
    /// warm for the next capture; only [`Self::release_idle`] drops it. The
    /// resident keeps the session alive through the park window (fast repeat
    /// shots) and closes it with [`Self::release_idle`] at expiry; this is for
    /// one-shot and probe paths.
    pub fn end_capture(&self) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(Job::EndCapture);
        }
    }

    /// Drop the WGC session, devices and driver allocations. Call this when the
    /// parked overlay expires, or on quit.
    pub fn release_idle(&self) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(Job::Release);
        }
    }
}

impl iris_platform::Capture for CaptureHandle {
    fn monitors(&self) -> Vec<MonitorInfo> {
        crate::display::enumerate_monitors()
    }

    fn monitor_at_pointer(&self) -> Option<MonitorInfo> {
        crate::display::monitor_at_cursor()
    }

    fn capture(&self, monitor: &MonitorInfo, shared: bool) -> Result<CapturedFrame, CaptureError> {
        self.capture_with(monitor, shared)
    }

    fn discard(&self) {
        CaptureHandle::discard(self);
    }

    fn end_capture(&self) {
        CaptureHandle::end_capture(self);
    }

    fn release_idle(&self) {
        CaptureHandle::release_idle(self);
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(join) = self.join.take() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
            while !join.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            if join.is_finished() {
                let _ = join.join();
            }
        }
    }
}

struct AdapterCtx {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
    context4: ID3D11DeviceContext4,
    fence: ID3D11Fence,
    /// Auto-reset event reused by every shared-texture wait.
    fence_event: HANDLE,
    fence_value: u64,
}

impl AdapterCtx {
    /// Flush pending work and hand driver-side allocations back before the
    /// device is dropped (park expiry/quit only; the device stays warm for a
    /// rapid repeat).
    fn retire(&self) {
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            if let Ok(dxgi) = self.device.cast::<IDXGIDevice3>() {
                dxgi.Trim();
            }
        }
    }
}

impl Drop for AdapterCtx {
    fn drop(&mut self) {
        if !self.fence_event.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.fence_event);
            }
        }
    }
}

struct LiveSession {
    hmon: isize,
    /// Size reported by WGC; the capture textures use this, not the monitor rect.
    size: (i32, i32),
    /// Monitor rect the session was created for; a change means recreate.
    bounds: (i32, i32),
    /// HDR capture selection at creation; Windows HDR toggles need a new pool.
    want_hdr: bool,
    format: FrameFormat,
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// A fresh WGC stream can hand out an initial uncomposited/blank frame.
    /// The first screenshot consumes one throwaway frame before reading pixels.
    primed: bool,
}

fn wants_hdr(monitor: &MonitorInfo) -> bool {
    monitor.hdr.is_some() && std::env::var_os("IRISPICK_FORCE_SDR").is_none()
}

impl Drop for LiveSession {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn worker(rx: Receiver<Job>) {
    log::debug!("capture worker started");
    unsafe {
        if let Err(e) = RoInitialize(RO_INIT_MULTITHREADED) {
            log::warn!("RoInitialize(MTA) failed: {e}");
        }
    }
    log::debug!("RoInitialize done");

    let supported = wgc_supported();
    log::debug!("WGC supported={supported}");

    let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory6>() }
        .ok()
        .and_then(|f| f.cast::<IDXGIFactory1>().ok());
    log::debug!("capture factory ready={}", factory.is_some());
    let mut devices: HashMap<u64, AdapterCtx> = HashMap::new();
    let mut live: Option<LiveSession> = None;
    // While a shot's session is alive the newest frame stays open: a WGC pool
    // only queues a frame while one of its buffers is free, so frames that are
    // never closed pin the pool to the moment of the last drain. Retaining
    // exactly one keeps a free buffer and hands every request a recent frame.
    // `EndCapture` closes the session after the shot, so nothing is retained
    // between screenshots.
    let mut newest: Option<Direct3D11CaptureFrame> = None;

    loop {
        // With no live session there is nothing to drain: block instead of
        // waking every 16 ms. A parked app then costs zero capture-thread CPU.
        let job = if live.is_some() {
            match rx.recv_timeout(TICK) {
                Ok(job) => Some(job),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(job) => Some(job),
                Err(_) => break,
            }
        };
        if let Some(live) = live.as_ref() {
            keep_newest(&live.pool, &mut newest);
        }
        match job {
            Some(Job::Discard) => {
                // The queue may still hold frames from before the discard
                // (e.g. the overlay window still visible); drop them all so the
                // next capture can only use a frame produced after it.
                close_frame(&mut newest);
                if let Some(live) = live.as_ref() {
                    while let Ok(frame) = live.pool.TryGetNextFrame() {
                        let _ = frame.Close();
                    }
                }
            }
            Some(Job::EndCapture) => {
                // Close the stream on request. The resident never sends this
                // per shot anymore: a live WGC session captures the desktop at
                // refresh rate, the accepted cost of a fast repeat inside the
                // park window; `Release` at expiry drops everything.
                close_frame(&mut newest);
                live = None;
            }
            Some(Job::Release) => {
                close_frame(&mut newest);
                live = None;
                release_devices(&mut devices);
            }
            Some(Job::Capture(request)) => {
                let result = if supported {
                    capture(
                        &mut devices,
                        factory.as_ref(),
                        &request.monitor,
                        &mut live,
                        &mut newest,
                        request.shared,
                    )
                } else {
                    Err(CaptureError::Unsupported)
                };
                let _ = request.reply.send(result);
            }
            None => {}
        }
    }

    close_frame(&mut newest);
    drop(live);
    release_devices(&mut devices);
    unsafe { RoUninitialize() };
}

/// Drop devices after returning their driver-side allocations.
fn release_devices(devices: &mut HashMap<u64, AdapterCtx>) {
    for (_, ctx) in devices.drain() {
        ctx.retire();
    }
}

fn close_frame(newest: &mut Option<Direct3D11CaptureFrame>) {
    if let Some(frame) = newest.take() {
        let _ = frame.Close();
    }
}

/// Drain the pool, keeping only the newest frame open for this capture.
fn keep_newest(pool: &Direct3D11CaptureFramePool, newest: &mut Option<Direct3D11CaptureFrame>) {
    while let Ok(frame) = pool.TryGetNextFrame() {
        if let Some(old) = newest.replace(frame) {
            let _ = old.Close();
        }
    }
}

fn capture(
    devices: &mut HashMap<u64, AdapterCtx>,
    factory: Option<&IDXGIFactory1>,
    monitor: &MonitorInfo,
    live: &mut Option<LiveSession>,
    newest: &mut Option<Direct3D11CaptureFrame>,
    shared: bool,
) -> Result<CapturedFrame, CaptureError> {
    let luid = monitor.adapter_luid;
    let dev = match devices.entry(luid) {
        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::hash_map::Entry::Vacant(entry) => {
            let adapter = find_adapter(factory, luid)?;
            let t = std::time::Instant::now();
            log::debug!("creating D3D11 device");
            let ctx = create_device(&adapter)?;
            log::info!("device created in {} ms", t.elapsed().as_millis());
            entry.insert(ctx)
        }
    };

    let hmon = HMONITOR(monitor.native_handle as *mut core::ffi::c_void);
    let bounds = (monitor.bounds_phys.w.max(1), monitor.bounds_phys.h.max(1));
    let want_hdr = wants_hdr(monitor);
    let recreate = match live.as_ref() {
        Some(current) => {
            current.hmon != hmon.0 as isize
                || current.bounds != bounds
                || current.want_hdr != want_hdr
        }
        None => true,
    };
    if recreate {
        *live = None;
        close_frame(newest);
        *live = Some(create_session(dev, monitor, hmon)?);
    }
    prime_session(live);

    for attempt in 0..2 {
        let (format, pool, size) = {
            let current = live.as_ref().expect("live session");
            (current.format, current.pool.clone(), current.size)
        };
        let width = size.0.max(1) as u32;
        let height = size.1.max(1) as u32;
        let frame = match newest.take() {
            Some(frame) => frame,
            None => match next_frame(&pool, Duration::from_millis(500)) {
                Ok(frame) => frame,
                Err(CaptureError::Timeout) if attempt == 0 => {
                    log::warn!("capture timeout, recreating session");
                    *live = None;
                    close_frame(newest);
                    *live = Some(create_session(dev, monitor, hmon)?);
                    prime_session(live);
                    continue;
                }
                Err(err) => return Err(err),
            },
        };
        let color_state = match (format, monitor.hdr) {
            (FrameFormat::Rgba16FloatScRgb, Some(hdr)) => hdr.color_state(),
            _ => ColorState::SDR,
        };
        let mut shared_texture = None;
        let bytes = if shared {
            let t = std::time::Instant::now();
            let texture = frame_texture(&frame)?;
            shared_texture = Some(share_texture(dev, &texture, width, height, format)?);
            log::info!("shared copy in {} ms", t.elapsed().as_millis());
            Arc::<[u8]>::from(Vec::new().into_boxed_slice())
        } else {
            let t = std::time::Instant::now();
            let bytes = read_frame(dev, &frame, width, height, format)?;
            log::info!("readback in {} ms", t.elapsed().as_millis());
            bytes
        };
        let _ = frame.Close();
        return Ok(CapturedFrame {
            width,
            height,
            stride: width as usize * format.bytes_per_pixel(),
            format,
            bytes,
            shared: shared_texture,
            monitor: monitor.clone(),
            color_state,
        });
    }
    Err(CaptureError::Timeout)
}

fn create_session(
    dev: &AdapterCtx,
    monitor: &MonitorInfo,
    hmon: HMONITOR,
) -> Result<LiveSession, CaptureError> {
    let started = std::time::Instant::now();
    let interop: IGraphicsCaptureItemInterop =
        factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| CaptureError::Backend(format!("capture item factory: {e}")))?;
    let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(hmon) }
        .map_err(|e| CaptureError::Backend(format!("CreateForMonitor: {e}")))?;
    let size = item
        .Size()
        .map_err(|e| CaptureError::Backend(format!("item.Size: {e}")))?;
    if size.Width <= 0 || size.Height <= 0 {
        return Err(CaptureError::NoMonitor);
    }
    let bounds = (monitor.bounds_phys.w.max(1), monitor.bounds_phys.h.max(1));
    if (size.Width, size.Height) != bounds {
        // Rotated or scaled hosts can report a different WGC size; capture with
        // the item size instead of guessing with the monitor rect.
        log::debug!(
            "WGC size {}x{} differs from monitor rect {}x{}",
            size.Width,
            size.Height,
            bounds.0,
            bounds.1
        );
    }

    let want_hdr = wants_hdr(monitor);
    let (pool, format) = create_pool(dev, want_hdr, size)?;

    let session = pool
        .CreateCaptureSession(&item)
        .map_err(|e| CaptureError::Backend(format!("CreateCaptureSession: {e}")))?;
    if let Err(e) = session.SetIsCursorCaptureEnabled(false) {
        log::debug!("SetIsCursorCaptureEnabled: {e}");
    }
    if let Err(e) = session.SetIsBorderRequired(false) {
        log::debug!("SetIsBorderRequired: {e}");
    }
    session
        .StartCapture()
        .map_err(|e| CaptureError::Backend(format!("StartCapture: {e}")))?;
    log::debug!(
        "WGC session ready in {} ms ({}x{}, hdr={})",
        started.elapsed().as_millis(),
        size.Width,
        size.Height,
        format.is_hdr()
    );

    Ok(LiveSession {
        hmon: hmon.0 as isize,
        size: (size.Width, size.Height),
        bounds,
        want_hdr,
        format,
        _item: item,
        pool,
        session,
        primed: false,
    })
}

/// Return the newest queued frame; wait briefly for the first one.
fn next_frame(
    pool: &Direct3D11CaptureFramePool,
    timeout: Duration,
) -> Result<Direct3D11CaptureFrame, CaptureError> {
    let started = std::time::Instant::now();
    let mut newest: Option<Direct3D11CaptureFrame> = None;
    loop {
        match pool.TryGetNextFrame() {
            Ok(frame) => {
                if let Some(old) = newest.replace(frame) {
                    let _ = old.Close();
                }
            }
            Err(_) => {
                if let Some(frame) = newest {
                    return Ok(frame);
                }
                if started.elapsed() >= timeout {
                    return Err(CaptureError::Timeout);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}
/// Consume one frame from a freshly started WGC stream. Windows can deliver an
/// initial blank/uncomposited frame; using it for the first screenshot makes
/// the overlay black until the next shot reuses the warm session.
fn prime_session(live: &mut Option<LiveSession>) {
    let Some(session) = live.as_mut() else {
        return;
    };
    if session.primed {
        return;
    }
    session.primed = true;
    match next_frame(&session.pool.clone(), Duration::from_millis(500)) {
        Ok(frame) => {
            let _ = frame.Close();
        }
        Err(err) => log::debug!("capture priming frame: {err}"),
    }
}

fn find_adapter(factory: Option<&IDXGIFactory1>, luid: u64) -> Result<IDXGIAdapter1, CaptureError> {
    let factory = factory.ok_or(CaptureError::Backend("no DXGI factory".into()))?;
    let mut i = 0u32;
    loop {
        let adapter = match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) => a,
            Err(_) => break,
        };
        if luid == 0 {
            return Ok(adapter);
        }
        let desc = unsafe { adapter.GetDesc1() }
            .map_err(|e| CaptureError::Backend(format!("GetDesc1: {e}")))?;
        if luid_to_u64(desc.AdapterLuid) == luid {
            return Ok(adapter);
        }
        i += 1;
    }
    Err(CaptureError::NoMonitor)
}

fn create_device(adapter: &IDXGIAdapter1) -> Result<AdapterCtx, CaptureError> {
    let adapter: windows::Win32::Graphics::Dxgi::IDXGIAdapter = adapter
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast IDXGIAdapter: {e}")))?;

    let mut device = None;
    let mut context = None;
    let mut feature_level = D3D_FEATURE_LEVEL_11_0;
    let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    unsafe {
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT
                | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut feature_level),
            Some(&mut context),
        )
        .map_err(|e| CaptureError::Backend(format!("D3D11CreateDevice: {e}")))?;
    }

    let device = device.ok_or_else(|| CaptureError::Backend("no D3D11 device".into()))?;
    let context = context.ok_or_else(|| CaptureError::Backend("no D3D11 context".into()))?;
    let dxgi_device: IDXGIDevice = device
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast IDXGIDevice: {e}")))?;
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
        .map_err(|e| CaptureError::Backend(format!("CreateDirect3D11DeviceFromDXGIDevice: {e}")))?;
    let winrt: IDirect3DDevice = inspectable
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast IDirect3DDevice: {e}")))?;
    let context4: ID3D11DeviceContext4 = context
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast ID3D11DeviceContext4: {e}")))?;
    let device5: ID3D11Device5 = device
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast ID3D11Device5: {e}")))?;
    let mut fence: Option<ID3D11Fence> = None;
    unsafe { device5.CreateFence::<ID3D11Fence>(0, D3D11_FENCE_FLAG_NONE, &mut fence) }
        .map_err(|e| CaptureError::Backend(format!("CreateFence: {e}")))?;
    let fence = fence.ok_or_else(|| CaptureError::Backend("no fence".into()))?;
    let fence_event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
        .map_err(|e| CaptureError::Backend(format!("CreateEventW: {e}")))?;

    log::info!(
        "created D3D11 device on adapter luid 0x{:x}, feature level 0x{:x}",
        luid_to_u64(adapter_owner_luid(&device)),
        feature_level.0
    );
    Ok(AdapterCtx {
        device,
        context,
        winrt,
        context4,
        fence,
        fence_event,
        fence_value: 0,
    })
}

fn adapter_owner_luid(device: &ID3D11Device) -> windows::Win32::Foundation::LUID {
    match unsafe { device.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()) } {
        Ok(adapter) => unsafe { adapter.GetDesc() }
            .map(|d| d.AdapterLuid)
            .unwrap_or_default(),
        Err(_) => windows::Win32::Foundation::LUID::default(),
    }
}

fn create_pool(
    dev: &AdapterCtx,
    want_hdr: bool,
    size: SizeInt32,
) -> Result<(Direct3D11CaptureFramePool, FrameFormat), CaptureError> {
    if want_hdr {
        match Direct3D11CaptureFramePool::CreateFreeThreaded(
            &dev.winrt,
            DirectXPixelFormat::R16G16B16A16Float,
            2,
            size,
        ) {
            Ok(pool) => return Ok((pool, FrameFormat::Rgba16FloatScRgb)),
            Err(e) => log::warn!("HDR capture unavailable; falling back to SDR: {e}"),
        }
    }
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &dev.winrt,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        size,
    )
    .map_err(|e| CaptureError::Backend(format!("CreateFreeThreaded(SDR): {e}")))?;
    Ok((pool, FrameFormat::Bgra8Srgb))
}

fn frame_texture(frame: &Direct3D11CaptureFrame) -> Result<ID3D11Texture2D, CaptureError> {
    let surface = frame
        .Surface()
        .map_err(|e| CaptureError::Backend(format!("frame.Surface: {e}")))?;
    let access: IDirect3DDxgiInterfaceAccess = surface
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast dxgi access: {e}")))?;
    unsafe { access.GetInterface() }
        .map_err(|e| CaptureError::Backend(format!("GetInterface<ID3D11Texture2D>: {e}")))
}

fn read_frame(
    dev: &AdapterCtx,
    frame: &Direct3D11CaptureFrame,
    width: u32,
    height: u32,
    format: FrameFormat,
) -> Result<Arc<[u8]>, CaptureError> {
    let texture = frame_texture(frame)?;
    read_texture(dev, &texture, width, height, format)
}

fn read_texture(
    dev: &AdapterCtx,
    texture: &ID3D11Texture2D,
    width: u32,
    height: u32,
    format: FrameFormat,
) -> Result<Arc<[u8]>, CaptureError> {
    let dxgi_format = if format.is_hdr() {
        DXGI_FORMAT_R16G16B16A16_FLOAT
    } else {
        DXGI_FORMAT_B8G8R8A8_UNORM
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: dxgi_format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };

    let mut staging = None;
    unsafe { dev.device.CreateTexture2D(&desc, None, Some(&mut staging)) }
        .map_err(|e| CaptureError::Backend(format!("CreateTexture2D(staging): {e}")))?;
    let staging = staging.ok_or_else(|| CaptureError::Backend("no staging texture".into()))?;

    let dst: ID3D11Resource = staging
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast staging resource: {e}")))?;
    let src: ID3D11Resource = texture
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast frame resource: {e}")))?;

    unsafe { dev.context.CopyResource(&dst, &src) };

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        dev.context
            .Map(&dst, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
    }
    .map_err(|e| CaptureError::Backend(format!("Map: {e}")))?;

    // `Arc::from(Box<[u8]>)` (or from a Vec) copies the full buffer into a
    // fresh allocation — measured 5-6 ms per 9 MB frame, ~22 ms at 4K SDR.
    // Allocate the final Arc uninitialised and copy the mapped rows straight
    // into it, so the pixels move exactly once.
    let bpp = format.bytes_per_pixel();
    let row = width as usize * bpp;
    let len = row * height as usize;
    let mut out: Arc<[std::mem::MaybeUninit<u8>]> = Arc::new_uninit_slice(len);
    let buf = Arc::get_mut(&mut out).expect("freshly built arc is unique");
    let dst_ptr = buf.as_mut_ptr().cast::<u8>();
    let pitch = mapped.RowPitch as usize;
    if pitch == row {
        unsafe { std::ptr::copy_nonoverlapping(mapped.pData.cast::<u8>(), dst_ptr, len) };
    } else {
        for y in 0..height as usize {
            unsafe {
                let src_row = (mapped.pData as *const u8).add(y * pitch);
                std::ptr::copy_nonoverlapping(src_row, dst_ptr.add(y * row), row);
            }
        }
    }

    unsafe { dev.context.Unmap(&dst, 0) };
    // SAFETY: every byte of `out` was just written by the copies above and
    // `u8` has the same layout as `MaybeUninit<u8>`, so the arc can be
    // reinterpreted as initialised without moving or copying the buffer.
    Ok(unsafe { Arc::from_raw(Arc::into_raw(out) as *const [u8]) })
}

/// Copy into a shared NT-handle texture and wait for the GPU copy to finish.
///
/// The shared texture carries the frame's own format: FP16 scRGB for HDR,
/// `B8G8R8A8_UNORM_SRGB` for SDR (a same-family cast of the UNORM capture
/// texture; bytes are identical). The sRGB-suffixed format lets consumers
/// open the handle and sample it as if it were an ordinary sRGB source.
fn share_texture(
    dev: &mut AdapterCtx,
    texture: &ID3D11Texture2D,
    width: u32,
    height: u32,
    format: FrameFormat,
) -> Result<SharedTexture, CaptureError> {
    let dxgi_format = if format.is_hdr() {
        DXGI_FORMAT_R16G16B16A16_FLOAT
    } else {
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: dxgi_format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32,
    };
    let mut shared = None;
    unsafe { dev.device.CreateTexture2D(&desc, None, Some(&mut shared)) }
        .map_err(|e| CaptureError::Backend(format!("CreateTexture2D(shared): {e}")))?;
    let shared = shared.ok_or_else(|| CaptureError::Backend("no shared texture".into()))?;
    let dst: ID3D11Resource = shared
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast shared: {e}")))?;
    let src: ID3D11Resource = texture
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast source: {e}")))?;
    unsafe { dev.context.CopyResource(&dst, &src) };

    dev.fence_value += 1;
    let value = dev.fence_value;
    unsafe { dev.context4.Signal(&dev.fence, value) }
        .map_err(|e| CaptureError::Backend(format!("Signal: {e}")))?;
    unsafe { dev.fence.SetEventOnCompletion(value, dev.fence_event) }
        .map_err(|e| CaptureError::Backend(format!("SetEventOnCompletion: {e}")))?;
    unsafe { WaitForSingleObject(dev.fence_event, INFINITE) };

    let resource: IDXGIResource1 = shared
        .cast()
        .map_err(|e| CaptureError::Backend(format!("cast IDXGIResource1: {e}")))?;
    let handle = unsafe {
        resource.CreateSharedHandle(
            None,
            DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
            windows::core::PCWSTR::null(),
        )
    }
    .map_err(|e| CaptureError::Backend(format!("CreateSharedHandle: {e}")))?;
    Ok(unsafe { SharedTexture::from_raw(handle.0 as isize, close_shared_handle, format) })
}

unsafe fn close_shared_handle(raw: isize) {
    let _ = unsafe { CloseHandle(HANDLE(raw as *mut core::ffi::c_void)) };
}
