//! Generic wgpu egui-only window (about, settings, tool panels).

use std::sync::Arc;
use std::time::{Duration, Instant};

use iris_render_api::{SimpleUi, SimpleWindow, SimpleWindowHost, SimpleWindowOptions};
use winit::dpi::{LogicalSize, PhysicalSize, Size};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId, WindowLevel};

use crate::gpu::{self, GpuContext};

struct OpacityBlit {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

impl OpacityBlit {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32) -> Self {
        const WGSL: &str = r#"
struct OpacityUniform {
    opacity: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: OpacityUniform;

@vertex
fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(src_tex, vec2<i32>(pos.xy), 0);
    return c * params.opacity;
}
"#;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("simple-opacity-blit"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("simple-opacity-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("simple-opacity-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("simple-opacity-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("simple-opacity-uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (texture, view, bind_group) =
            Self::create_target(device, &bgl, &uniform, format, width, height);
        Self {
            bgl,
            pipeline,
            uniform,
            format,
            size: (width.max(1), height.max(1)),
            texture,
            view,
            bind_group,
        }
    }

    fn create_target(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("simple-opacity-src"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("simple-opacity-bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        (texture, view, bind_group)
    }

    fn ensure_target(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let next = (width.max(1), height.max(1));
        if self.size != next {
            let (texture, view, bind_group) = Self::create_target(
                device,
                &self.bgl,
                &self.uniform,
                self.format,
                next.0,
                next.1,
            );
            self.texture = texture;
            self.view = view;
            self.bind_group = bind_group;
            self.size = next;
        }
    }
}

pub struct WgpuSimpleWindow {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: GpuContext,
    ctx: egui::Context,
    state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
    opacity_blit: Option<OpacityBlit>,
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
        let requested_size: Size = if options.logical_size {
            LogicalSize::new(options.size.0, options.size.1).into()
        } else {
            PhysicalSize::new(options.size.0, options.size.1).into()
        };
        let mut attrs = Window::default_attributes()
            .with_title(&options.title)
            .with_inner_size(requested_size)
            .with_resizable(options.resizable)
            .with_decorations(options.decorations)
            .with_transparent(options.transparent)
            .with_visible(options.visible);
        #[cfg(target_os = "linux")]
        {
            use winit::platform::wayland::WindowAttributesExtWayland;
            let app_id = options
                .app_id
                .as_deref()
                .unwrap_or("io.github.irispick.IrisPick");
            attrs = attrs.with_name(app_id, "");
        }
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

        let instance = gpu::instance_with_display(Some(event_loop.owned_display_handle()));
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
        let alpha_mode = if options.transparent {
            [
                wgpu::CompositeAlphaMode::PreMultiplied,
                wgpu::CompositeAlphaMode::PostMultiplied,
                wgpu::CompositeAlphaMode::Inherit,
                wgpu::CompositeAlphaMode::Auto,
            ]
            .into_iter()
            .find(|mode| caps.alpha_modes.contains(mode))
            .or_else(|| caps.alpha_modes.first().copied())
            .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        } else if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 1,
            alpha_mode,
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
        let renderer = egui_wgpu::Renderer::new(
            &gpu.device,
            format,
            egui_wgpu::RendererOptions {
                dithering: options.dithering,
                ..Default::default()
            },
        );

        Ok(Self {
            window,
            surface,
            config,
            gpu,
            ctx,
            state,
            renderer,
            opacity_blit: None,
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
        // Winit's Wayland `request_inner_size` updates the client-side size
        // without emitting `WindowEvent::Resized`; keep the swapchain and
        // egui viewport in sync so zoom/resize frames do not render at the old
        // surface size with a stale screen rectangle.
        let inner = self.window.inner_size();
        if inner.width > 0
            && inner.height > 0
            && (self.config.width != inner.width || self.config.height != inner.height)
        {
            self.config.width = inner.width;
            self.config.height = inner.height;
            self.surface.configure(&self.gpu.device, &self.config);
        }
        let raw = self.state.take_egui_input(&self.window);
        let (mut output, close) = self.content.show(&self.ctx, raw);
        if close {
            self.close_requested = true;
        }
        let surface_opacity = self.content.surface_opacity().clamp(0.0, 1.0);
        let apply_software_opacity = surface_opacity < 0.999
            && self.config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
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
        let clear_color = wgpu::Color {
            r: 0.012,
            g: 0.012,
            b: 0.014,
            a: 1.0,
        };
        if apply_software_opacity {
            let blit = self.opacity_blit.get_or_insert_with(|| {
                OpacityBlit::new(
                    &self.gpu.device,
                    self.config.format,
                    self.config.width,
                    self.config.height,
                )
            });
            blit.ensure_target(&self.gpu.device, self.config.width, self.config.height);
            let params = [surface_opacity, 0.0_f32, 0.0, 0.0];
            self.gpu
                .queue
                .write_buffer(&blit.uniform, 0, bytemuck::bytes_of(&params));
            {
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("simple-window-egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &blit.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(clear_color),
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
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("simple-window-opacity"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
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
                pass.set_pipeline(&blit.pipeline);
                pass.set_bind_group(0, &blit.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        } else {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("about"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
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
