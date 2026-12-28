//! Native PipeWire consumer for HDR `xdg-desktop-portal` ScreenCast streams.
//!
//! GStreamer's `pipewiresrc` only negotiates SDR BGRx/BGRA buffers, so GNOME's
//! PQ/BT.2020 formats (`xBGR_210LE`) are unreachable through `gst-launch`.
//! This module connects directly to the portal's PipeWire remote, requests
//! `xBGR_210LE` DMA-BUF frames (linear modifier) with BT.2020 primaries + PQ
//! transfer, and converts the first frame into linear scRGB FP16 for the
//! shared tone-map pipeline. Mutter's shared-memory ScreenCast path ignores
//! the negotiated format and writes 8-bit ARGB32, so DMA-BUF is required.

use std::cell::RefCell;
use std::io::Cursor;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::time::Duration;

use half::f16;
use iris_core::frame::{CapturedFrame, FrameFormat, MonitorInfo};
use pipewire as pw;
use pw::spa;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
const SCRGB_NITS_PER_UNIT: f32 = 80.0;
const PQ_MAX_NITS: f32 = 10_000.0;

#[derive(Clone, Copy)]
struct FormatInfo {
    width: u32,
    height: u32,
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

/// Capture one HDR frame from a portal ScreenCast PipeWire node.
pub(crate) fn capture_hdr_frame(
    fd: OwnedFd,
    node_id: u32,
    monitor: &MonitorInfo,
) -> Result<CapturedFrame, String> {
    let format = capture_raw_frame(fd, node_id, CAPTURE_TIMEOUT)?;
    let bytes = pq_xbgr210_to_scrgb_f16(&format.data, format.width, format.height, format.stride)?;
    let stride = format.width as usize * 8;
    let color_state = monitor
        .hdr
        .filter(|h| h.pq_bt2020)
        .map(|h| h.color_state())
        .unwrap_or_else(|| FrameFormat::Rgba16FloatScRgb.default_color_state());
    Ok(CapturedFrame {
        width: format.width,
        height: format.height,
        stride,
        format: FrameFormat::Rgba16FloatScRgb,
        bytes: bytes.into(),
        shared: None,
        monitor: monitor.clone(),
        color_state,
    })
}

fn capture_raw_frame(fd: OwnedFd, node_id: u32, timeout: Duration) -> Result<RawFrame, String> {
    pw::init();
    let mainloop =
        pw::main_loop::MainLoopRc::new(None).map_err(|e| format!("PipeWire loop: {e}"))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|e| format!("PipeWire context: {e}"))?;
    let core = context
        .connect_fd_rc(fd, None)
        .map_err(|e| format!("PipeWire connect_fd: {e}"))?;
    let stream = pw::stream::StreamRc::new(
        core,
        "irispick-hdr-capture",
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
                log::debug!(
                    "PipeWire HDR negotiated format={:?} {}x{} primaries={} transfer={} modifier=0x{modifier:016x}",
                    format,
                    size.width,
                    size.height,
                    primaries,
                    transfer
                );
                let expected_primaries = pw::spa::sys::SPA_VIDEO_COLOR_PRIMARIES_BT2020;
                let expected_transfer = pw::spa::sys::SPA_VIDEO_TRANSFER_SMPTE2084;
                if format != spa::param::video::VideoFormat::xBGR_210LE
                    || primaries != expected_primaries
                    || transfer != expected_transfer
                    || modifier != 0
                {
                    let mut st = state_param.borrow_mut();
                    if !st.done {
                        st.error = Some(format!(
                            "unexpected PipeWire HDR format {format:?} primaries={primaries} transfer={transfer} modifier=0x{modifier:016x}"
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
                        st.error = Some("PipeWire HDR format has zero size".into());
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
                    });
                }
            })
            .process(move |stream, _| {
                let quit = process_frame(stream, &state_process);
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
            st.error = Some(format!("PipeWire HDR capture timed out after {timeout:?}"));
            st.done = true;
            drop(st);
            timer_ml.quit();
        }
    });
    timer
        .update_timer(Some(timeout), None)
        .into_result()
        .map_err(|e| format!("PipeWire capture timer: {e:?}"))?;

    let params_obj = format_object();
    let values: Vec<u8> =
        pw::spa::pod::serialize::PodSerializer::serialize(Cursor::new(Vec::new()), &params_obj)
            .map_err(|e| format!("serialize PipeWire format: {e}"))?
            .0
            .into_inner();
    let pod = spa::pod::Pod::from_bytes(&values)
        .ok_or_else(|| "invalid serialized PipeWire format".to_string())?;
    let mut params = [pod];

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
        .ok_or_else(|| "PipeWire HDR stream produced no frame".to_string())?;
    drop(st);
    Ok(raw)
}

fn format_object() -> pw::spa::pod::Value {
    let primaries = pw::spa::pod::Value::Id(spa::utils::Id(
        pw::spa::sys::SPA_VIDEO_COLOR_PRIMARIES_BT2020,
    ));
    let transfer =
        pw::spa::pod::Value::Id(spa::utils::Id(pw::spa::sys::SPA_VIDEO_TRANSFER_SMPTE2084));
    let modifier = spa::pod::Property {
        key: spa::param::format::FormatProperties::VideoModifier.as_raw(),
        flags: spa::pod::PropertyFlags::MANDATORY | spa::pod::PropertyFlags::DONT_FIXATE,
        value: spa::pod::Value::Choice(spa::pod::ChoiceValue::Long(spa::utils::Choice(
            spa::utils::ChoiceFlags::empty(),
            spa::utils::ChoiceEnum::Enum {
                default: 0,
                alternatives: vec![0],
            },
        ))),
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
            spa::param::video::VideoFormat::xBGR_210LE
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoColorPrimaries,
            primaries
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoTransferFunction,
            transfer
        ),
        modifier,
    );
    spa::pod::Value::Object(obj)
}

fn process_frame(stream: &pw::stream::Stream, state: &Rc<RefCell<CaptureState>>) -> bool {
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
    let datas = buffer.datas_mut();
    let Some(data) = datas.first_mut() else {
        let _ = format;
        return false;
    };
    let offset = data.chunk().offset() as usize;
    let stride = data.chunk().stride();
    let width = format.width as usize;
    let height = format.height as usize;
    let row_bytes = width * 4;
    let data_type = data.type_();
    let packed = if data_type == spa::buffer::DataType::DmaBuf {
        let fd = data.fd();
        let maxsize = data.as_raw().maxsize as usize;
        if maxsize == 0 {
            return fail(&mut st, "PipeWire HDR DMA-BUF has zero size");
        }
        let mapped = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                maxsize,
                libc::PROT_READ,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return fail(&mut st, "PipeWire HDR DMA-BUF mmap failed");
        }
        let bytes = unsafe { std::slice::from_raw_parts(mapped.cast::<u8>(), maxsize) };
        let result = pack_rows(bytes, offset, stride, width, height);
        unsafe {
            libc::munmap(mapped, maxsize);
        }
        match result {
            Ok(packed) => packed,
            Err(err) => return fail(&mut st, &err),
        }
    } else if data_type == spa::buffer::DataType::MemFd
        || data_type == spa::buffer::DataType::MemPtr
    {
        let Some(bytes) = data.data() else {
            return fail(&mut st, "PipeWire HDR buffer has no mapped data");
        };
        match pack_rows(bytes, offset, stride, width, height) {
            Ok(packed) => packed,
            Err(err) => return fail(&mut st, &err),
        }
    } else {
        return fail(&mut st, "unsupported PipeWire HDR buffer type");
    };
    drop(buffer);
    st.frame = Some(RawFrame {
        width: format.width,
        height: format.height,
        stride: row_bytes,
        data: packed,
    });
    st.done = true;
    true
}

fn pack_rows(
    bytes: &[u8],
    offset: usize,
    stride: i32,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    let Some(row_bytes) = width.checked_mul(4) else {
        return Err("PipeWire HDR row size overflow".into());
    };
    let src_stride = if stride == 0 {
        row_bytes
    } else {
        usize::try_from(stride.unsigned_abs()).unwrap_or(usize::MAX)
    };
    if src_stride < row_bytes {
        return Err(format!(
            "PipeWire HDR stride {stride} shorter than row {row_bytes}"
        ));
    }
    let Some(plen) = row_bytes.checked_mul(height) else {
        return Err("PipeWire HDR frame size overflow".into());
    };
    let Some(last_row_end) = offset
        .checked_add(src_stride.saturating_mul(height.saturating_sub(1)))
        .and_then(|v| v.checked_add(row_bytes))
    else {
        return Err("PipeWire HDR buffer offset overflow".into());
    };
    if last_row_end > bytes.len() {
        return Err(format!(
            "PipeWire HDR buffer too small: need {last_row_end}, have {}",
            bytes.len()
        ));
    }
    let mut packed = vec![0u8; plen];
    for y in 0..height {
        let src_y = if stride < 0 { height - 1 - y } else { y };
        let src_start = offset + src_y * src_stride;
        let dst_start = y * row_bytes;
        packed[dst_start..dst_start + row_bytes]
            .copy_from_slice(&bytes[src_start..src_start + row_bytes]);
    }
    Ok(packed)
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

/// Convert packed BT.2020/PQ `xBGR_210LE` pixels into linear scRGB RGBA16F.
fn pq_xbgr210_to_scrgb_f16(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: usize,
) -> Result<Vec<u8>, String> {
    let row_bytes = width as usize * 4;
    if width == 0 || height == 0 {
        return Err("PipeWire HDR frame has zero size".into());
    }
    if stride < row_bytes {
        return Err(format!(
            "PipeWire HDR stride {stride} shorter than row {row_bytes}"
        ));
    }
    let needed = stride
        .checked_mul((height as usize).saturating_sub(1))
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or_else(|| "PipeWire HDR frame size overflow".to_string())?;
    if raw.len() < needed {
        return Err(format!(
            "PipeWire HDR frame too small: need {needed}, have {}",
            raw.len()
        ));
    }

    let mut pq_lut = [0f32; 1024];
    for (code, slot) in pq_lut.iter_mut().enumerate() {
        *slot = pq_eotf(code as f32 / 1023.0);
    }

    let mut out = vec![0u8; width as usize * height as usize * 8];
    let scale = PQ_MAX_NITS / SCRGB_NITS_PER_UNIT;
    for y in 0..height as usize {
        let src_row = &raw[y * stride..y * stride + row_bytes];
        let dst_row = &mut out[y * width as usize * 8..(y + 1) * width as usize * 8];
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
            let a = f16::from_f32(1.0).to_le_bytes();
            px_out[0..2].copy_from_slice(&r);
            px_out[2..4].copy_from_slice(&g);
            px_out[4..6].copy_from_slice(&b);
            px_out[6..8].copy_from_slice(&a);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
