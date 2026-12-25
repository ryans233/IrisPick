//! Generic wgpu egui-only window (about, settings, tool panels).

use std::sync::Arc;
use std::time::{Duration, Instant};

use iris_render_api::{SimpleUi, SimpleWindow, SimpleWindowHost, SimpleWindowOptions};
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId, WindowLevel};

use crate::gpu::{self, GpuContext};

pub struct WgpuSimpleWindow {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: GpuContext,
    ctx: egui::Context,
    state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    content: Box<dyn SimpleUi>,
    close_on_escape: bool,
    close_requested: bool,
    deadline: Option<Instant>,
}

impl WgpuSimpleWindow {
    pub fn new(
        event_loop: &ActiveEventLoop,
        options: SimpleWindowOptions,
        gpu: Option<GpuContext>,
        content: Box<dyn SimpleUi>,
    ) -> Result<Self, String> {
        let mut attrs = Window::default_attributes()
            .with_title(&options.title)
            .with_inner_size(PhysicalSize::new(options.size.0, options.size.1))
            .with_resizable(options.resizable)
            .with_decorations(options.decorations)
            .with_visible(options.visible);
        if options.always_on_top {
            attrs = attrs.with_window_level(WindowLevel::AlwaysOnTop);
        }
        if let Some(position) = options.position {
            attrs = attrs.with_position(position);
        }
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|e| format!("create_window: {e}"))?,
        );

        let instance = gpu::instance();
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("create_surface: {e}"))?;
        let gpu = match gpu {
            Some(gpu) if gpu.adapter.is_surface_supported(&surface) => gpu,
            _ => GpuContext::for_surface(&instance, &surface)?,
        };

        let caps = surface.get_capabilities(&gpu.adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface has no formats".to_string())?;
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 1,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
        };
        surface.configure(&gpu.device, &config);

        let ctx = egui::Context::default();
        iris_fonts::install(&ctx);
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(gpu.device.limits().max_texture_dimension_2d as usize),
        );
        let renderer =
            egui_wgpu::Renderer::new(&gpu.device, format, egui_wgpu::RendererOptions::default());

        Ok(Self {
            window,
            surface,
            config,
            gpu,
            ctx,
            state,
            renderer,
            content,
            close_on_escape: options.close_on_escape,
            close_requested: false,
            deadline: None,
        })
    }

    pub fn gpu(&self) -> GpuContext {
        self.gpu.clone()
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    pub fn window_id(&self) -> WindowId {
        self.window.id()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Returns `true` when the window should be dropped.
    pub fn handle_event(&mut self, event_loop: &ActiveEventLoop, event: &WindowEvent) -> bool {
        self.content.on_window_event(&self.window, event);
        let response = self.state.on_window_event(&self.window, event);
        // egui-winit reports which raw events (hover, focus, clicks, text)
        // need a new frame; without this an idle window only redraws when
        // someone else schedules a repaint.
        if response.repaint {
            self.window.request_redraw();
        }
        match event {
            WindowEvent::CloseRequested => {
                if !self.content.allow_close() {
                    self.window.request_redraw();
                    return false;
                }
                return true;
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.close_on_escape
                    && event.state == ElementState::Pressed
                    && matches!(event.logical_key, Key::Named(NamedKey::Escape))
                {
                    return true;
                }
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    self.config.width = size.width;
                    self.config.height = size.height;
                    self.surface.configure(&self.gpu.device, &self.config);
                }
            }
            WindowEvent::RedrawRequested => {
                let delay = self.render();
                if self.close_requested {
                    return true;
                }
                let now = Instant::now();
                if delay.is_zero() {
                    self.deadline = None;
                    self.window.request_redraw();
                } else {
                    let deadline = now + delay;
                    self.deadline = Some(deadline);
                    event_loop
                        .set_control_flow(winit::event_loop::ControlFlow::WaitUntil(deadline));
                }
            }
            _ => {}
        }
        false
    }

    fn render(&mut self) -> Duration {
        let raw = self.state.take_egui_input(&self.window);
        let (mut output, close) = self.content.show(&self.ctx, raw);
        if close {
            self.close_requested = true;
        }
        self.state
            .handle_platform_output(&self.window, output.platform_output);
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&self.gpu.device, &self.gpu.queue, *id, delta);
            }
        }

        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point: output.pixels_per_point,
        };

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.gpu.device, &self.config);
                output.textures_delta.clear();
                return Duration::ZERO;
            }
            // A just-ordered-in window needs a couple of runloop ticks
            // before CAMetalLayer vends a drawable; retry at frame cadence
            // so a reveal lands within ~2 frames instead of ~300 ms.
            wgpu::CurrentSurfaceTexture::Occluded => {
                output.textures_delta.clear();
                return Duration::from_millis(16);
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                output.textures_delta.clear();
                return Duration::from_millis(100);
            }
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Validation => {
                self.close_requested = true;
                output.textures_delta.clear();
                return Duration::ZERO;
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("about"),
            });
        let buffers = self.renderer.update_buffers(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &jobs,
            &screen,
        );
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("about"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.012,
                            g: 0.012,
                            b: 0.014,
                            a: 1.0,
                        }),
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
        self.gpu
            .queue
            .submit(buffers.into_iter().chain(std::iter::once(encoder.finish())));
        self.gpu.queue.present(frame);

        for id in output.textures_delta.free.drain() {
            self.renderer.free_texture(&id);
        }
        let mut delay = Duration::from_secs(3600);
        for viewport in output.viewport_output.values() {
            delay = delay.min(viewport.repaint_delay);
        }
        output.textures_delta.clear();
        delay
    }
}

impl SimpleWindow for WgpuSimpleWindow {
    fn window(&self) -> &Window {
        &self.window
    }

    fn window_id(&self) -> WindowId {
        self.window.id()
    }

    fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn paint_once(&mut self) {
        let _ = self.render();
    }

    fn handle_event(&mut self, event_loop: &ActiveEventLoop, event: &WindowEvent) -> bool {
        WgpuSimpleWindow::handle_event(self, event_loop, event)
    }
}

/// Backend factory for wgpu simple windows. One adapter/device is reused for
/// every simple window; each window still owns its surface and egui renderer.
pub struct WgpuWindowHost {
    gpu: Option<GpuContext>,
}

impl WgpuWindowHost {
    pub fn new() -> Self {
        Self { gpu: None }
    }
}

impl Default for WgpuWindowHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SimpleWindowHost for WgpuWindowHost {
    fn create(
        &mut self,
        event_loop: &ActiveEventLoop,
        options: SimpleWindowOptions,
        content: Box<dyn SimpleUi>,
    ) -> Result<Box<dyn SimpleWindow>, String> {
        let window = WgpuSimpleWindow::new(event_loop, options, self.gpu.clone(), content)?;
        self.gpu = Some(window.gpu());
        Ok(Box::new(window))
    }
}
