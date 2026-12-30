//! ScreenCaptureKit capture for macOS.
//!
//! macOS 26 ships the one-shot `SCScreenshotManager` API plus HDR screenshot
//! presets, so no persistent `SCStream` is needed: each request asks for one
//! `CMSampleBuffer` and either copies it to the CPU or hands its IOSurface to
//! the Metal importer.

use block2::RcBlock;
use iris_core::color::ColorState;
use iris_core::frame::{CapturedFrame, FrameFormat, MonitorInfo, SharedTexture};
use iris_platform::CaptureError;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::CFRetained;
#[allow(deprecated)]
use objc2_core_graphics::CGDisplayCreateImage;
use objc2_core_graphics::{
    CGColorSpace, CGDataProvider, CGDisplayBounds, CGImage, CGPreflightScreenCaptureAccess,
    CGRequestScreenCaptureAccess, kCGColorSpaceExtendedLinearSRGB,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVImageBufferGetColorSpace, CVPixelBuffer, CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA, kCVPixelFormatType_64RGBAHalf,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCCaptureDynamicRange, SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent,
    SCStreamConfiguration, SCStreamConfigurationPreset, SCStreamErrorCode, SCWindow,
};
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct CaptureRequest {
    pub monitor: MonitorInfo,
    pub shared: bool,
    pub reply: SyncSender<Result<CapturedFrame, CaptureError>>,
}

enum Job {
    Capture(Box<CaptureRequest>),
    /// Enumerate `SCShareableContent` in the background so the first HDR shot
    /// does not pay the one-time listing cost.
    PrefetchContent,
    Discard,
    EndCapture,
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
            .name("iris-capture-mac".into())
            .spawn(move || worker(rx))
            .map_err(|e| CaptureError::Backend(format!("spawn capture thread: {e}")))?;
        Ok(Self {
            tx: Some(tx),
            join: Some(join),
        })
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
        rx.recv_timeout(CAPTURE_TIMEOUT)
            .map_err(|_| CaptureError::Timeout)?
    }

    fn send(&self, job: Job) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(job);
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

    fn warm_up(&self) {
        self.send(Job::PrefetchContent);
    }

    fn discard(&self) {
        self.send(Job::Discard);
    }

    fn end_capture(&self) {
        self.send(Job::EndCapture);
    }

    fn release_idle(&self) {
        self.send(Job::Release);
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn worker(rx: Receiver<Job>) {
    let mut content: Option<Retained<SCShareableContent>> = None;
    for job in rx {
        match job {
            Job::Capture(request) => {
                let result = capture_once(&request.monitor, request.shared, &mut content);
                let _ = request.reply.send(result);
            }
            // SCScreenshotManager keeps no session between shots, and the
            // SCShareableContent listing is kept for the process lifetime.
            Job::PrefetchContent => {
                if content.is_none() && CGPreflightScreenCaptureAccess() {
                    let started = Instant::now();
                    match shareable_content() {
                        Ok(listing) => {
                            content = Some(listing);
                            log::info!(
                                "SCShareableContent prefetched in {} ms",
                                started.elapsed().as_millis()
                            );
                        }
                        Err(error) => log::debug!("content prefetch: {error:?}"),
                    }
                }
            }
            Job::Discard | Job::EndCapture | Job::Release => {}
        }
    }
}

/// Fast SDR path: a synchronous CGImage snapshot.
/// `CGDisplayCreateImageForRect` is deprecated but still resolves at runtime
/// and costs ~30 ms on a 3024x1964 XDR display after the first call.
#[allow(deprecated)]
fn capture_cg(monitor: &MonitorInfo) -> Result<CapturedFrame, CaptureError> {
    let display_id = monitor.native_handle as u32;
    let rect = CGDisplayBounds(display_id);
    log::info!(
        "cg capture display={display_id} rect=({:.1},{:.1},{:.1},{:.1}) preflight={}",
        rect.origin.x,
        rect.origin.y,
        rect.size.width,
        rect.size.height,
        CGPreflightScreenCaptureAccess()
    );
    // CGDisplayCreateImageForRect expects display-local coordinates; passing
    // CGDisplayBounds (global, negative origin on a secondary display) returns
    // nil. We always capture the whole display, so use the whole-display API.
    let image = CGDisplayCreateImage(display_id)
        .ok_or_else(|| CaptureError::Backend("CGDisplayCreateImage returned nil".into()))?;
    // No `CGImageCreateCopyWithColorSpace` step: it only re-tags the image
    // (no pixel conversion, the data provider is shared), and the frame below
    // consumes raw bytes either way, so the extra image copy bought nothing.
    let width = CGImage::width(Some(&image));
    let height = CGImage::height(Some(&image));
    let bpp = CGImage::bits_per_pixel(Some(&image));
    let pitch = CGImage::bytes_per_row(Some(&image));
    if width == 0 || height == 0 || bpp != 32 {
        return Err(CaptureError::Backend(format!(
            "unexpected CGImage {width}x{height} bpp={bpp}"
        )));
    }
    let provider = CGImage::data_provider(Some(&image))
        .ok_or_else(|| CaptureError::Backend("CGImage has no data provider".into()))?;
    // CGDataProviderCopyData is the only public accessor for image bytes.
    // Providers backed by an existing CFData (including CGDisplayCreateImage
    // on this host) hand it back without copying; otherwise this is one
    // full-frame copy, and the compaction below copies rows only if pitch
    // differs from the tight row width.
    let data = CGDataProvider::data(Some(&provider))
        .ok_or_else(|| CaptureError::Backend("CGDataProvider::data failed".into()))?;
    let src = data.byte_ptr();
    let len = data.length() as usize;
    let row = width * 4;
    if src.is_null() || len < pitch * height {
        return Err(CaptureError::Backend("CGImage data is short".into()));
    }
    // Build the final Arc uninitialised and copy the provider rows straight
    // into it: `Arc::from(Box<[u8]>)` would add another full-frame copy after
    // the provider bytes are available.
    let len = row * height;
    let mut out: Arc<[std::mem::MaybeUninit<u8>]> = Arc::new_uninit_slice(len);
    let dst = Arc::get_mut(&mut out)
        .expect("freshly built arc is unique")
        .as_mut_ptr()
        .cast::<u8>();
    unsafe {
        if pitch == row {
            std::ptr::copy_nonoverlapping(src, dst, len);
        } else {
            for y in 0..height {
                std::ptr::copy_nonoverlapping(src.add(y * pitch), dst.add(y * row), row);
            }
        }
    }
    Ok(CapturedFrame {
        width: width as u32,
        height: height as u32,
        stride: row,
        format: FrameFormat::Bgra8Srgb,
        // SAFETY: every byte was written above; `u8` and `MaybeUninit<u8>`
        // share layout, so the arc reinterprets without copying.
        bytes: unsafe { Arc::from_raw(Arc::into_raw(out) as *const [u8]) },
        shared: None,
        monitor: monitor.clone(),
        color_state: ColorState::SDR,
    })
}

fn capture_once(
    monitor: &MonitorInfo,
    shared: bool,
    cached: &mut Option<Retained<SCShareableContent>>,
) -> Result<CapturedFrame, CaptureError> {
    if !CGPreflightScreenCaptureAccess() {
        // This call shows the system prompt. The user retries after granting.
        let _ = CGRequestScreenCaptureAccess();
        return Err(CaptureError::PermissionDenied);
    }

    let force_sdr = std::env::var_os("IRISPICK_FORCE_SDR").is_some();
    // HDR is the default on an HDR display, matching the Windows backend. The
    // CoreGraphics path is an explicit speed mode (SDR only).
    let hdr_mode = monitor.hdr.is_some() && !force_sdr;
    if !hdr_mode {
        log::debug!("capture: CoreGraphics fast SDR path");
        return objc2::rc::autoreleasepool(|_| capture_cg(monitor));
    }
    log::debug!("capture: ScreenCaptureKit HDR path");

    let display_id = monitor.native_handle as u32;
    let mut display = cached
        .as_ref()
        .and_then(|content| find_display(content, display_id));
    if display.is_none() {
        *cached = Some(shareable_content()?);
        display = cached
            .as_ref()
            .and_then(|content| find_display(content, display_id));
    }
    let display = display.ok_or(CaptureError::NoMonitor)?;

    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::<SCWindow>::new(),
        )
    };

    let config = unsafe {
        SCStreamConfiguration::streamConfigurationWithPreset(
            SCStreamConfigurationPreset::CaptureHDRScreenshotLocalDisplay,
        )
    };
    unsafe {
        config.setWidth(monitor.bounds_phys.w.max(1) as usize);
        config.setHeight(monitor.bounds_phys.h.max(1) as usize);
        config.setShowsCursor(false);
        config.setCapturesAudio(false);
        config.setScalesToFit(false);
        // The preset chooses ExtendedDisplayP3, which is non-linear. Our shared
        // tone map expects linear sRGB (values above 1.0 carry EDR).
        config.setPixelFormat(kCVPixelFormatType_64RGBAHalf);
        config.setColorSpaceName(kCGColorSpaceExtendedLinearSRGB);
        config.setCaptureDynamicRange(SCCaptureDynamicRange::HDRLocalDisplay);
    }

    let (tx, rx) = mpsc::sync_channel::<Result<CapturedFrame, CaptureError>>(1);
    let monitor = monitor.clone();
    let block = RcBlock::new(move |sample: *mut CMSampleBuffer, error: *mut NSError| {
        let result = frame_from_sample(&monitor, shared, sample, error);
        let _ = tx.send(result);
    });
    unsafe {
        SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&block),
        );
    }
    rx.recv_timeout(CAPTURE_TIMEOUT)
        .map_err(|_| CaptureError::Timeout)?
}

fn shareable_content() -> Result<Retained<SCShareableContent>, CaptureError> {
    let (tx, rx) = mpsc::sync_channel(1);
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            if !error.is_null() {
                let error = unsafe { &*error };
                let message = error.localizedDescription().to_string();
                let code = error.code();
                let denied = code == SCStreamErrorCode::UserDeclined.0
                    || code == SCStreamErrorCode::MissingEntitlements.0;
                let _ = tx.send(Err(if denied {
                    CaptureError::PermissionDenied
                } else {
                    CaptureError::Backend(message)
                }));
                return;
            }
            if content.is_null() {
                let _ = tx.send(Err(CaptureError::Backend(
                    "SCShareableContent returned null".into(),
                )));
                return;
            }
            let retained = unsafe { Retained::retain(content) };
            let _ =
                tx.send(retained.ok_or_else(|| {
                    CaptureError::Backend("retain SCShareableContent failed".into())
                }));
        },
    );
    unsafe {
        SCShareableContent::getShareableContentWithCompletionHandler(&block);
    }
    rx.recv_timeout(CAPTURE_TIMEOUT)
        .map_err(|_| CaptureError::Timeout)?
}

fn find_display(content: &SCShareableContent, display_id: u32) -> Option<Retained<SCDisplay>> {
    let displays = unsafe { content.displays() };
    for i in 0..displays.count() {
        let display = displays.objectAtIndex(i);
        if unsafe { display.displayID() } == display_id {
            return Some(display);
        }
    }
    None
}

fn frame_from_sample(
    monitor: &MonitorInfo,
    shared: bool,
    sample: *mut CMSampleBuffer,
    error: *mut NSError,
) -> Result<CapturedFrame, CaptureError> {
    if !error.is_null() {
        let error = unsafe { &*error };
        let message = error.localizedDescription().to_string();
        let code = error.code();
        let denied = code == SCStreamErrorCode::UserDeclined.0
            || code == SCStreamErrorCode::MissingEntitlements.0
            || message.to_ascii_lowercase().contains("declin")
            || message.to_ascii_lowercase().contains("authoriz")
            || message.to_ascii_lowercase().contains("permission");
        return Err(if denied {
            CaptureError::PermissionDenied
        } else {
            CaptureError::Backend(message)
        });
    }
    if sample.is_null() {
        return Err(CaptureError::Backend("null sample buffer".into()));
    }
    let sample = unsafe { &*sample };
    let image = unsafe { sample.image_buffer() }
        .ok_or_else(|| CaptureError::Backend("sample has no image buffer".into()))?;
    let color_space = CVImageBufferGetColorSpace(&image)
        .and_then(|space| CGColorSpace::name(Some(&space)))
        .map(|name| name.to_string());
    if let Some(name) = &color_space {
        log::debug!("capture color space: {name}");
    }
    let pixel = unsafe { CFRetained::cast_unchecked::<CVPixelBuffer>(image) };
    pixel_buffer_frame(monitor, shared, pixel, color_space)
}

fn pixel_buffer_frame(
    monitor: &MonitorInfo,
    shared: bool,
    pixel: CFRetained<CVPixelBuffer>,
    color_space: Option<String>,
) -> Result<CapturedFrame, CaptureError> {
    let format_type = CVPixelBufferGetPixelFormatType(&pixel);
    let format = if format_type == kCVPixelFormatType_64RGBAHalf {
        FrameFormat::Rgba16FloatScRgb
    } else if format_type == kCVPixelFormatType_32BGRA {
        FrameFormat::Bgra8Srgb
    } else {
        return Err(CaptureError::Backend(format!(
            "unsupported CVPixelBuffer format 0x{format_type:08x}"
        )));
    };
    let width = CVPixelBufferGetWidth(&pixel) as u32;
    let height = CVPixelBufferGetHeight(&pixel) as u32;
    if width == 0 || height == 0 {
        return Err(CaptureError::NoMonitor);
    }
    if format.is_hdr() {
        match color_space.as_deref() {
            Some(name) if name.contains("ExtendedLinearSRGB") => {}
            Some(name) => log::warn!(
                "HDR sample color space {name} is not extended linear sRGB; colors may be wrong"
            ),
            None => log::debug!(
                "HDR sample has no color space attachment; assuming extended linear sRGB"
            ),
        }
    }
    let color_state = match (format, monitor.hdr) {
        (FrameFormat::Rgba16FloatScRgb, Some(hdr)) => hdr.color_state(),
        (FrameFormat::Rgba16FloatScRgb, None) => {
            let white = crate::display::EDR_REFERENCE_WHITE_NITS;
            ColorState::new_edr(white, white, white)
        }
        _ => ColorState::SDR,
    };

    if shared && format.is_hdr() {
        let raw = CFRetained::into_raw(pixel);
        let shared =
            unsafe { SharedTexture::from_raw(raw.as_ptr() as isize, release_pixel_buffer, format) };
        return Ok(CapturedFrame {
            width,
            height,
            stride: width as usize * format.bytes_per_pixel(),
            format,
            bytes: Arc::<[u8]>::from(Vec::new().into_boxed_slice()),
            shared: Some(shared),
            monitor: monitor.clone(),
            color_state,
        });
    }

    let lock = unsafe { CVPixelBufferLockBaseAddress(&pixel, CVPixelBufferLockFlags::ReadOnly) };
    if lock != 0 {
        return Err(CaptureError::Backend(format!(
            "CVPixelBufferLockBaseAddress: {lock}"
        )));
    }
    let base = CVPixelBufferGetBaseAddress(&pixel);
    if base.is_null() {
        unsafe { CVPixelBufferUnlockBaseAddress(&pixel, CVPixelBufferLockFlags::ReadOnly) };
        return Err(CaptureError::Backend(
            "CVPixelBuffer has no base address".into(),
        ));
    }
    let pitch = CVPixelBufferGetBytesPerRow(&pixel);
    let row = width as usize * format.bytes_per_pixel();
    // Build the final Arc uninitialised and copy the locked rows straight
    // into it: `Arc::from(Box<[u8]>)` would copy the whole frame a second
    // time (measured 5-6 ms per 9 MB frame, ~22 ms at 4K HDR CPU fallback).
    let len = row * height as usize;
    let mut out: Arc<[std::mem::MaybeUninit<u8>]> = Arc::new_uninit_slice(len);
    let dst = Arc::get_mut(&mut out)
        .expect("freshly built arc is unique")
        .as_mut_ptr()
        .cast::<u8>();
    unsafe {
        if pitch == row {
            std::ptr::copy_nonoverlapping(base as *const u8, dst, len);
        } else {
            for y in 0..height as usize {
                std::ptr::copy_nonoverlapping(
                    (base as *const u8).add(y * pitch),
                    dst.add(y * row),
                    row,
                );
            }
        }
        CVPixelBufferUnlockBaseAddress(&pixel, CVPixelBufferLockFlags::ReadOnly);
    }

    Ok(CapturedFrame {
        width,
        height,
        stride: row,
        format,
        // SAFETY: every byte was written above; `u8` and `MaybeUninit<u8>`
        // share layout, so the arc reinterprets without copying.
        bytes: unsafe { Arc::from_raw(Arc::into_raw(out) as *const [u8]) },
        shared: None,
        monitor: monitor.clone(),
        color_state,
    })
}

unsafe fn release_pixel_buffer(raw: isize) {
    let Some(ptr) = NonNull::new(raw as *mut CVPixelBuffer) else {
        return;
    };
    drop(unsafe { CFRetained::<CVPixelBuffer>::from_raw(ptr) });
}

/// Report whether the process currently has screen-recording permission.
pub fn has_permission() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Ask the system for screen-recording permission (shows the prompt once).
pub fn request_permission() -> bool {
    CGRequestScreenCaptureAccess()
}
