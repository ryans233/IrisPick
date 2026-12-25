use std::time::Duration;

use egui::Context;
use iris_core::color::ToneMapSettings;
use iris_core::frame::CapturedFrame;
use iris_core::geometry::{RectF, RectI};
use iris_core::render::{CanvasInfo, CompositeOp};
use iris_render_api::{OverlayRenderer, RendererHost, RendererInit};
use winit::event::WindowEvent;
use winit::window::Window;

use crate::{D3d11Canvas, D3d11Device, D3d11Surface, D3d11Ui, SurfaceMode};

/// D3D11 device + swapchain + canvas + egui layer for one overlay.
pub struct D3d11Renderer {
    device: D3d11Device,
    surface: D3d11Surface,
    canvas: D3d11Canvas,
    ui: D3d11Ui,
    state: egui_winit::State,
    ctx: egui::Context,
    size: (u32, u32),
}

impl D3d11Renderer {
    pub fn new(init: &RendererInit, device: Option<D3d11Device>) -> Result<Self, String> {
        let started = std::time::Instant::now();
        let hwnd = init
            .window_handle
            .ok_or_else(|| "no native window handle".to_string())?;
        let size = (init.size.0.max(1), init.size.1.max(1));
        let device = match device {
            // Retained by the host warm cache; may be lost while parked, in
            // which case the host retries with a fresh device.
            Some(device) => device,
            None => D3d11Device::new(init.adapter_luid)?,
        };
        // The overlay is a fullscreen always-on-top window; keep it on the
        // BitBlt model so DWM never promotes it to an independent-flip scanout
        // (which switches the monitor into/out of VRR and visibly hitches).
        let surface = D3d11Surface::new(&device, hwnd, size.0, size.1, SurfaceMode::Composited)?;
        let mut canvas = D3d11Canvas::new(&device)?;
        canvas.set_size(size.0, size.1)?;
        let mut ui = D3d11Ui::new(&device)?;
        ui.resize(&device, size.0, size.1)?;
        let ctx = egui::Context::default();
        iris_fonts::install(&ctx);
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            init.window.as_ref(),
            Some(init.scale),
            None,
            None,
        );
        log::info!("d3d11 overlay init: {} ms", started.elapsed().as_millis());
        Ok(Self {
            device,
            surface,
            canvas,
            ui,
            state,
            ctx,
            size,
        })
    }

    /// COM handle to the shared device; the host caches it across overlays.
    pub fn device_handle(&self) -> D3d11Device {
        self.device.clone_handle()
    }
}

impl OverlayRenderer for D3d11Renderer {
    fn egui_ctx(&self) -> &Context {
        &self.ctx
    }

    fn on_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        self.state.on_window_event(window, event).consumed
    }

    fn frame_size(&self) -> (u32, u32) {
        self.canvas.frame_size()
    }

    fn frame(&self) -> Option<CanvasInfo> {
        self.canvas.frame()
    }

    fn tone(&self) -> &ToneMapSettings {
        self.canvas.tone()
    }

    fn upload_frame(&mut self, frame: &mut CapturedFrame) -> Result<(), String> {
        self.canvas.upload_frame(frame)?;
        self.canvas
            .set_tone(iris_core::color::load_app_tonemap(&frame.color_state))
    }

    fn set_tone(&mut self, tone: ToneMapSettings) -> Result<(), String> {
        self.canvas.set_tone(tone)
    }

    fn rebuild(&mut self, ops: &[CompositeOp]) -> Result<(), String> {
        self.canvas.rebuild(ops.to_vec())
    }

    fn preview_effect(&mut self, op: Option<&CompositeOp>) {
        if let Err(err) = self.canvas.preview_effect(op) {
            log::warn!("d3d11 effect preview: {err}");
        }
    }

    fn clear_resources(&mut self) {
        self.canvas.clear_resources();
    }

    fn release_source(&mut self) {
        self.canvas.release_source();
    }

    fn read_crop(&self, rect: RectI) -> Result<Vec<u8>, String> {
        self.canvas.read_crop(rect)
    }

    fn read_base_crop(&self, rect: RectI) -> Result<(RectI, Vec<u8>), String> {
        self.canvas.read_base_crop(rect)
    }

    fn render_ui(&mut self, window: &Window, build: &mut dyn FnMut(&Context)) -> Duration {
        let raw = self.state.take_egui_input(window);
        self.ctx.begin_pass(raw);
        build(&self.ctx);
        let mut output = self.ctx.end_pass();
        let delay = output
            .viewport_output
            .values()
            .fold(Duration::from_secs(3600), |d, v| d.min(v.repaint_delay));
        self.state
            .handle_platform_output(window, std::mem::take(&mut output.platform_output));
        let scale = window.scale_factor() as f32;
        let points = egui::vec2(self.size.0 as f32 / scale, self.size.1 as f32 / scale);
        let device = self.device.clone_handle();
        if let Err(err) = self.ui.render(&device, &self.ctx, output, points) {
            log::error!("d3d11 egui render: {err}");
        }
        delay
    }

    fn render(&mut self, selection: Option<RectF>) -> Result<bool, String> {
        self.canvas.render(&self.surface, selection, self.ui.view())
    }

    fn trim(&mut self) {
        let _ = self.surface.resize(&self.device, 1, 1);
        let _ = self.ui.resize(&self.device, 1, 1);
        self.canvas.trim();
        self.size = (1, 1);
    }

    fn restore(&mut self) -> Result<(), String> {
        let (w, h) = self.canvas.frame_size();
        let (w, h) = (w.max(1), h.max(1));
        self.surface.resize(&self.device, w, h)?;
        self.ui.resize(&self.device, w, h)?;
        self.canvas.set_size(w, h)?;
        self.size = (w, h);
        Ok(())
    }

    fn poll(&self) {}
}

/// Retained-device TTL after park expiry, the same tier as wgpu's
/// `wgpu_keep_gpu` cache: covers repeat screenshots while bounding idle cost
/// to one device. The working set is ~17 MB, but the driver commits
/// per-device VRAM for it (measured ~243 MB dedicated on an AMD RX 9070 XT);
/// everything drops to zero at expiry when `IRISPICK_D3D11_KEEP_GPU=0`.
const GPU_CACHE_TTL: Duration = Duration::from_secs(300);

struct Cached {
    monitor: isize,
    luid: u64,
    device: D3d11Device,
}

/// Retains one D3D11 device per monitor/adapter across overlays, mirroring the
/// wgpu host's warm cache. The swapchain, canvas and egui layer stay
/// per-overlay; skipping the ~30 ms device creation cuts every cold open.
pub struct D3d11Host {
    cache_enabled: bool,
    cached: Option<Cached>,
    deadline: Option<std::time::Instant>,
}

impl D3d11Host {
    /// `cache_enabled` is `IRISPICK_D3D11_KEEP_GPU` (default on); false
    /// restores the drop-on-park-expiry behaviour with no retained device.
    pub fn new(cache_enabled: bool) -> Self {
        Self {
            cache_enabled,
            cached: None,
            deadline: None,
        }
    }
}

impl RendererHost for D3d11Host {
    fn create(&mut self, init: RendererInit) -> Result<Box<dyn OverlayRenderer>, String> {
        let monitor = init.monitor_handle;
        let luid = init.adapter_luid;
        let cached = if self.cache_enabled {
            self.cached.take()
        } else {
            None
        };
        let retained = cached
            .as_ref()
            .is_some_and(|cached| cached.monitor == monitor && cached.luid == luid);
        let device = retained.then(|| cached.as_ref().expect("just checked").device.clone_handle());
        log::info!("d3d11 host: reused_device={retained} (monitor 0x{monitor:x})");
        let renderer = match D3d11Renderer::new(&init, device) {
            Ok(renderer) => renderer,
            // A retained device can be lost while parked; retry once with a
            // fresh device before failing the shot.
            Err(err) if retained => {
                log::warn!("d3d11 host: retained device failed ({err}); recreating");
                D3d11Renderer::new(&init, None)?
            }
            Err(err) => return Err(err),
        };
        if self.cache_enabled {
            self.cached = Some(Cached {
                monitor,
                luid,
                device: renderer.device_handle(),
            });
        }
        Ok(Box::new(renderer))
    }

    fn adopt(&mut self, monitor_handle: isize) {
        if !self.cache_enabled {
            return;
        }
        if self
            .cached
            .as_ref()
            .is_some_and(|cached| cached.monitor == monitor_handle)
        {
            self.deadline = Some(std::time::Instant::now() + GPU_CACHE_TTL);
        }
    }

    fn cache_deadline(&self) -> Option<std::time::Instant> {
        self.deadline
    }

    fn retains_device(&self) -> bool {
        self.cache_enabled && self.cached.is_some()
    }

    fn expire(&mut self) {
        self.cached = None;
        self.deadline = None;
    }
}
