//! Native PipeWire consumer for `xdg-desktop-portal` ScreenCast streams.
//!
//! GStreamer's `pipewiresrc` only negotiates SDR BGRx/BGRA buffers, so GNOME's
//! PQ/BT.2020 formats (`xBGR_210LE`) are unreachable through `gst-launch`.
//! This module connects directly to the portal's PipeWire remote:
//! - HDR requests `xBGR_210LE` DMA-BUF frames (linear modifier) with BT.2020
//!   primaries + PQ transfer, converting the first frame into linear scRGB
//!   FP16 for the shared tone-map pipeline. Mutter's shared-memory ScreenCast
//!   path ignores the negotiated format and writes 8-bit ARGB32, so DMA-BUF is
//!   required for HDR.
//! - SDR requests 8-bit `BGRx`/`BGRA`/`RGBx`/`RGBA` frames and converts the
//!   first frame directly into packed BGRA8 without `gst-launch`, PNG encode
//!   or a second whole-frame copy.

use std::cell::RefCell;
use std::io::Cursor;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use half::f16;
use iris_core::frame::{CapturedFrame, FrameFormat, MonitorInfo};
use pipewire as pw;
use pw::spa;
use spa::param::video::VideoFormat;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
// spa/param/video/color.h: the SPA wire value immediately following
// BT2020_10. Older headers omit this enum member even on HDR-capable hosts.
const SPA_VIDEO_TRANSFER_SMPTE2084: u32 = 14;
const SCRGB_NITS_PER_UNIT: f32 = 80.0;
const PQ_MAX_NITS: f32 = 10_000.0;

static PQ_LUT: LazyLock<[f32; 1024]> = LazyLock::new(|| {
    let mut lut = [0f32; 1024];
    for (code, slot) in lut.iter_mut().enumerate() {
        *slot = pq_eotf(code as f32 / 1023.0);
    }
    lut
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureMode {
    Hdr,
    Sdr,
}

impl CaptureMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Hdr => "HDR",
            Self::Sdr => "SDR",
        }
    }
}

#[derive(Clone, Copy)]
struct FormatInfo {
    width: u32,
    height: u32,
    format: VideoFormat,
    linear_dmabuf: bool,
}

// spa/param/video/raw.h. Older SDKs do not expose this flag name.
fn explicit_linear_modifier(flags: u32, modifier: u64) -> bool {
    const MODIFIER: u32 = 1 << 2;
    // Mutter keeps MODIFIER_FIXATION_REQUIRED set alongside MODIFIER in the
    // negotiated format even when the explicit modifier is linear (0). The
    // MODIFIER bit says the modifier field is valid; the value must be linear.
    flags & MODIFIER != 0 && modifier == 0
}

struct RawFrame {
    width: u32,
    height: u32,
    stride: usize,
    data: Vec<u8>,
}

#[derive(Default)]
struct CaptureState {
    format: Option<FormatInfo>,
    frame: Option<RawFrame>,
    error: Option<String>,
    done: bool,
}

impl CaptureMode {
    pub(crate) fn attempts(wants_hdr: bool) -> &'static [Self] {
        if wants_hdr {
            &[Self::Hdr, Self::Sdr]
        } else {
            &[Self::Sdr]
        }
    }

    pub(crate) fn capture(
        self,
        fd: OwnedFd,
        node_id: u32,
        monitor: &MonitorInfo,
        budget: Duration,
    ) -> Result<CapturedFrame, String> {
        let raw = capture_raw_frame(fd, node_id, budget.min(CAPTURE_TIMEOUT), self)?;
        let format = match self {
            Self::Hdr => FrameFormat::Rgba16FloatScRgb,
            Self::Sdr => FrameFormat::Bgra8Srgb,
        };
        let color_state = monitor
            .hdr
            .filter(|h| self == Self::Hdr && h.pq_bt2020)
            .map(|h| h.color_state())
            .unwrap_or_else(|| format.default_color_state());
        Ok(CapturedFrame {
            width: raw.width,
            height: raw.height,
            stride: raw.stride,
            format,
            bytes: raw.data.into(),
            shared: None,
            monitor: monitor.clone(),
            color_state,
        })
    }
}

fn capture_raw_frame(
    fd: OwnedFd,
    node_id: u32,
    timeout: Duration,
    mode: CaptureMode,
) -> Result<RawFrame, String> {
    let deadline = Instant::now() + timeout;
    pw::init();
    let mainloop =
        pw::main_loop::MainLoopRc::new(None).map_err(|e| format!("PipeWire loop: {e}"))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|e| format!("PipeWire context: {e}"))?;
    let core = context
        .connect_fd_rc(fd, None)
        .map_err(|e| format!("PipeWire connect_fd: {e}"))?;
    let stream_name = match mode {
        CaptureMode::Hdr => "irispick-hdr-capture",
        CaptureMode::Sdr => "irispick-sdr-capture",
    };
    let stream = pw::stream::StreamRc::new(
        core,
        stream_name,
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|e| format!("PipeWire stream: {e}"))?;

    let state = Rc::new(RefCell::new(CaptureState::default()));

    let _listener = {
        let state_changed = state.clone();
        let state_param = state.clone();
        let state_process = state.clone();
        let ml_param = mainloop.clone();
        let ml_process = mainloop.clone();
        let ml_state = mainloop.clone();
        stream
            .add_local_listener_with_user_data(())
            .state_changed(move |_, _, _, new_state| {
                if let pw::stream::StreamState::Error(err) = new_state {
                    let mut st = state_changed.borrow_mut();
                    if !st.done {
                        st.error = Some(format!("PipeWire stream error: {err}"));
                        st.done = true;
                        drop(st);
                        ml_state.quit();
                    }
                }
            })
            .param_changed(move |_, _, id, param| {
                if id != spa::param::ParamType::Format.as_raw() {
                    return;
                }
                state_param.borrow_mut().format = None;
                let Some(param) = param else {
                    return;
                };
                let (media_type, media_subtype) = match spa::param::format_utils::parse_format(param) {
                    Ok(v) => v,
                    Err(_) => return,
                };
                if media_type != spa::param::format::MediaType::Video
                    || media_subtype != spa::param::format::MediaSubtype::Raw
                {
                    return;
                }
                let mut info = spa::param::video::VideoInfoRaw::new();
                if let Err(err) = info.parse(param) {
                    let mut st = state_param.borrow_mut();
                    st.error = Some(format!("parse PipeWire video format: {err}"));
                    st.done = true;
                    drop(st);
                    ml_param.quit();
                    return;
                }
                let size = info.size();
                let format = info.format();
                let primaries = info.color_primaries();
                let transfer = info.transfer_function();
                let modifier = info.modifier();
                let linear_dmabuf = explicit_linear_modifier(info.flags().bits(), modifier);
                log::debug!(
                    "PipeWire {} negotiated format={:?} {}x{} primaries={} transfer={} range={:?} flags=0x{:x} modifier=0x{modifier:016x}",
                    mode.label(),
                    format,
                    size.width,
                    size.height,
                    primaries,
                    transfer,
                    info.color_range(),
                    info.flags().bits()
                );
                let accepted = match mode {
                    CaptureMode::Hdr => {
                        format == VideoFormat::xBGR_210LE
                            && primaries == pw::spa::sys::SPA_VIDEO_COLOR_PRIMARIES_BT2020
                            && transfer == SPA_VIDEO_TRANSFER_SMPTE2084
                            && linear_dmabuf
                            && matches!(info.color_range(), spa::sys::SPA_VIDEO_COLOR_RANGE_UNKNOWN
                                | spa::sys::SPA_VIDEO_COLOR_RANGE_0_255)
                    }
                    CaptureMode::Sdr => {
                        (format == VideoFormat::BGRx
                            || format == VideoFormat::BGRA
                            || format == VideoFormat::RGBx
                            || format == VideoFormat::RGBA)
                            && modifier == 0
                    }
                };
                if !accepted {
                    let mut st = state_param.borrow_mut();
                    if !st.done {
                        st.error = Some(format!(
                            "unexpected PipeWire {} format {format:?} primaries={primaries} transfer={transfer} modifier=0x{modifier:016x}",
                            mode.label()
                        ));
                        st.done = true;
                        drop(st);
                        ml_param.quit();
                    }
                    return;
                }
                if size.width == 0 || size.height == 0 {
                    let mut st = state_param.borrow_mut();
                    if !st.done {
                        st.error = Some(format!(
                            "PipeWire {} format has zero size",
                            mode.label()
                        ));
                        st.done = true;
                        drop(st);
                        ml_param.quit();
                    }
                    return;
                }
                let mut st = state_param.borrow_mut();
                if !st.done {
                    st.format = Some(FormatInfo {
                        width: size.width,
                        height: size.height,
                        format,
                        linear_dmabuf,
                    });
                }
            })
            .process(move |stream, _| {
                let quit = process_frame(stream, &state_process, mode, deadline);
                if quit {
                    ml_process.quit();
                }
            })
            .register()
            .map_err(|e| format!("PipeWire listener: {e}"))?
    };

    let timer_state = state.clone();
    let timer_ml = mainloop.clone();
    let timer = mainloop.loop_().add_timer(move |_| {
        let mut st = timer_state.borrow_mut();
        if !st.done {
            st.error = Some(format!(
                "PipeWire {} capture timed out after {timeout:?}",
                mode.label()
            ));
            st.done = true;
            drop(st);
            timer_ml.quit();
        }
    });
    timer
        .update_timer(
            Some(
                deadline
                    .checked_duration_since(Instant::now())
                    .ok_or("PipeWire setup timed out")?
                    .max(Duration::from_nanos(1)),
            ),
            None,
        )
        .into_result()
        .map_err(|e| format!("PipeWire capture timer: {e:?}"))?;

    let mut serialized = Vec::new();
    for params_obj in format_objects(mode) {
        let values =
            pw::spa::pod::serialize::PodSerializer::serialize(Cursor::new(Vec::new()), &params_obj)
                .map_err(|e| format!("serialize PipeWire format: {e}"))?
                .0
                .into_inner();
        serialized.push(values);
    }
    let mut params: Vec<&spa::pod::Pod> = serialized
        .iter()
        .map(|values| {
            spa::pod::Pod::from_bytes(values)
                .ok_or_else(|| "invalid serialized PipeWire format".to_string())
        })
        .collect::<Result<_, _>>()?;

    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|e| format!("PipeWire connect: {e}"))?;

    mainloop.run();

    let mut st = state.borrow_mut();
    if let Some(err) = st.error.take() {
        return Err(err);
    }
    let raw = st
        .frame
        .take()
        .ok_or_else(|| format!("PipeWire {} stream produced no frame", mode.label()))?;
    drop(st);
    Ok(raw)
}

fn linear_modifier_property() -> spa::pod::Property {
    spa::pod::Property {
        key: spa::param::format::FormatProperties::VideoModifier.as_raw(),
        flags: spa::pod::PropertyFlags::MANDATORY | spa::pod::PropertyFlags::DONT_FIXATE,
        value: spa::pod::Value::Choice(spa::pod::ChoiceValue::Long(spa::utils::Choice(
            spa::utils::ChoiceFlags::empty(),
            spa::utils::ChoiceEnum::Enum {
                default: 0,
                alternatives: vec![0],
            },
        ))),
    }
}

fn format_objects(mode: CaptureMode) -> Vec<pw::spa::pod::Value> {
    match mode {
        CaptureMode::Hdr => {
            let primaries = pw::spa::pod::Value::Id(spa::utils::Id(
                pw::spa::sys::SPA_VIDEO_COLOR_PRIMARIES_BT2020,
            ));
            let transfer = pw::spa::pod::Value::Id(spa::utils::Id(SPA_VIDEO_TRANSFER_SMPTE2084));
            let obj = spa::pod::object!(
                spa::utils::SpaTypes::ObjectParamFormat,
                spa::param::ParamType::EnumFormat,
                spa::pod::property!(
                    spa::param::format::FormatProperties::MediaType,
                    Id,
                    spa::param::format::MediaType::Video
                ),
                spa::pod::property!(
                    spa::param::format::FormatProperties::MediaSubtype,
                    Id,
                    spa::param::format::MediaSubtype::Raw
                ),
                spa::pod::property!(
                    spa::param::format::FormatProperties::VideoFormat,
                    Id,
                    VideoFormat::xBGR_210LE
                ),
                spa::pod::property!(
                    spa::param::format::FormatProperties::VideoColorPrimaries,
                    primaries
                ),
                spa::pod::property!(
                    spa::param::format::FormatProperties::VideoTransferFunction,
                    transfer
                ),
                linear_modifier_property(),
            );
            vec![spa::pod::Value::Object(obj)]
        }
        CaptureMode::Sdr => {
            let shm = spa::pod::object!(
                spa::utils::SpaTypes::ObjectParamFormat,
                spa::param::ParamType::EnumFormat,
                spa::pod::property!(
                    spa::param::format::FormatProperties::MediaType,
                    Id,
                    spa::param::format::MediaType::Video
                ),
                spa::pod::property!(
                    spa::param::format::FormatProperties::MediaSubtype,
                    Id,
                    spa::param::format::MediaSubtype::Raw
                ),
                spa::pod::property!(
                    spa::param::format::FormatProperties::VideoFormat,
                    Choice,
                    Enum,
                    Id,
                    // SPA compares only the alternatives, excluding the default.
                    VideoFormat::BGRx,
                    VideoFormat::BGRx,
                    VideoFormat::BGRA,
                    VideoFormat::RGBx,
                    VideoFormat::RGBA
                ),
            );
            let mut dmabuf = shm.clone();
            dmabuf.properties.push(linear_modifier_property());
            vec![
                spa::pod::Value::Object(shm),
                spa::pod::Value::Object(dmabuf),
            ]
        }
    }
}

/// A SPA chunk describes the valid bytes within its allocation. Only
/// contiguous single-plane images can go through the packed RGB converter.
fn valid_chunk(
    capacity: u32,
    offset: u32,
    size: u32,
    flags: i32,
) -> Option<std::ops::Range<usize>> {
    // SPA_CHUNK_FLAG_EMPTY is absent in older PipeWire headers.
    const EMPTY: i32 = 1 << 1;
    if capacity == 0
        || size == 0
        || flags & (spa::buffer::ChunkFlags::CORRUPTED.bits() | EMPTY) != 0
    {
        return None;
    }
    let start = offset % capacity;
    let end = start + size.min(capacity - start);
    Some(start as usize..end as usize)
}

fn process_frame(
    stream: &pw::stream::Stream,
    state: &Rc<RefCell<CaptureState>>,
    mode: CaptureMode,
    deadline: Instant,
) -> bool {
    use spa::buffer::meta::{MetaHeader, MetaHeaderFlags};
    let mut st = state.borrow_mut();
    if st.done {
        return false;
    }
    let Some(format) = st.format else {
        return false;
    };
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return false;
    };
    if buffer.find_meta::<MetaHeader>().is_some_and(|header| {
        header
            .flags()
            .intersects(MetaHeaderFlags::CORRUPTED | MetaHeaderFlags::GAP)
    }) {
        return false;
    }
    let Some(data) = buffer.datas_mut().first_mut() else {
        return false;
    };
    if data.as_raw().chunk.is_null() {
        return false;
    }
    let chunk = data.chunk();
    let capacity = data.as_raw().maxsize;
    let Some(range) = valid_chunk(capacity, chunk.offset(), chunk.size(), chunk.flags().bits())
    else {
        return false;
    };
    let stride = chunk.stride();
    let width = format.width as usize;
    let height = format.height as usize;
    if row_layout(range.len(), 0, stride, width, height).is_err() {
        // A cursor-only or partially written buffer may precede the image.
        return false;
    }
    let convert =
        |bytes: &[u8]| convert_frame(&bytes[range], 0, stride, width, height, format.format, mode);
    let data_type = data.type_();
    let convert_started = Instant::now();
    let converted = if data_type == spa::buffer::DataType::DmaBuf {
        if !format.linear_dmabuf {
            return fail(&mut st, "PipeWire DMA-BUF lacks a fixed linear modifier");
        }
        crate::capture::read_dmabuf(
            data.fd(),
            data.as_raw().mapoffset,
            capacity as usize,
            deadline,
            convert,
        )
    } else if mode == CaptureMode::Hdr {
        return fail(&mut st, "PipeWire HDR requires a linear DMA-BUF");
    } else if data_type == spa::buffer::DataType::MemFd
        || data_type == spa::buffer::DataType::MemPtr
    {
        let Some(bytes) = data.data() else {
            return fail(&mut st, "PipeWire buffer has no mapped data");
        };
        convert(bytes)
    } else {
        return fail(
            &mut st,
            &format!("unsupported PipeWire buffer type {data_type:?}"),
        );
    };
    drop(buffer);
    log::debug!(
        "PipeWire {} {:?} frame converted in {:?}",
        mode.label(),
        data_type,
        convert_started.elapsed()
    );
    match converted {
        Ok(output) => {
            let stride = width * if mode == CaptureMode::Hdr { 8 } else { 4 };
            st.frame = Some(RawFrame {
                width: format.width,
                height: format.height,
                stride,
                data: output,
            });
            st.done = true;
            true
        }
        Err(err) => fail(&mut st, &err),
    }
}

fn convert_frame(
    bytes: &[u8],
    offset: usize,
    stride: i32,
    width: usize,
    height: usize,
    format: VideoFormat,
    mode: CaptureMode,
) -> Result<Vec<u8>, String> {
    match mode {
        CaptureMode::Hdr => convert_hdr_rows(bytes, offset, stride, width, height),
        CaptureMode::Sdr => convert_sdr_rows(bytes, offset, stride, width, height, format),
    }
}

fn row_layout(
    bytes_len: usize,
    offset: usize,
    stride: i32,
    width: usize,
    height: usize,
) -> Result<(usize, usize), String> {
    if width == 0 || height == 0 {
        return Err("PipeWire frame has zero size".into());
    }
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| "PipeWire row size overflow".to_string())?;
    let src_stride = if stride == 0 {
        row_bytes
    } else {
        usize::try_from(stride.unsigned_abs()).unwrap_or(usize::MAX)
    };
    if src_stride < row_bytes {
        return Err(format!(
            "PipeWire stride {stride} shorter than row {row_bytes}"
        ));
    }
    if offset > bytes_len {
        return Err("PipeWire buffer offset past end".into());
    }
    let last_row_end = offset
        .checked_add(src_stride.saturating_mul(height.saturating_sub(1)))
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or_else(|| "PipeWire buffer offset overflow".to_string())?;
    if last_row_end > bytes_len {
        return Err(format!(
            "PipeWire buffer too small: need {last_row_end}, have {bytes_len}"
        ));
    }
    Ok((row_bytes, src_stride))
}

fn fail(st: &mut CaptureState, err: &str) -> bool {
    if !st.done {
        st.error = Some(err.to_string());
        st.done = true;
    }
    true
}

fn pq_eotf(signal: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let s = signal.clamp(0.0, 1.0);
    let p = s.powf(1.0 / M2);
    let num = (p - C1).max(0.0);
    let den = C2 - C3 * p;
    if den <= 0.0 {
        return 0.0;
    }
    (num / den).powf(1.0 / M1)
}

/// Convert packed BT.2020/PQ `xBGR_210LE` rows into linear scRGB RGBA16F in a
/// single pass from the source buffer with signed stride support.
fn convert_hdr_rows(
    bytes: &[u8],
    offset: usize,
    stride: i32,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    let (row_bytes, src_stride) = row_layout(bytes.len(), offset, stride, width, height)?;
    let out_len = width
        .checked_mul(height)
        .and_then(|px| px.checked_mul(8))
        .ok_or_else(|| "PipeWire HDR frame size overflow".to_string())?;
    let mut out = vec![0u8; out_len];
    let row_out = width * 8;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(height.max(1))
        .min(16);
    if threads <= 1 || height < 64 {
        convert_hdr_chunk(
            bytes, offset, stride, width, height, row_bytes, src_stride, 0, &mut out,
        );
    } else {
        let rows_per_chunk = height.div_ceil(threads);
        let chunk_bytes = rows_per_chunk * row_out;
        std::thread::scope(|scope| {
            for (index, dst) in out.chunks_mut(chunk_bytes).enumerate() {
                let start_row = index * rows_per_chunk;
                scope.spawn(move || {
                    convert_hdr_chunk(
                        bytes, offset, stride, width, height, row_bytes, src_stride, start_row, dst,
                    );
                });
            }
        });
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn convert_hdr_chunk(
    bytes: &[u8],
    offset: usize,
    stride: i32,
    width: usize,
    height: usize,
    row_bytes: usize,
    src_stride: usize,
    start_row: usize,
    dst: &mut [u8],
) {
    let pq_lut = &*PQ_LUT;
    let scale = PQ_MAX_NITS / SCRGB_NITS_PER_UNIT;
    let row_out = width * 8;
    let alpha = f16::from_f32(1.0).to_le_bytes();
    for (y, dst_row) in dst.chunks_exact_mut(row_out).enumerate() {
        let y = start_row + y;
        let src_y = if stride < 0 { height - 1 - y } else { y };
        let src_start = offset + src_y * src_stride;
        let src_row = &bytes[src_start..src_start + row_bytes];
        for (px_in, px_out) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<8>().0.iter_mut())
        {
            let word = u32::from_le_bytes(*px_in);
            let r2020 = pq_lut[(word & 0x3FF) as usize];
            let g2020 = pq_lut[((word >> 10) & 0x3FF) as usize];
            let b2020 = pq_lut[((word >> 20) & 0x3FF) as usize];
            // BT.2020 -> BT.709 linear RGB (D65).
            let r709 = 1.660491 * r2020 - 0.587641 * g2020 - 0.072850 * b2020;
            let g709 = -0.124_55 * r2020 + 1.1329 * g2020 - 0.008_349 * b2020;
            let b709 = -0.018_151 * r2020 - 0.100_579 * g2020 + 1.118_73 * b2020;
            let r = f16::from_f32(r709 * scale).to_le_bytes();
            let g = f16::from_f32(g709 * scale).to_le_bytes();
            let b = f16::from_f32(b709 * scale).to_le_bytes();
            px_out[0..2].copy_from_slice(&r);
            px_out[2..4].copy_from_slice(&g);
            px_out[4..6].copy_from_slice(&b);
            px_out[6..8].copy_from_slice(&alpha);
        }
    }
}

/// Convert 8-bit SDR PipeWire rows to packed BGRA8 with opaque alpha.
fn convert_sdr_rows(
    bytes: &[u8],
    offset: usize,
    stride: i32,
    width: usize,
    height: usize,
    format: VideoFormat,
) -> Result<Vec<u8>, String> {
    let is_rgba = format == VideoFormat::RGBx || format == VideoFormat::RGBA;
    let is_bgra = format == VideoFormat::BGRx || format == VideoFormat::BGRA;
    if !is_rgba && !is_bgra {
        return Err(format!("unsupported PipeWire SDR format {format:?}"));
    }
    let (row_bytes, src_stride) = row_layout(bytes.len(), offset, stride, width, height)?;
    let out_len = row_bytes
        .checked_mul(height)
        .ok_or_else(|| "PipeWire SDR frame size overflow".to_string())?;
    let mut out = vec![0u8; out_len];
    for y in 0..height {
        let src_y = if stride < 0 { height - 1 - y } else { y };
        let src_start = offset + src_y * src_stride;
        let src_row = &bytes[src_start..src_start + row_bytes];
        let dst_row = &mut out[y * row_bytes..(y + 1) * row_bytes];
        if is_rgba {
            for (src, dst) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 0xFF;
            }
        } else {
            dst_row.copy_from_slice(src_row);
            for px in dst_row.as_chunks_mut::<4>().0 {
                px[3] = 0xFF;
            }
        }
    }
    Ok(out)
}

/// Convert packed BT.2020/PQ `xBGR_210LE` pixels into linear scRGB RGBA16F.
#[cfg(test)]
fn pq_xbgr210_to_scrgb_f16(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: usize,
) -> Result<Vec<u8>, String> {
    convert_hdr_rows(raw, 0, stride as i32, width as usize, height as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dma_buf_needs_a_fixed_explicit_linear_modifier() {
        assert!(!explicit_linear_modifier(0, 0));
        assert!(!explicit_linear_modifier(8, 0));
        assert!(!explicit_linear_modifier(4, u64::MAX));
        assert!(explicit_linear_modifier(4, 0));
        assert!(explicit_linear_modifier(4 | 8, 0));
        assert!(explicit_linear_modifier(4 | 8 | 1, 0));
    }

    #[test]
    fn sdr_lists_bgrx_as_an_alternative_in_both_offers() {
        let offers = format_objects(CaptureMode::Sdr);
        assert_eq!(offers.len(), 2);
        for offer in offers {
            let spa::pod::Value::Object(obj) = offer else {
                panic!("expected SPA format object");
            };
            let formats = obj
                .properties
                .iter()
                .find(|p| p.key == spa::param::format::FormatProperties::VideoFormat.as_raw())
                .unwrap();
            let spa::pod::Value::Choice(spa::pod::ChoiceValue::Id(choice)) = &formats.value else {
                panic!("expected video format choice");
            };
            let spa::utils::ChoiceEnum::Enum {
                default,
                alternatives,
            } = &choice.1
            else {
                panic!("expected video format enumeration");
            };
            assert_eq!(default.0, VideoFormat::BGRx.as_raw());
            for fmt in [
                VideoFormat::BGRx,
                VideoFormat::BGRA,
                VideoFormat::RGBx,
                VideoFormat::RGBA,
            ] {
                assert!(alternatives.contains(&spa::utils::Id(fmt.as_raw())));
            }
        }
    }

    #[test]
    fn spa_accepts_a_bgrx_only_source_for_both_sdr_transports() {
        use spa::param::format::FormatProperties;
        use spa::pod::{Pod, Value, serialize::PodSerializer};
        let serialize = |value: &Value| {
            PodSerializer::serialize(Cursor::new(Vec::new()), value)
                .unwrap()
                .0
                .into_inner()
        };
        for offer in format_objects(CaptureMode::Sdr) {
            let advertised = serialize(&offer);
            let Value::Object(mut source) = offer else {
                unreachable!()
            };
            for property in &mut source.properties {
                if property.key == FormatProperties::VideoFormat.as_raw() {
                    property.value = Value::Id(spa::utils::Id(VideoFormat::BGRx.as_raw()));
                } else if property.key == FormatProperties::VideoModifier.as_raw() {
                    property.value = Value::Long(0);
                    property.flags = spa::pod::PropertyFlags::MANDATORY;
                }
            }
            let source = serialize(&Value::Object(source));
            let mut builder = std::mem::MaybeUninit::<spa::sys::spa_pod_builder>::uninit();
            let mut output = [0u64; 128];
            let mut result = std::ptr::null_mut();
            // SAFETY: both serialized input pods and the aligned builder
            // storage stay live until SPA finishes filtering synchronously.
            let code = unsafe {
                spa::sys::spa_pod_builder_init(
                    builder.as_mut_ptr(),
                    output.as_mut_ptr().cast(),
                    std::mem::size_of_val(&output) as u32,
                );
                spa::sys::spa_pod_filter(
                    builder.as_mut_ptr(),
                    &mut result,
                    Pod::from_bytes(&source).unwrap().as_raw_ptr(),
                    Pod::from_bytes(&advertised).unwrap().as_raw_ptr(),
                )
            };
            assert!(
                code >= 0 && !result.is_null(),
                "BGRx negotiation failed: {code}"
            );
        }
    }

    #[test]
    fn skips_incomplete_or_invalid_spa_chunks() {
        assert_eq!(valid_chunk(0, 1, 2, 0), None);
        assert_eq!(valid_chunk(16, 0, 0, 0), None);
        assert_eq!(valid_chunk(16, 0, 16, 1), None);
        assert_eq!(valid_chunk(16, 0, 16, 2), None);
        assert_eq!(valid_chunk(16, 20, 6, 0), Some(4..10));
        assert_eq!(valid_chunk(16, 0, u32::MAX, 0), Some(0..16));
        let partial = valid_chunk(16, 0, 8, 0).unwrap();
        assert!(row_layout(partial.len(), 0, 8, 2, 2).is_err());
        let cropped = valid_chunk(16, 4, 16, 0).unwrap();
        assert!(row_layout(cropped.len(), 0, 8, 2, 2).is_err());
        let full = valid_chunk(32, 4, 16, 0).unwrap();
        assert!(row_layout(full.len(), 0, 8, 2, 2).is_ok());
    }

    #[test]
    fn native_sdr_remains_available_when_hdr_negotiation_fails() {
        assert_eq!(
            CaptureMode::attempts(true),
            &[CaptureMode::Hdr, CaptureMode::Sdr]
        );
        assert_eq!(CaptureMode::attempts(false), &[CaptureMode::Sdr]);
    }

    fn half_at(bytes: &[u8], offset: usize) -> f32 {
        f16::from_bits(u16::from_le_bytes([bytes[offset], bytes[offset + 1]])).to_f32()
    }

    #[test]
    fn converts_pq_white_and_black_to_scrgb() {
        // 2x1 xBGR_210LE: white pixel (all channels 1023) then black.
        let white = 0x3FFu32 | (0x3FF << 10) | (0x3FF << 20);
        let raw = [white.to_le_bytes(), 0u32.to_le_bytes()].concat();
        let out = pq_xbgr210_to_scrgb_f16(&raw, 2, 1, 8).unwrap();
        let expected = PQ_MAX_NITS / SCRGB_NITS_PER_UNIT;
        for c in [0, 2, 4] {
            assert!(
                (half_at(&out, c) - expected).abs() < 0.2,
                "channel {c}: {}",
                half_at(&out, c)
            );
        }
        assert_eq!(half_at(&out, 6), 1.0);
        for c in [8, 10, 12] {
            assert_eq!(half_at(&out, c), 0.0);
        }
        assert_eq!(half_at(&out, 14), 1.0);
    }

    #[test]
    fn unpacks_xbgr_channel_order() {
        // xBGR_210LE packs R in bits 0..9 and B in bits 20..29.
        let red = 1023u32.to_le_bytes();
        let out_r = pq_xbgr210_to_scrgb_f16(&red, 1, 1, 4).unwrap();
        assert!(half_at(&out_r, 0) > 100.0);
        assert!(half_at(&out_r, 4) < 0.0);

        let blue = (1023u32 << 20).to_le_bytes();
        let out_b = pq_xbgr210_to_scrgb_f16(&blue, 1, 1, 4).unwrap();
        assert!(half_at(&out_b, 4) > 100.0);
        assert!(half_at(&out_b, 0) < 0.0);
    }

    #[test]
    fn honours_source_stride_and_rejects_short_buffers() {
        let px = (1023u32 | (1023 << 10) | (1023 << 20)).to_le_bytes();
        let mut raw = vec![0u8; 12];
        raw[0..4].copy_from_slice(&px);
        let out = pq_xbgr210_to_scrgb_f16(&raw, 1, 1, 12).unwrap();
        assert!(half_at(&out, 0) > 100.0);
        assert!(pq_xbgr210_to_scrgb_f16(&raw, 1, 2, 12).is_err());
    }

    #[test]
    fn converts_hdr_with_offset() {
        let white = 0x3FFu32 | (0x3FF << 10) | (0x3FF << 20);
        let black = 0u32;
        // Two rows with 8-byte stride: row 0 black, row 1 white.
        let raw = [
            black.to_le_bytes().as_slice(),
            white.to_le_bytes().as_slice(),
        ]
        .concat();
        let out = convert_hdr_rows(&raw, 0, 4, 1, 2).unwrap();
        assert_eq!(half_at(&out, 0), 0.0);
        assert!(half_at(&out, 8) > 100.0);
        // Offset skips the first padded row.
        let padded = [vec![0u8; 8], white.to_le_bytes().to_vec()].concat();
        let out = convert_hdr_rows(&padded, 8, 8, 1, 1).unwrap();
        assert!(half_at(&out, 0) > 100.0);
    }

    #[test]
    fn converts_hdr_rows_using_parallel_workers() {
        let white = 0x3FFu32 | (0x3FF << 10) | (0x3FF << 20);
        let black = 0u32;
        let raw = [black.to_le_bytes(), white.to_le_bytes()].concat();
        let rows = raw.repeat(64);
        let out = convert_hdr_rows(&rows, 0, 8, 2, 64).unwrap();
        assert_eq!(out.len(), 2 * 64 * 8);
        let last = (64 - 1) * 2 * 8;
        assert_eq!(half_at(&out, 0), 0.0);
        assert_eq!(half_at(&out, last), 0.0);
        assert!(half_at(&out, last + 8) > 100.0);
        assert_eq!(half_at(&out, last + 14), 1.0);
    }

    #[test]
    fn converts_sdr_bgra_rgba_and_stride_to_packed_bgra() {
        let bgra = [10u8, 20, 30, 0, 40, 50, 60, 99];
        let out = convert_sdr_rows(&bgra, 0, 8, 2, 1, VideoFormat::BGRx).unwrap();
        assert_eq!(out, [10, 20, 30, 255, 40, 50, 60, 255]);

        let rgba = [30u8, 20, 10, 0, 60, 50, 40, 1];
        let out = convert_sdr_rows(&rgba, 0, 8, 2, 1, VideoFormat::RGBA).unwrap();
        assert_eq!(out, [10, 20, 30, 255, 40, 50, 60, 255]);

        // Padded row stride is compacted without allocating an extra frame.
        let mut padded = vec![0u8; 16];
        padded[0..8].copy_from_slice(&[10, 20, 30, 0, 40, 50, 60, 0]);
        let out = convert_sdr_rows(&padded, 0, 16, 2, 1, VideoFormat::BGRx).unwrap();
        assert_eq!(out.len(), 8);
        assert_eq!(out, [10, 20, 30, 255, 40, 50, 60, 255]);
    }
}
