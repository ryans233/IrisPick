use std::sync::Arc;
use std::time::Duration;

use egui::Context;
use iris_core::color::ToneMapSettings;
use iris_core::frame::CapturedFrame;
use iris_core::geometry::{RectF, RectI};
use iris_core::render::{CanvasInfo, CompositeOp};
use iris_gpu_api::SharedTextureImporter;
use iris_render_api::{OverlayRenderer, RendererInit};
use winit::event::WindowEvent;
use winit::window::Window;

use crate::canvas::CanvasHost;
use crate::gpu::GpuContext;
use crate::hud::Hud;

pub struct WgpuRenderer {
    surface: wgpu::Surface<'static>,
    gpu: GpuContext,
    canvas: CanvasHost,
    frame_info: Option<CanvasInfo>,
    hud: Hud,
}

impl WgpuRenderer {
    pub fn new(
        init: RendererInit,
        gpu: Option<GpuContext>,
        adapter: Option<wgpu::Adapter>,
        importer: Arc<dyn SharedTextureImporter>,
    ) -> Result<Self, String> {
        let instance = crate::gpu::instance_with_display(init.display_handle);
        let surface = instance
            .create_surface(init.window.clone())
            .map_err(|e| format!("create_surface: {e}"))?;
        let gpu = match gpu {
            Some(gpu) => gpu,
            None => GpuContext::for_surface_with_adapter(&instance, &surface, adapter)?,
        };
        let hud = Hud::new(&gpu, &init.window, init.size, init.scale);
        let canvas = CanvasHost::new(
            &gpu,
            &surface,
            init.size,
            &init.color_state,
            hud.view(),
            importer,
        )?;
        Ok(Self {
            surface,
            gpu,
            canvas,
            frame_info: None,
            hud,
        })
    }

    pub fn gpu(&self) -> &GpuContext {
        &self.gpu
    }

    pub fn adapter(&self) -> wgpu::Adapter {
        self.gpu.adapter.clone()
    }
}

impl OverlayRenderer for WgpuRenderer {
    fn egui_ctx(&self) -> &Context {
        &self.hud.ctx
    }

    fn on_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        self.hud.on_event(window, event)
    }

    fn frame_size(&self) -> (u32, u32) {
        self.canvas.frame_size()
    }

    fn frame(&self) -> Option<CanvasInfo> {
        self.frame_info
    }

    fn tone(&self) -> &ToneMapSettings {
        self.canvas.tone()
    }

    fn upload_frame(&mut self, frame: &mut CapturedFrame) -> Result<(), String> {
        self.canvas.upload_frame(&self.gpu, frame)?;
        self.frame_info = Some(CanvasInfo {
            width: frame.width,
            height: frame.height,
            hdr: frame.format.is_hdr(),
        });
        Ok(())
    }

    fn set_tone(&mut self, tone: ToneMapSettings) -> Result<(), String> {
        self.canvas.set_tone(&self.gpu, tone)
    }

    fn rebuild(&mut self, ops: &[CompositeOp]) -> Result<(), String> {
        self.canvas.rebuild(&self.gpu, ops)
    }

    fn preview_effect(&mut self, op: Option<&CompositeOp>) {
        if let Err(err) = self.canvas.preview_effect(&self.gpu, op) {
            log::warn!("wgpu effect preview: {err}");
        }
    }

    fn clear_resources(&mut self) {
        self.canvas.clear_resources();
    }

    fn release_source(&mut self) {
        self.canvas.release_hdr_source();
        self.frame_info = None;
    }

    fn prewarm_effects(&mut self) {
        self.canvas.prewarm_effects(&self.gpu);
    }

    fn read_crop(&self, rect: RectI) -> Result<Vec<u8>, String> {
        self.canvas.read_crop(&self.gpu, rect)
    }

    fn read_base_crop(&self, rect: RectI) -> Result<(RectI, Vec<u8>), String> {
        self.canvas.read_base_crop(&self.gpu, rect)
    }

    fn read_preview(&self, max_dimension: u32) -> Result<(u32, u32, Vec<u8>), String> {
        self.canvas.read_preview(&self.gpu, max_dimension)
    }

    fn render_ui(&mut self, window: &Window, build: &mut dyn FnMut(&Context)) -> Duration {
        self.hud.render(&self.gpu, window, |ctx| build(ctx))
    }

    fn render(&mut self, selection: Option<RectF>) -> Result<bool, String> {
        self.canvas.render(&self.gpu, &self.surface, selection)
    }

    fn trim(&mut self) {
        let mut small = self.canvas.config.clone();
        small.width = 1;
        small.height = 1;
        self.surface.configure(&self.gpu.device, &small);
        let view = self.hud.release_target(&self.gpu);
        self.canvas.rebind_ui(&self.gpu, view);
        let _ = self.gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    fn restore(&mut self) -> Result<(), String> {
        self.surface
            .configure(&self.gpu.device, &self.canvas.config);
        let view = self.hud.restore_target(&self.gpu);
        self.canvas.rebind_ui(&self.gpu, view);
        Ok(())
    }

    fn poll(&self) {
        let _ = self.gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }
}
