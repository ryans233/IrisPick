//! Direct Wayland capture protocols (ext-image-copy-capture and wlr-screencopy).

use std::os::fd::AsFd;
#[cfg(feature = "wgpu-backend")]
use std::os::fd::AsRawFd;
#[cfg(feature = "wgpu-backend")]
use std::sync::Arc;
use std::time::Instant;

#[cfg(feature = "wgpu-backend")]
use iris_core::color::ColorState;
#[cfg(feature = "wgpu-backend")]
use iris_core::frame::HdrCaptureEncoding;
use iris_core::frame::{CapturedFrame, MonitorInfo};
use iris_platform::CaptureError;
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
use crate::gpu::{AllocatedDmabuf, DmabufOffer};
use crate::wayland::{dispatch_before, registry_queue_init, roundtrip};

#[cfg(feature = "wgpu-backend")]
use super::buffers::wait_dmabuf;
use super::buffers::{ShmSlot, bgra_frame, convert_shm_to_bgra8, format_priority, pick_shm_format};
use super::{AllocatorSlot, WaylandCaptureCache};
#[cfg(feature = "wgpu-backend")]
use super::{DMABUF_TIMEOUT, ensure_allocator, parse_dev_t, parse_modifiers, requested_encoding};

// ---------------------------------------------------------------------------
// Shared output lookup state
// ---------------------------------------------------------------------------

pub(super) struct OutputInfo {
    global_name: u32,
    output: WlOutput,
    name: Option<String>,
    transform: Transform,
}

pub(super) fn find_target_output(outputs: &[OutputInfo], target: &MonitorInfo) -> Option<WlOutput> {
    outputs
        .iter()
        .find(|entry| output_matches(entry.name.as_deref(), entry.global_name, target))
        .map(|entry| entry.output.clone())
}

pub(super) fn output_matches(name: Option<&str>, global_name: u32, target: &MonitorInfo) -> bool {
    // Reconnecting the same connector creates a new global. Re-enumerate
    // instead of reusing a stale output object with the same name.
    global_name as isize == target.native_handle
        && name.is_none_or(|name| name == target.device_name)
}

pub(super) fn discovery_error(stage: &str, err: String, deadline: Instant) -> CaptureError {
    if Instant::now() >= deadline {
        CaptureError::Timeout
    } else {
        CaptureError::Backend(format!("{stage}: {err}"))
    }
}

// ---------------------------------------------------------------------------
// Tier 1: ext-image-copy-capture-v1 + ext-image-capture-source-v1
// ---------------------------------------------------------------------------

pub(super) struct ExtState {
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
pub(super) fn try_ext_dmabuf_capture(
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
pub(super) fn captured_dmabuf(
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
pub(super) struct ExtConn {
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

pub(super) fn capture_ext_image_copy(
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
pub(super) struct WlrBufferOffer {
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

#[cfg(feature = "wgpu-backend")]
#[derive(Clone, Copy)]
pub(super) struct WlrDmabufOffer {
    format: u32,
    width: u32,
    height: u32,
}

pub(super) struct WlrState {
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
pub(super) fn try_wlr_dmabuf_capture(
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

pub(super) struct WlrConn {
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

pub(super) fn capture_wlr_screencopy(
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
