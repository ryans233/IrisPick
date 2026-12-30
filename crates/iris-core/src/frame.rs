//! Frame-level contracts shared by capture, canvas and export.

use std::sync::Arc;

use crate::color::{ColorState, LinearRgba, srgb_eotf};
use crate::geometry::RectI;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameFormat {
    /// 8-bit sRGB-encoded capture. Always paired with [`ColorState::SDR`].
    Bgra8Srgb,
    /// FP16 scRGB capture (`1.0 == 80 nits`).
    Rgba16FloatScRgb,
}

impl FrameFormat {
    pub fn is_hdr(self) -> bool {
        matches!(self, Self::Rgba16FloatScRgb)
    }

    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgra8Srgb => 4,
            Self::Rgba16FloatScRgb => 8,
        }
    }

    /// White point to stamp on the frame. BGRA8 frames are SDR-normalised
    /// regardless of whether the monitor is HDR.
    pub fn default_color_state(self) -> ColorState {
        match self {
            Self::Bgra8Srgb => ColorState::SDR,
            Self::Rgba16FloatScRgb => ColorState::new_hdr(200.0, 1_000.0),
        }
    }
}

/// Expected HDR capture encoding. The display can be operating in HDR
/// even when the capture backend only offers SDR pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrCaptureEncoding {
    LinearSrgb,
    PqBt2020,
    /// The output advertises HDR without specifying a usable HDR pixel encoding.
    Unspecified,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrDisplayInfo {
    pub max_nits: f32,
    pub max_full_frame_nits: f32,
    pub min_nits: f32,
    pub sdr_white_nits: f32,
    /// Nits represented by `1.0` in the captured FP16 signal.
    pub unit_nits: f32,
    pub capture_encoding: HdrCaptureEncoding,
}

impl HdrDisplayInfo {
    pub fn color_state(&self) -> ColorState {
        ColorState::new_edr(
            self.sdr_white_nits,
            self.max_full_frame_nits,
            self.unit_nits,
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    pub id: u32,
    pub device_name: String,
    pub bounds_phys: RectI,
    pub work_phys: RectI,
    pub scale: f32,
    /// `None` on SDR displays.
    pub hdr: Option<HdrDisplayInfo>,
    /// Platform monitor handle (`HMONITOR` on Windows); 0 when unknown.
    pub native_handle: isize,
    /// Adapter LUID packed into `u64`; 0 when unknown.
    pub adapter_luid: u64,
}

/// Owned GPU shared-texture handle.
///
/// The platform layer supplies the closer, so the handle is closed exactly once
/// when the last owner is dropped, including every capture/import error path.
pub struct SharedTexture {
    raw: isize,
    close: unsafe fn(isize),
    /// Pixel layout after import. Platform importers normalize native
    /// formats to BGRA8 sRGB or FP16 scRGB before returning a texture.
    format: FrameFormat,
    allow_recapture: bool,
}

impl SharedTexture {
    /// # Safety
    ///
    /// `raw` must be a handle owned by the caller and valid for `close`.
    pub unsafe fn from_raw(raw: isize, close: unsafe fn(isize), format: FrameFormat) -> Self {
        debug_assert!(raw != 0);
        Self {
            raw,
            close,
            format,
            allow_recapture: true,
        }
    }

    /// Restrict fallback to the producer's current authorization. A failed
    /// import must end this request if the producer cannot supply CPU pixels.
    pub fn without_recapture(mut self) -> Self {
        self.allow_recapture = false;
        self
    }

    pub fn allows_recapture(&self) -> bool {
        self.allow_recapture
    }

    pub fn raw(&self) -> isize {
        self.raw
    }

    pub fn format(&self) -> FrameFormat {
        self.format
    }
}

impl std::fmt::Debug for SharedTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedTexture")
            .field("raw", &self.raw)
            .field("format", &self.format)
            .finish()
    }
}

impl Drop for SharedTexture {
    fn drop(&mut self) {
        if self.raw != 0 {
            let raw = std::mem::replace(&mut self.raw, 0);
            unsafe { (self.close)(raw) };
        }
    }
}

pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    /// Tightly packed row stride in bytes (`width * bytes_per_pixel`).
    pub stride: usize,
    pub format: FrameFormat,
    pub bytes: Arc<[u8]>,
    /// Pixels live in a shared GPU texture instead of `bytes` when set.
    pub shared: Option<SharedTexture>,
    pub monitor: MonitorInfo,
    pub color_state: ColorState,
}

impl CapturedFrame {
    pub fn bytes_per_pixel(&self) -> usize {
        self.format.bytes_per_pixel()
    }

    pub fn row_bytes(&self) -> usize {
        self.width as usize * self.bytes_per_pixel()
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Linear scRGB pixel (BGRA8 frames are linearised with `s == 1`).
    pub fn linear_pixel(&self, x: u32, y: u32) -> Option<LinearRgba> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let bpp = self.bytes_per_pixel();
        let off = y as usize * self.stride + x as usize * bpp;
        if off + bpp > self.bytes.len() {
            return None;
        }
        match self.format {
            FrameFormat::Bgra8Srgb => {
                let b = self.bytes[off] as f32 / 255.0;
                let g = self.bytes[off + 1] as f32 / 255.0;
                let r = self.bytes[off + 2] as f32 / 255.0;
                Some(LinearRgba::new(
                    srgb_eotf(r),
                    srgb_eotf(g),
                    srgb_eotf(b),
                    1.0,
                ))
            }
            FrameFormat::Rgba16FloatScRgb => {
                let px = &self.bytes[off..off + 8];
                let f = |i: usize| {
                    half::f16::from_bits(u16::from_le_bytes([px[i], px[i + 1]])).to_f32()
                };
                // macOS EDR samples are relative to SDR white (100 nits); the
                // tone map and probes expect scRGB (80 nits/unit).
                let s = self.color_state.source_scale();
                Some(LinearRgba::new(f(0) * s, f(2) * s, f(4) * s, f(6)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> MonitorInfo {
        MonitorInfo {
            id: 0,
            device_name: "TEST".into(),
            bounds_phys: RectI::new(0, 0, 2, 2),
            work_phys: RectI::new(0, 0, 2, 2),
            scale: 1.0,
            hdr: None,
            native_handle: 0,
            adapter_luid: 0,
        }
    }

    #[test]
    fn sdr_frames_are_always_scale_one() {
        assert_eq!(
            FrameFormat::Bgra8Srgb.default_color_state(),
            ColorState::SDR
        );
        assert_eq!(
            FrameFormat::Bgra8Srgb.default_color_state().sdr_scale(),
            1.0
        );
        let hdr = FrameFormat::Rgba16FloatScRgb.default_color_state();
        assert_eq!(hdr.sdr_scale(), 2.5);
        let defaults = crate::color::ToneMapSettings::for_frame(&hdr);
        assert!(defaults.peak_ratio() > 1.0);
    }

    #[test]
    fn bgra_pixels_linearise() {
        // 2x1 image: white then black, BGRA order.
        let bytes: Arc<[u8]> =
            Arc::from(vec![255u8, 255, 255, 255, 0, 0, 0, 255].into_boxed_slice());
        let frame = CapturedFrame {
            width: 2,
            height: 1,
            stride: 8,
            format: FrameFormat::Bgra8Srgb,
            bytes,
            shared: None,
            monitor: monitor(),
            color_state: ColorState::SDR,
        };
        let white = frame.linear_pixel(0, 0).unwrap();
        assert!((white.r - 1.0).abs() < 1e-6);
        let black = frame.linear_pixel(1, 0).unwrap();
        assert!(black.r.abs() < 1e-6);
        assert!(frame.linear_pixel(2, 0).is_none());
    }

    #[test]
    fn f16_pixels_read_as_scrgb() {
        let one = half::f16::from_f32(2.5).to_bits().to_le_bytes();
        let bytes: Arc<[u8]> = Arc::from(
            [one[0], one[1], one[0], one[1], one[0], one[1], 0, 0x3C]
                .to_vec()
                .into_boxed_slice(),
        );
        let frame = CapturedFrame {
            width: 1,
            height: 1,
            stride: 8,
            format: FrameFormat::Rgba16FloatScRgb,
            bytes,
            shared: None,
            monitor: monitor(),
            color_state: ColorState::new_hdr(200.0, 800.0),
        };
        let px = frame.linear_pixel(0, 0).unwrap();
        assert!((px.r - 2.5).abs() < 1e-3);
        assert!((px.a - 1.0).abs() < 1e-3);
    }

    #[test]
    fn shared_texture_closes_exactly_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static CLOSED: AtomicUsize = AtomicUsize::new(0);
        unsafe fn close(raw: isize) {
            assert_eq!(raw, 7);
            CLOSED.fetch_add(1, Ordering::SeqCst);
        }

        let shared = unsafe { SharedTexture::from_raw(7, close, FrameFormat::Bgra8Srgb) };
        assert_eq!(shared.raw(), 7);
        assert!(shared.allows_recapture());
        let shared = shared.without_recapture();
        assert!(!shared.allows_recapture());
        drop(shared);
        assert_eq!(CLOSED.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn edr_units_normalise_to_scrgb() {
        // Non-PQ HDR displays expose linear scRGB capture buffers.
        let one = half::f16::from_f32(1.0).to_bits().to_le_bytes();
        let bytes: Arc<[u8]> = Arc::from(
            [one[0], one[1], one[0], one[1], one[0], one[1], 0, 0x3C]
                .to_vec()
                .into_boxed_slice(),
        );
        let hdr = HdrDisplayInfo {
            max_nits: 1600.0,
            max_full_frame_nits: 1600.0,
            min_nits: 0.0,
            sdr_white_nits: 100.0,
            unit_nits: 100.0,
            capture_encoding: HdrCaptureEncoding::LinearSrgb,
        };
        let color_state = hdr.color_state();
        assert!((color_state.source_scale() - 1.25).abs() < 1e-6);
        let frame = CapturedFrame {
            width: 1,
            height: 1,
            stride: 8,
            format: FrameFormat::Rgba16FloatScRgb,
            bytes,
            shared: None,
            monitor: monitor(),
            color_state,
        };
        let px = frame.linear_pixel(0, 0).unwrap();
        assert!((px.r - 1.25).abs() < 1e-3);
        let tone = crate::color::ToneMapSettings::for_frame(&color_state);
        assert_eq!(tone.paper_white_nits, 100.0);
        assert_eq!(tone.peak_nits, 1600.0);
        assert_eq!(
            tone.to_srgb8(px),
            crate::color::SdrRgba {
                r: 255,
                g: 255,
                b: 255,
                a: 255
            }
        );
    }
}
