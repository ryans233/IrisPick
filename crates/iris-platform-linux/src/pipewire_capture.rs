//! Native PipeWire consumer for `xdg-desktop-portal` ScreenCast streams.
//!
//! GStreamer's `pipewiresrc` only negotiates SDR BGRx/BGRA buffers, so GNOME's
//! PQ/BT.2020 formats (`xBGR_210LE`) are unreachable through `gst-launch`.
//! This module connects directly to the portal's PipeWire remote:
//! - HDR requests `xBGR_210LE` DMA-BUF frames (explicit modifier) with BT.2020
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

use crate::capture::CaptureReply;
use half::f16;
use iris_core::frame::{CapturedFrame, FrameFormat, HdrCaptureEncoding, MonitorInfo};
use pipewire as pw;
use pw::spa;
use spa::param::video::VideoFormat;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
// spa/param/video/color.h: the SPA wire value immediately following
// BT2020_10. Older headers omit this enum member even on HDR-capable hosts.
const SPA_VIDEO_TRANSFER_SMPTE2084: u32 = 14;
const SCRGB_NITS_PER_UNIT: f32 = 80.0;
const PQ_MAX_NITS: f32 = 10_000.0;

pub(crate) static PQ_LUT: LazyLock<[f32; 1024]> = LazyLock::new(|| {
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

/// On outputs without a known capture encoding, offer both formats in one
/// negotiation. An SDR-only producer can respond without an HDR timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormatRequest {
    Exact(CaptureMode),
    HdrOrSdr,
}

impl FormatRequest {
    pub(crate) fn attempts(encoding: Option<HdrCaptureEncoding>) -> &'static [Self] {
        match encoding {
            Some(HdrCaptureEncoding::PqBt2020) => {
                &[Self::Exact(CaptureMode::Hdr), Self::Exact(CaptureMode::Sdr)]
            }
            Some(HdrCaptureEncoding::Unspecified) => &[Self::HdrOrSdr],
            _ => &[Self::Exact(CaptureMode::Sdr)],
        }
    }

    fn modes(self) -> &'static [CaptureMode] {
        match self {
            Self::Exact(CaptureMode::Hdr) => &[CaptureMode::Hdr],
            Self::Exact(CaptureMode::Sdr) => &[CaptureMode::Sdr],
            Self::HdrOrSdr => &[CaptureMode::Hdr, CaptureMode::Sdr],
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Exact(mode) => mode.label(),
            Self::HdrOrSdr => "HDR/SDR",
        }
    }

    fn negotiated(
        self,
        info: &spa::param::video::VideoInfoRaw,
        modifier: Option<u64>,
    ) -> Option<CaptureMode> {
        use spa::sys::*;
        if !matches!(
            info.color_range(),
            SPA_VIDEO_COLOR_RANGE_UNKNOWN | SPA_VIDEO_COLOR_RANGE_0_255
        ) {
            return None;
        }
        let mode = match info.format() {
            VideoFormat::xBGR_210LE
                if modifier.is_some()
                    && info.color_primaries() == SPA_VIDEO_COLOR_PRIMARIES_BT2020
                    && info.transfer_function() == SPA_VIDEO_TRANSFER_SMPTE2084 =>
            {
                CaptureMode::Hdr
            }
            VideoFormat::BGRx | VideoFormat::BGRA | VideoFormat::RGBx | VideoFormat::RGBA
                if matches!(
                    info.color_primaries(),
                    SPA_VIDEO_COLOR_PRIMARIES_UNKNOWN | SPA_VIDEO_COLOR_PRIMARIES_BT709
                ) && matches!(
                    info.transfer_function(),
                    SPA_VIDEO_TRANSFER_UNKNOWN
                        | SPA_VIDEO_TRANSFER_GAMMA22
                        | SPA_VIDEO_TRANSFER_SRGB
                        | SPA_VIDEO_TRANSFER_BT709
                ) =>
            {
                CaptureMode::Sdr
            }
            _ => return None,
        };
        self.modes().contains(&mode).then_some(mode)
    }
}

#[derive(Clone, Copy)]
struct FormatInfo {
    mode: CaptureMode,
    width: u32,
    height: u32,
    format: VideoFormat,
    modifier: Option<u64>,
}

/// Additional importable layouts per packed pixel format. Linear is always
/// offered as a fallback, including for builds that only read CPU pixels.
#[derive(Clone, Default)]
pub(crate) struct Modifiers {
    xbgr10: Vec<u64>,
    bgra: Vec<u64>,
    rgba: Vec<u64>,
}

impl Modifiers {
    #[cfg(feature = "wgpu-backend")]
    pub(crate) fn for_monitor(request: FormatRequest, monitor: &MonitorInfo) -> Self {
        use wgpu::TextureFormat;
        let bounds = monitor.bounds_phys;
        let query = |format| {
            crate::gpu::pipewire_modifiers(format, bounds.width_u32(), bounds.height_u32())
        };
        let mut modifiers = Self::default();
        for mode in request.modes() {
            match mode {
                CaptureMode::Hdr => modifiers.xbgr10 = query(TextureFormat::Rgb10a2Unorm),
                CaptureMode::Sdr => {
                    modifiers.bgra = query(TextureFormat::Bgra8Unorm);
                    modifiers.rgba = query(TextureFormat::Rgba8Unorm);
                }
            }
        }
        modifiers
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.xbgr10.is_empty() && self.bgra.is_empty() && self.rgba.is_empty()
    }

    fn accepts(&self, format: VideoFormat, modifier: u64) -> bool {
        let supported = match format {
            VideoFormat::xBGR_210LE => &self.xbgr10,
            VideoFormat::BGRx | VideoFormat::BGRA => &self.bgra,
            VideoFormat::RGBx | VideoFormat::RGBA => &self.rgba,
            _ => return false,
        };
        modifier == 0 || supported.contains(&modifier)
    }
}

// VideoInfoRaw can report zero for an unresolved SPA choice. Read the
// property itself so a tiled buffer can never be mistaken for linear.
fn fixed_modifier(param: &spa::pod::Pod) -> Option<u64> {
    use spa::pod::{ChoiceValue, Value, deserialize::PodDeserializer};
    use spa::utils::{ChoiceEnum, Id};
    let prop = param.as_object().ok()?.find_prop(Id(
        spa::param::format::FormatProperties::VideoModifier.as_raw(),
    ))?;
    let (_, value) = PodDeserializer::deserialize_any_from(prop.value().as_bytes()).ok()?;
    match value {
        Value::Long(m) => Some(m as u64),
        Value::Choice(ChoiceValue::Long(choice)) => match choice.1 {
            ChoiceEnum::None(m) => Some(m as u64),
            ChoiceEnum::Enum {
                default,
                alternatives,
            } if !alternatives.is_empty() && alternatives.iter().all(|m| *m == default) => {
                Some(default as u64)
            }
            _ => None,
        },
        _ => None,
    }
}

// spa/param/video/raw.h. Older SDKs do not expose this flag name.
fn has_modifier(flags: u32) -> bool {
    const MODIFIER: u32 = 1 << 2;
    flags & MODIFIER != 0
}

pub(crate) enum Outcome {
    Cpu(CapturedFrame),
    #[cfg(feature = "wgpu-backend")]
    Delivered,
    #[cfg(feature = "wgpu-backend")]
    RetryLinear(crate::gpu::ImportRequest, String, CaptureMode),
}

#[derive(Default)]
struct CaptureState {
    format: Option<FormatInfo>,
    error: Option<String>,
}

impl FormatInfo {
    fn frame(self, monitor: &MonitorInfo, data: Vec<u8>) -> CapturedFrame {
        let format = match self.mode {
            CaptureMode::Hdr => FrameFormat::Rgba16FloatScRgb,
            CaptureMode::Sdr => FrameFormat::Bgra8Srgb,
        };
        let color_state = monitor
            .hdr
            .filter(|_| self.mode == CaptureMode::Hdr)
            .map(|h| h.color_state())
            .unwrap_or_else(|| format.default_color_state());
        CapturedFrame {
            width: self.width,
            height: self.height,
            stride: self.width as usize * format.bytes_per_pixel(),
            format,
            bytes: data.into(),
            shared: None,
            monitor: monitor.clone(),
            color_state,
        }
    }
}

/// Shared frames go to the renderer while the stream owns the buffer.
pub(crate) async fn capture(
    request: FormatRequest,
    fd: OwnedFd,
    node_id: u32,
    monitor: &MonitorInfo,
    budget: Duration,
    handoff: Option<&CaptureReply>,
    modifiers: &Modifiers,
) -> Result<Outcome, String> {
    let timeout = budget.min(CAPTURE_TIMEOUT);
    #[cfg(feature = "wgpu-backend")]
    let request_deadline = Instant::now() + budget;
    let deadline = Instant::now() + timeout;
    pw::init();
    let mainloop =
        pw::main_loop::MainLoopRc::new(None).map_err(|e| format!("PipeWire loop: {e}"))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|e| format!("PipeWire context: {e}"))?;
    let core = context
        .connect_fd_rc(fd, None)
        .map_err(|e| format!("PipeWire connect_fd: {e}"))?;
    let stream_name = match request {
        FormatRequest::Exact(CaptureMode::Hdr) => "irispick-hdr-capture",
        FormatRequest::Exact(CaptureMode::Sdr) => "irispick-sdr-capture",
        FormatRequest::HdrOrSdr => "irispick-capture",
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
        let offered = modifiers.clone();
        let state_changed = state.clone();
        let state_param = state.clone();
        let ml_param = mainloop.clone();
        let ml_process = mainloop.clone();
        let ml_state = mainloop.clone();
        stream
            .add_local_listener_with_user_data(())
            .state_changed(move |_, _, _, new_state| {
                if let pw::stream::StreamState::Error(err) = new_state {
                    let mut st = state_changed.borrow_mut();
                    if st.error.is_none() {
                        st.error = Some(format!("PipeWire stream error: {err}"));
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
                    drop(st);
                    ml_param.quit();
                    return;
                }
                let size = info.size();
                let format = info.format();
                let primaries = info.color_primaries();
                let transfer = info.transfer_function();
                // A producer may send an intermediate format with several
                // choices before it fixes the modifier. Wait for that event.
                let modifier = if has_modifier(info.flags().bits()) {
                    let Some(value) = fixed_modifier(param) else {
                        log::debug!("waiting for PipeWire to fix the DMA-BUF modifier");
                        return;
                    };
                    Some(value)
                } else {
                    None
                };
                let layout = modifier.map(|m| format!("{m:#018x}")).unwrap_or_else(|| "none".into());
                log::debug!(
                    "PipeWire {} negotiated format={:?} {}x{} primaries={} transfer={} range={:?} flags=0x{:x} modifier={layout}",
                    request.label(),
                    format,
                    size.width,
                    size.height,
                    primaries,
                    transfer,
                    info.color_range(),
                    info.flags().bits()
                );
                let Some(mode) = request.negotiated(&info, modifier)
                    .filter(|_| modifier.is_none_or(|m| offered.accepts(format, m))) else {
                    let mut st = state_param.borrow_mut();
                    if st.error.is_none() {
                        st.error = Some(format!(
                            "unexpected PipeWire {} format {format:?} primaries={primaries} transfer={transfer} modifier={layout}",
                            request.label()
                        ));
                        drop(st);
                        ml_param.quit();
                    }
                    return;
                };
                if size.width == 0 || size.height == 0 {
                    let mut st = state_param.borrow_mut();
                    if st.error.is_none() {
                        st.error = Some(format!(
                            "PipeWire {} format has zero size",
                            request.label()
                        ));
                        drop(st);
                        ml_param.quit();
                    }
                    return;
                }
                let mut st = state_param.borrow_mut();
                if st.error.is_none() {
                    st.format = Some(FormatInfo {
                        mode,
                        width: size.width,
                        height: size.height,
                        format,
                        modifier,
                    });
                }
            })
            // No RT_PROCESS flag. Dequeue on this same thread after run()
            // returns so that the buffer can stay borrowed across handoff.
            .process(move |_, _| ml_process.quit())
            .register()
            .map_err(|e| format!("PipeWire listener: {e}"))?
    };

    let timer_state = state.clone();
    let timer_ml = mainloop.clone();
    let timer = mainloop.loop_().add_timer(move |_| {
        let mut st = timer_state.borrow_mut();
        if st.error.is_none() {
            st.error = Some(format!(
                "PipeWire {} capture timed out after {timeout:?}",
                request.label()
            ));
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
    for params_obj in request
        .modes()
        .iter()
        .flat_map(|&mode| format_objects(mode, handoff.is_some(), modifiers))
    {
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

    loop {
        mainloop.run();
        if let Some(err) = state.borrow_mut().error.take() {
            return Err(err);
        }
        let Some(info) = state.borrow().format else {
            continue;
        };
        let Some(mut buffer) = stream.dequeue_buffer() else {
            continue;
        };
        if buffer.datas_mut().len() > 1 {
            return Err("PipeWire requires unsupported additional planes or explicit sync".into());
        }
        let Some(plane) = Plane::from_buffer(&mut buffer, info) else {
            continue;
        };
        if plane.data.type_() == spa::buffer::DataType::DmaBuf && info.modifier.is_none() {
            return Err("PipeWire DMA-BUF lacks an explicit modifier".into());
        }
        #[cfg(feature = "wgpu-backend")]
        if let Some(reply) = handoff
            && let Some(format) = plane.import_format()
        {
            crate::capture::validate_dmabuf(
                plane.data.fd(),
                plane.data.as_raw().mapoffset,
                plane.data.as_raw().maxsize as usize,
                deadline,
            )?;
            // Let the portal watcher observe revocations queued during run()
            // before exposing the frame to the renderer.
            futures_lite::future::yield_now().await;
            return Ok(plane.deliver(monitor, reply, format, request_deadline));
        }
        let bytes = plane.read(deadline)?;
        return Ok(Outcome::Cpu(info.frame(monitor, bytes)));
    }
}

fn modifier_property(tiled: &[u64]) -> spa::pod::Property {
    let alternatives: Vec<i64> = tiled.iter().map(|&m| m as i64).chain([0]).collect();
    spa::pod::Property {
        key: spa::param::format::FormatProperties::VideoModifier.as_raw(),
        flags: spa::pod::PropertyFlags::MANDATORY | spa::pod::PropertyFlags::DONT_FIXATE,
        value: spa::pod::Value::Choice(spa::pod::ChoiceValue::Long(spa::utils::Choice(
            spa::utils::ChoiceFlags::empty(),
            spa::utils::ChoiceEnum::Enum {
                default: alternatives[0],
                alternatives,
            },
        ))),
    }
}

fn format_objects(
    mode: CaptureMode,
    prefer_dmabuf: bool,
    modifiers: &Modifiers,
) -> Vec<pw::spa::pod::Value> {
    match mode {
        CaptureMode::Hdr => {
            // SPA copies optional properties from the filter into an
            // untagged format. Require the producer to supply both tags.
            let required_id = |key: spa::param::format::FormatProperties, id| spa::pod::Property {
                key: key.as_raw(),
                flags: spa::pod::PropertyFlags::MANDATORY,
                value: spa::pod::Value::Id(spa::utils::Id(id)),
            };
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
                required_id(
                    spa::param::format::FormatProperties::VideoColorPrimaries,
                    spa::sys::SPA_VIDEO_COLOR_PRIMARIES_BT2020
                ),
                required_id(
                    spa::param::format::FormatProperties::VideoTransferFunction,
                    SPA_VIDEO_TRANSFER_SMPTE2084
                ),
                modifier_property(&modifiers.xbgr10),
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
            // Each format choice must be compatible with every modifier
            // in that object. Drivers may expose different BGR and RGB lists.
            let mut offers = Vec::new();
            if modifiers.bgra == modifiers.rgba {
                let mut dmabuf = shm.clone();
                dmabuf.properties.push(modifier_property(&modifiers.bgra));
                offers.push(spa::pod::Value::Object(dmabuf));
            } else {
                for (x, alpha, layouts) in [
                    (VideoFormat::BGRx, VideoFormat::BGRA, &modifiers.bgra),
                    (VideoFormat::RGBx, VideoFormat::RGBA, &modifiers.rgba),
                ] {
                    let mut dmabuf = shm.clone();
                    let formats = spa::pod::property!(
                        spa::param::format::FormatProperties::VideoFormat,
                        Choice,
                        Enum,
                        Id,
                        x,
                        x,
                        alpha
                    );
                    dmabuf.properties.retain(|p| p.key != formats.key);
                    dmabuf.properties.push(formats);
                    dmabuf.properties.push(modifier_property(layouts));
                    offers.push(spa::pod::Value::Object(dmabuf));
                }
            }
            if prefer_dmabuf {
                offers.push(spa::pod::Value::Object(shm));
            } else {
                offers.insert(0, spa::pod::Value::Object(shm));
            }
            offers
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

/// Borrow the original stream buffer until the last CPU or GPU read.
struct Plane<'a> {
    data: &'a mut spa::buffer::Data,
    info: FormatInfo,
    range: std::ops::Range<usize>,
    stride: i32,
}

impl<'a> Plane<'a> {
    fn from_buffer(buffer: &'a mut pw::buffer::Buffer<'_>, info: FormatInfo) -> Option<Self> {
        use spa::buffer::meta::{MetaHeader, MetaHeaderFlags};
        if buffer.find_meta::<MetaHeader>().is_some_and(|header| {
            header
                .flags()
                .intersects(MetaHeaderFlags::CORRUPTED | MetaHeaderFlags::GAP)
        }) {
            return None;
        }
        let planes = buffer.datas_mut();
        let data = planes.first_mut()?;
        if data.as_raw().chunk.is_null() {
            return None;
        }
        let chunk = data.chunk();
        let range = valid_chunk(
            data.as_raw().maxsize,
            chunk.offset(),
            chunk.size(),
            chunk.flags().bits(),
        )?;
        let stride = chunk.stride();
        // Only linear buffers have a packed CPU row layout. The DRM
        // modifier describes the addressing of tiled planes to Vulkan.
        if info.modifier.is_none_or(|m| m == 0) {
            row_layout(
                range.len(),
                0,
                stride,
                info.width as usize,
                info.height as usize,
            )
            .ok()?;
        }
        Some(Self {
            data,
            info,
            range,
            stride,
        })
    }

    fn read(self, deadline: Instant) -> Result<Vec<u8>, String> {
        if self.info.modifier.is_some_and(|m| m != 0) {
            return Err("cannot map a tiled PipeWire frame as packed pixels".into());
        }
        let convert = |bytes: &[u8]| {
            convert_frame(
                &bytes[self.range],
                0,
                self.stride,
                self.info.width as usize,
                self.info.height as usize,
                self.info.format,
                self.info.mode,
            )
        };
        let data_type = self.data.type_();
        if data_type == spa::buffer::DataType::DmaBuf {
            crate::capture::read_dmabuf(
                self.data.fd(),
                self.data.as_raw().mapoffset,
                self.data.as_raw().maxsize as usize,
                deadline,
                convert,
            )
        } else if self.info.mode == CaptureMode::Hdr {
            Err("PipeWire HDR requires a linear DMA-BUF".into())
        } else if data_type == spa::buffer::DataType::MemFd
            || data_type == spa::buffer::DataType::MemPtr
        {
            convert(
                self.data
                    .data()
                    .ok_or("PipeWire buffer has no mapped data")?,
            )
        } else {
            Err(format!("unsupported PipeWire buffer type {data_type:?}"))
        }
    }

    #[cfg(feature = "wgpu-backend")]
    fn import_format(&self) -> Option<wgpu::TextureFormat> {
        if self.data.type_() != spa::buffer::DataType::DmaBuf
            || self.stride <= 0
            || self.stride % 4 != 0
            || !self.offset().is_multiple_of(4)
        {
            return None;
        }
        match (self.info.mode, self.info.format) {
            (CaptureMode::Hdr, VideoFormat::xBGR_210LE) => Some(wgpu::TextureFormat::Rgb10a2Unorm),
            (CaptureMode::Sdr, VideoFormat::BGRx | VideoFormat::BGRA) => {
                Some(wgpu::TextureFormat::Bgra8Unorm)
            }
            (CaptureMode::Sdr, VideoFormat::RGBx | VideoFormat::RGBA) => {
                Some(wgpu::TextureFormat::Rgba8Unorm)
            }
            _ => None,
        }
    }

    #[cfg(feature = "wgpu-backend")]
    fn offset(&self) -> u64 {
        u64::from(self.data.as_raw().mapoffset) + self.range.start as u64
    }

    #[cfg(feature = "wgpu-backend")]
    fn deliver(
        self,
        monitor: &MonitorInfo,
        reply: &CaptureReply,
        format: wgpu::TextureFormat,
        deadline: Instant,
    ) -> Outcome {
        use std::os::fd::BorrowedFd;
        let mut frame = self.info.frame(monitor, Vec::new());
        let modifier = self
            .info
            .modifier
            .expect("checked explicit DMA-BUF modifier");
        let (shared, rx) = crate::gpu::pipewire_texture(frame.format, modifier);
        frame.shared = Some(shared);
        if reply
            .send(crate::capture::finish_capture(
                "ScreenCast / PipeWire",
                frame,
            ))
            .is_err()
        {
            return Outcome::Delivered;
        }
        // Only the initial offer expires. Once claimed, the renderer gets a
        // private texture and PipeWire cannot recycle this buffer until the
        // conversion submission has completed.
        let Ok(request) = rx.recv_timeout(
            deadline
                .saturating_duration_since(Instant::now())
                .min(CAPTURE_TIMEOUT),
        ) else {
            return Outcome::Delivered;
        };
        // SAFETY: the plane belongs to the dequeued buffer on this stack.
        // validate_dmabuf checked the descriptor before we sent the offer.
        let fd = unsafe { BorrowedFd::borrow_raw(self.data.fd()) };
        let result = crate::gpu::import_pipewire(
            &request.device,
            &request.queue,
            fd,
            (self.info.width, self.info.height),
            format,
            (modifier, self.stride as u64, self.offset()),
        );
        if modifier != 0
            && let Err(reason) = result
        {
            return Outcome::RetryLinear(request, reason, self.info.mode);
        }
        request.finish(result, || self.read(Instant::now() + CAPTURE_TIMEOUT));
        Outcome::Delivered
    }
}

pub(crate) fn convert_frame(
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

    fn serialize(value: &spa::pod::Value) -> Vec<u8> {
        spa::pod::serialize::PodSerializer::serialize(Cursor::new(Vec::new()), value)
            .unwrap()
            .0
            .into_inner()
    }

    #[test]
    fn only_fixed_spa_modifiers_identify_the_buffer_layout() {
        use spa::param::format::FormatProperties;
        use spa::pod::{ChoiceValue, Pod, Value};
        use spa::utils::{Choice, ChoiceEnum, ChoiceFlags};

        let tiled = 0x0200_0000_0008_2305;
        let layouts = Modifiers {
            xbgr10: vec![tiled],
            ..Default::default()
        };
        let mut offer = format_objects(CaptureMode::Hdr, true, &layouts).remove(0);
        let parse = |offer: &Value| fixed_modifier(Pod::from_bytes(&serialize(offer)).unwrap());
        // A producer may first report the entire list, including linear.
        assert_eq!(parse(&offer), None);
        for (value, expected) in [
            (Value::Long(tiled as i64), tiled),
            (
                Value::Choice(ChoiceValue::Long(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::None(tiled as i64),
                ))),
                tiled,
            ),
            (modifier_property(&[]).value, 0),
        ] {
            let Value::Object(ref mut obj) = offer else {
                unreachable!()
            };
            obj.properties
                .iter_mut()
                .find(|p| p.key == FormatProperties::VideoModifier.as_raw())
                .unwrap()
                .value = value;
            assert_eq!(parse(&offer), Some(expected));
        }
        assert!(layouts.accepts(VideoFormat::xBGR_210LE, tiled));
        assert!(!layouts.accepts(VideoFormat::xBGR_210LE, tiled + 1));
        assert!(!layouts.accepts(VideoFormat::BGRx, tiled));
        assert!(!Modifiers::default().accepts(VideoFormat::xBGR_210LE, tiled));
    }

    #[test]
    fn sdr_offers_only_modifiers_supported_for_each_channel_order() {
        use spa::param::format::FormatProperties;
        use spa::pod::{ChoiceValue, Value};
        use spa::utils::ChoiceEnum;

        let layouts = Modifiers {
            bgra: vec![11, 12],
            rgba: vec![21],
            ..Default::default()
        };
        let offers = format_objects(CaptureMode::Sdr, true, &layouts);
        assert_eq!(offers.len(), 3);
        for (offer, pair, modifiers) in [
            (
                &offers[0],
                [VideoFormat::BGRx, VideoFormat::BGRA],
                &[11, 12, 0][..],
            ),
            (
                &offers[1],
                [VideoFormat::RGBx, VideoFormat::RGBA],
                &[21, 0][..],
            ),
        ] {
            let Value::Object(obj) = offer else {
                unreachable!()
            };
            let property = |key: FormatProperties| {
                &obj.properties
                    .iter()
                    .find(|p| p.key == key.as_raw())
                    .unwrap()
                    .value
            };
            let Value::Choice(ChoiceValue::Id(formats)) = property(FormatProperties::VideoFormat)
            else {
                panic!("missing format choice")
            };
            let ChoiceEnum::Enum { alternatives, .. } = &formats.1 else {
                unreachable!()
            };
            assert_eq!(*alternatives, pair.map(|f| spa::utils::Id(f.as_raw())));
            let Value::Choice(ChoiceValue::Long(values)) =
                property(FormatProperties::VideoModifier)
            else {
                panic!("missing modifier choice")
            };
            let ChoiceEnum::Enum {
                default,
                alternatives,
            } = &values.1
            else {
                unreachable!()
            };
            assert_eq!(*default, modifiers[0]);
            assert_eq!(alternatives, modifiers);
        }
        let Value::Object(shm) = &offers[2] else {
            unreachable!()
        };
        assert!(
            !shm.properties
                .iter()
                .any(|p| p.key == FormatProperties::VideoModifier.as_raw())
        );
    }

    #[test]
    fn cpu_dma_buf_needs_a_fixed_explicit_linear_modifier() {
        let linear = |flags, modifier| {
            has_modifier(flags) && Modifiers::default().accepts(VideoFormat::xBGR_210LE, modifier)
        };
        assert!(!linear(0, 0));
        assert!(!linear(8, 0));
        assert!(!linear(4, u64::MAX));
        assert!(linear(4, 0));
        assert!(linear(4 | 8, 0));
        assert!(linear(4 | 8 | 1, 0));
    }

    #[test]
    fn sdr_prefers_linear_dmabuf_only_for_shared_capture() {
        for shared in [true, false] {
            let transports: Vec<_> =
                format_objects(CaptureMode::Sdr, shared, &Modifiers::default())
                    .into_iter()
                    .map(|offer| {
                        let spa::pod::Value::Object(obj) = offer else {
                            panic!("expected SPA format object");
                        };
                        obj.properties.iter().any(|p| {
                            p.key == spa::param::format::FormatProperties::VideoModifier.as_raw()
                        })
                    })
                    .collect();
            assert_eq!(transports, [shared, !shared]);
        }
    }

    #[test]
    fn sdr_lists_bgrx_as_an_alternative_in_both_offers() {
        let offers = format_objects(CaptureMode::Sdr, false, &Modifiers::default());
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

    fn spa_accepts(source: &spa::pod::Value, offer: &spa::pod::Value) -> bool {
        use spa::pod::Pod;
        let source = serialize(source);
        let advertised = serialize(offer);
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
        code >= 0 && !result.is_null()
    }

    #[test]
    fn spa_requires_hdr_source_metadata_and_dma_buf() {
        use spa::param::format::FormatProperties as Key;
        use spa::pod::Value;
        let offer = format_objects(CaptureMode::Hdr, true, &Modifiers::default()).remove(0);
        let Value::Object(mut source) = offer.clone() else {
            unreachable!()
        };
        for prop in &mut source.properties {
            if prop.key == Key::VideoModifier.as_raw() {
                prop.value = Value::Long(0);
                prop.flags = spa::pod::PropertyFlags::MANDATORY;
            }
        }
        assert!(spa_accepts(&Value::Object(source.clone()), &offer));
        for key in [
            Key::VideoModifier,
            Key::VideoColorPrimaries,
            Key::VideoTransferFunction,
        ] {
            let mut missing = source.clone();
            missing.properties.retain(|p| p.key != key.as_raw());
            assert!(!spa_accepts(&Value::Object(missing), &offer));
        }
        for prop in &mut source.properties {
            if prop.key == Key::VideoTransferFunction.as_raw() {
                prop.value = Value::Id(spa::utils::Id(spa::sys::SPA_VIDEO_TRANSFER_SRGB));
            }
        }
        assert!(!spa_accepts(&Value::Object(source), &offer));
    }

    #[test]
    fn mixed_request_uses_only_the_negotiated_color_mode() {
        let mixed = FormatRequest::HdrOrSdr;
        assert_eq!(mixed.modes(), &[CaptureMode::Hdr, CaptureMode::Sdr]);
        let mut info = spa::param::video::VideoInfoRaw::new();
        info.set_format(VideoFormat::BGRx);
        assert_eq!(mixed.negotiated(&info, None), Some(CaptureMode::Sdr));
        info.set_color_range(spa::sys::SPA_VIDEO_COLOR_RANGE_16_235);
        assert_eq!(mixed.negotiated(&info, Some(0)), None);
        info.set_color_range(spa::sys::SPA_VIDEO_COLOR_RANGE_0_255);
        info.set_transfer_function(SPA_VIDEO_TRANSFER_SMPTE2084);
        assert_eq!(mixed.negotiated(&info, Some(0)), None);
        info.set_format(VideoFormat::xBGR_210LE);
        assert_eq!(mixed.negotiated(&info, Some(0)), None);
        info.set_color_primaries(spa::sys::SPA_VIDEO_COLOR_PRIMARIES_BT2020);
        assert_eq!(mixed.negotiated(&info, None), None);
        assert_eq!(mixed.negotiated(&info, Some(0)), Some(CaptureMode::Hdr));
        assert_eq!(
            FormatRequest::Exact(CaptureMode::Sdr).negotiated(&info, Some(0)),
            None
        );
        info.set_color_range(spa::sys::SPA_VIDEO_COLOR_RANGE_16_235);
        assert_eq!(mixed.negotiated(&info, Some(0)), None);
    }

    #[test]
    fn spa_accepts_a_bgrx_only_source_for_both_sdr_transports() {
        use spa::param::format::FormatProperties;
        use spa::pod::Value;
        for offer in format_objects(CaptureMode::Sdr, false, &Modifiers::default()) {
            let Value::Object(mut source) = offer.clone() else {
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
            assert!(
                spa_accepts(&Value::Object(source), &offer),
                "BGRx negotiation failed"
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
            FormatRequest::attempts(Some(HdrCaptureEncoding::PqBt2020)),
            &[
                FormatRequest::Exact(CaptureMode::Hdr),
                FormatRequest::Exact(CaptureMode::Sdr)
            ]
        );
        assert_eq!(
            FormatRequest::attempts(None),
            &[FormatRequest::Exact(CaptureMode::Sdr)]
        );
        assert_eq!(
            FormatRequest::attempts(Some(HdrCaptureEncoding::Unspecified)),
            &[FormatRequest::HdrOrSdr]
        );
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
