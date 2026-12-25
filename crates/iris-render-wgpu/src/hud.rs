//! egui layer: SDR UI rendered to an offscreen `Rgba8Unorm` texture, then
//! composited over the HDR canvas by [`crate::canvas::CanvasHost`].

use winit::event::WindowEvent;
use winit::window::Window;

use crate::gpu::GpuContext;

pub struct Hud {
    pub ctx: egui::Context,
    pub(crate) state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    _tex: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

impl Hud {
    fn make_target(gpu: &GpuContext, size: (u32, u32)) -> (wgpu::Texture, wgpu::TextureView) {
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("egui"),
            size: wgpu::Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        (tex, view)
    }

    pub fn new(gpu: &GpuContext, window: &Window, size: (u32, u32), pixels_per_point: f32) -> Self {
        let started = std::time::Instant::now();
        let ctx = egui::Context::default();
        iris_fonts::install(&ctx);
        let t_ctx = started.elapsed();
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            window,
            Some(pixels_per_point),
            None,
            None,
        );
        let t_state = started.elapsed();
        let renderer = egui_wgpu::Renderer::new(
            &gpu.device,
            wgpu::TextureFormat::Rgba8Unorm,
            egui_wgpu::RendererOptions::default(),
        );
        let t_renderer = started.elapsed();
        let (tex, view) = Self::make_target(gpu, size);
        log::info!(
            "hud init: ctx={} ms state={} ms renderer={} ms texture={} ms total={} ms",
            t_ctx.as_millis(),
            (t_state - t_ctx).as_millis(),
            (t_renderer - t_state).as_millis(),
            (started.elapsed() - t_renderer).as_millis(),
            started.elapsed().as_millis()
        );

        Self {
            ctx,
            state,
            renderer,
            _tex: tex,
            view,
            size,
        }
    }

    /// Replace the full-size UI target with a 1×1 texture, releasing its
    /// framebuffer allocation while the overlay is parked.
    pub fn release_target(&mut self, gpu: &GpuContext) -> &wgpu::TextureView {
        let (tex, view) = Self::make_target(gpu, (1, 1));
        self._tex = tex;
        self.view = view;
        &self.view
    }

    /// Recreate the full-size UI target for a warm restart.
    pub fn restore_target(&mut self, gpu: &GpuContext) -> &wgpu::TextureView {
        let (tex, view) = Self::make_target(gpu, self.size);
        self._tex = tex;
        self.view = view;
        &self.view
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    pub fn on_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        self.state.on_window_event(window, event).consumed
    }

    /// Run the UI and render it into the offscreen texture.
    pub fn render(
        &mut self,
        gpu: &GpuContext,
        window: &Window,
        build: impl FnOnce(&egui::Context),
    ) -> std::time::Duration {
        let raw = self.state.take_egui_input(window);
        self.ctx.begin_pass(raw);
        build(&self.ctx);
        let output = self.ctx.end_pass();
        self.render_output(gpu, window, output)
    }

    pub(crate) fn render_output(
        &mut self,
        gpu: &GpuContext,
        window: &Window,
        mut output: egui::FullOutput,
    ) -> std::time::Duration {
        let mut delay = std::time::Duration::from_secs(3600);
        for viewport in output.viewport_output.values() {
            delay = delay.min(viewport.repaint_delay);
        }
        self.state
            .handle_platform_output(window, output.platform_output);

        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
        }

        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.size.0.max(1), self.size.1.max(1)],
            pixels_per_point: output.pixels_per_point,
        };
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("egui"),
            });
        let buffers =
            self.renderer
                .update_buffers(&gpu.device, &gpu.queue, &mut encoder, &jobs, &screen);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut pass: wgpu::RenderPass<'static> = pass.forget_lifetime();
            self.renderer.render(&mut pass, &jobs, &screen);
        }
        gpu.queue
            .submit(buffers.into_iter().chain(std::iter::once(encoder.finish())));
        for id in output.textures_delta.free.drain() {
            self.renderer.free_texture(&id);
        }
        output.textures_delta.clear();
        delay
    }
}
