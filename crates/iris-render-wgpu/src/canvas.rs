//! Full-frame canvas: frozen 8-bit sRGB frame, selection dim, annotations.
//!
//! HDR is consumed exactly once at upload: the tone-map pass turns a
//! `Rgba16Float` scRGB capture into the `Bgra8UnormSrgb` base/composite pair.
//! Everything else (surface, egui target, readback, export) is 8-bit sRGB.

use std::mem::size_of;
use std::time::Instant;

use iris_core::color::ToneMapSettings;
use iris_core::frame::{CapturedFrame, FrameFormat};
use iris_core::geometry::{RectF, RectI};
use iris_core::mask::{Mask, MaskDraw};
use iris_core::render::{CompositeOp, MaskBlend};
use iris_render_api::SELECTION_DIM;

/// The single canvas/surface format; no HDR surface exists in this build.
const CANVAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

use crate::gpu::GpuContext;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CanvasUniform {
    screen_size: [f32; 2],
    selection_min: [f32; 2],
    selection_max: [f32; 2],
    dim_factor: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ToneUniform {
    scale: f32,
    source_scale: f32,
    peak_ratio: f32,
    knee: f32,
    shoulder: f32,
    toe: f32,
    contrast: f32,
    target_srgb: u32,
    _pad: u32,
}

/// One-shot HDR -> SDR pass used by the canvas.
pub(crate) struct TonemapPass {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    target_format: wgpu::TextureFormat,
}

impl TonemapPass {
    pub(crate) fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tonemap"),
            source: wgpu::ShaderSource::Wgsl(include_str!("tonemap.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tonemap-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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
                        min_binding_size: wgpu::BufferSize::new(size_of::<ToneUniform>() as u64),
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tonemap-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tonemap-pipeline"),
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
                    format: target_format,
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
        Self {
            bgl,
            pipeline,
            target_format,
        }
    }

    /// Map `source` (Rgba16Float, scRGB) into `target`.
    pub(crate) fn record(
        &self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        settings: &ToneMapSettings,
        source_scale: f32,
    ) {
        let uniform = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tonemap-uniform"),
            size: size_of::<ToneUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let data = ToneUniform {
            scale: settings.scale(),
            source_scale,
            peak_ratio: settings.peak_ratio(),
            knee: settings.knee,
            shoulder: settings.shoulder,
            toe: settings.toe,
            contrast: settings.contrast,
            target_srgb: u32::from(self.target_format.is_srgb()),
            _pad: 0,
        };
        gpu.queue
            .write_buffer(&uniform, 0, bytemuck::bytes_of(&data));
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tonemap-bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tonemap-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

struct FxRes {
    _textures: Vec<wgpu::Texture>,
    _binds: Vec<wgpu::BindGroup>,
    _uniforms: Vec<wgpu::Buffer>,
}

/// Reusable offscreen texture sized for the current effect pass. Replacing
/// the slot is safe: bind groups keep their own references alive until submit.
struct FxTextureSlot {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    texture: wgpu::Texture,
}

fn ensure_fx_slot(
    slot: &mut Option<FxTextureSlot>,
    gpu: &GpuContext,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
    label: &str,
) -> wgpu::TextureView {
    let width = width.max(1);
    let height = height.max(1);
    let reuse = slot
        .as_ref()
        .is_some_and(|tex| tex.width == width && tex.height == height && tex.format == format);
    if !reuse {
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        *slot = Some(FxTextureSlot {
            width,
            height,
            format,
            texture,
        });
    }
    slot.as_ref()
        .expect("slot populated")
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default())
}

struct MaskRes {
    _tex: wgpu::Texture,
    bind: wgpu::BindGroup,
    _uniform: wgpu::Buffer,
    rect: iris_core::geometry::RectI,
    blend: MaskBlend,
}

enum MaskedEffect {
    Mosaic(u32),
    Blur(f32),
}

struct BlitRes {
    _mask: wgpu::Texture,
    _uniform: wgpu::Buffer,
    _bind: wgpu::BindGroup,
}

/// The two full-frame 8-bit textures plus the canvas bind group that samples
/// `composite`. Dropped on park so the resident app keeps no frame content.
struct FrameTextures {
    base: wgpu::Texture,
    composite: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

impl FrameTextures {
    fn new(
        gpu: &GpuContext,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        uniform: &wgpu::Buffer,
        (width, height): (u32, u32),
    ) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let make = |label: &str| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: CANVAS_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let base = make("base");
        let composite = make("composite");
        let view = composite.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        Self {
            base,
            composite,
            view,
            bind_group,
        }
    }
}

pub struct CanvasHost {
    pub config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    canvas_bgl: wgpu::BindGroupLayout,
    canvas_sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    tonemap: TonemapPass,
    tone: ToneMapSettings,
    source_scale: f32,
    importer: std::sync::Arc<dyn iris_gpu_api::SharedTextureImporter>,
    /// Live scRGB source kept only while the overlay is open so the curve
    /// panel can re-tone-map without re-capturing. Dropped on park.
    hdr_source: Option<wgpu::Texture>,
    /// Frame textures. Created on first upload and kept while the overlay is
    /// parked so a repeat only rewrites pixels; dropped with the overlay.
    frame: Option<FrameTextures>,
    comp_pipeline: wgpu::RenderPipeline,
    comp_bind_group: wgpu::BindGroup,
    comp_bgl: wgpu::BindGroupLayout,
    egui_sampler: wgpu::Sampler,
    preview_bgl: wgpu::BindGroupLayout,
    preview_sampler: wgpu::Sampler,
    preview_pipeline: wgpu::RenderPipeline,
    mask_bgl: wgpu::BindGroupLayout,
    mask_pipeline_normal: wgpu::RenderPipeline,
    mask_pipeline_multiply: wgpu::RenderPipeline,
    mask_sampler: wgpu::Sampler,
    mask_resources: Vec<MaskRes>,
    blit_bgl: wgpu::BindGroupLayout,
    blit_pipeline: wgpu::RenderPipeline,
    blit_resources: Vec<BlitRes>,
    fx_scratch: Option<wgpu::Texture>,
    fx_bgl: wgpu::BindGroupLayout,
    fx_layout: wgpu::PipelineLayout,
    fx_shader: wgpu::ShaderModule,
    fx_mosaic_down: Option<wgpu::RenderPipeline>,
    fx_mosaic_up: Option<wgpu::RenderPipeline>,
    fx_blur_scratch: Option<wgpu::RenderPipeline>,
    fx_blur_target: Option<wgpu::RenderPipeline>,
    fx_resources: Vec<FxRes>,
    /// Reusable effect targets (avoid per-preview texture allocation churn).
    mosaic_lut: Option<FxTextureSlot>,
    blur_a: Option<FxTextureSlot>,
    blur_b: Option<FxTextureSlot>,
    /// Committed composite snapshot while an effect preview is active.
    preview_source: Option<wgpu::Texture>,
    frame_size: (u32, u32),
}

impl CanvasHost {
    pub fn new(
        gpu: &GpuContext,
        surface: &wgpu::Surface<'_>,
        frame_size: (u32, u32),
        color_state: &iris_core::color::ColorState,
        egui_view: &wgpu::TextureView,
        importer: std::sync::Arc<dyn iris_gpu_api::SharedTextureImporter>,
    ) -> Result<Self, String> {
        let init = Instant::now();
        let tex_format = CANVAS_FORMAT;
        let caps = surface.get_capabilities(&gpu.adapter);
        let format = if caps.formats.contains(&CANVAS_FORMAT) {
            CANVAS_FORMAT
        } else {
            caps.formats
                .iter()
                .copied()
                .find(|f| f.is_srgb())
                .or_else(|| caps.formats.first().copied())
                .ok_or_else(|| "surface has no formats".to_string())?
        };
        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            caps.present_modes
                .first()
                .copied()
                .unwrap_or(wgpu::PresentMode::Fifo)
        };
        let color_space = wgpu::SurfaceColorSpace::Srgb;

        let width = frame_size.0.max(1);
        let height = frame_size.1.max(1);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space,
            width,
            height,
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(&gpu.device, &config);
        log::info!(
            "canvas: {}x{} tex={:?} surface={:?}",
            width,
            height,
            tex_format,
            format
        );

        let tonemap = TonemapPass::new(&gpu.device, CANVAS_FORMAT);
        let tone = iris_core::color::load_app_tonemap(color_state);
        log::info!(
            "tonemap: paper={:.0} nits peak={:.0} nits exposure={:.2} knee={:.2} shoulder={:.2} toe={:+.2} contrast={:+.2}",
            tone.paper_white_nits,
            tone.peak_nits,
            tone.exposure,
            tone.knee,
            tone.shoulder,
            tone.toe,
            tone.contrast
        );

        let t_setup = init.elapsed();
        let shader = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("canvas"),
                source: wgpu::ShaderSource::Wgsl(include_str!("canvas.wgsl").into()),
            });

        let uniform_size = size_of::<CanvasUniform>() as u64;
        let bind_group_layout =
            gpu.device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("canvas-bgl"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: wgpu::BufferSize::new(uniform_size),
                            },
                            count: None,
                        },
                    ],
                });

        let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("canvas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let uniform = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas-uniform"),
            size: uniform_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let t_bgl = init.elapsed();
        let frame_tex =
            FrameTextures::new(gpu, &bind_group_layout, &sampler, &uniform, (width, height));
        let t_frame = init.elapsed();
        let hdr_source = None;
        let t_upload = t_frame;
        let layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("canvas-layout"),
                bind_group_layouts: &[Some(&bind_group_layout)],
                immediate_size: 0,
            });
        let pipeline = gpu
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("canvas-pipeline"),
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
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

        // ---- annotation mask pipeline
        let mask_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("mask-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(48),
                        },
                        count: None,
                    },
                ],
            });
        let mask_layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("mask-layout"),
                bind_group_layouts: &[Some(&mask_bgl)],
                immediate_size: 0,
            });
        let normal_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let multiply_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: normal_blend.alpha,
        };
        let make_mask_pipeline = |blend: wgpu::BlendState, label: &str| {
            gpu.device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&mask_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("mask_vs"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("mask_fs"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: tex_format,
                            blend: Some(blend),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
        };
        let preview_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("cover-preview-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let preview_layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("cover-preview-layout"),
                bind_group_layouts: &[Some(&preview_bgl)],
                immediate_size: 0,
            });
        let preview_sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cover-preview-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let preview_pipeline = gpu
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cover-preview-pipeline"),
                layout: Some(&preview_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("preview_fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: tex_format,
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
        let t_canvas_pipe = init.elapsed();
        let mask_pipeline_normal = make_mask_pipeline(normal_blend, "mask-normal");
        let mask_pipeline_multiply = make_mask_pipeline(multiply_blend, "mask-multiply");
        let mask_sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mask-sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let blit_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("blit-bgl"),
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
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(48),
                        },
                        count: None,
                    },
                ],
            });
        let blit_layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("blit-layout"),
                bind_group_layouts: &[Some(&blit_bgl)],
                immediate_size: 0,
            });
        let blit_pipeline = gpu
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("blit-pipeline"),
                layout: Some(&blit_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("blit_vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("blit_fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: tex_format,
                        blend: Some(normal_blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

        let t_mask_pipe = init.elapsed();
        // ---- effect pipeline (mosaic LUT + blur scratch chain)
        let fx_shader = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("effects"),
                source: wgpu::ShaderSource::Wgsl(include_str!("effects.wgsl").into()),
            });
        let fx_bgl = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("fx-bgl"),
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
                            min_binding_size: wgpu::BufferSize::new(48),
                        },
                        count: None,
                    },
                ],
            });
        let fx_layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("fx-layout"),
                bind_group_layouts: &[Some(&fx_bgl)],
                immediate_size: 0,
            });
        // Effect pipelines are compiled on first use (most screenshots never
        // add mosaic/blur, and each pipeline costs ~10 ms on DX12).
        let t_fx_layout = init.elapsed();
        // ---- SDR UI composite: egui texture -> surface (premultiplied over)
        let comp_layout = gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("comp-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let egui_sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("egui-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let comp_bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("comp-bg"),
            layout: &comp_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(egui_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&egui_sampler),
                },
            ],
        });
        let comp_pipeline_layout =
            gpu.device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("comp-layout"),
                    bind_group_layouts: &[Some(&comp_layout)],
                    immediate_size: 0,
                });
        let comp_pipeline = gpu
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("comp-pipeline"),
                layout: Some(&comp_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("comp_vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("comp_fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

        log::info!(
            "canvas init: setup={} ms bgl={} ms frame={} ms upload={} ms canvas-pipe={} ms mask-pipe={} ms fx-layout={} ms comp-pipe={} ms total={} ms",
            t_setup.as_millis(),
            (t_bgl - t_setup).as_millis(),
            (t_frame - t_bgl).as_millis(),
            (t_upload - t_frame).as_millis(),
            (t_canvas_pipe - t_upload).as_millis(),
            (t_mask_pipe - t_canvas_pipe).as_millis(),
            (t_fx_layout - t_mask_pipe).as_millis(),
            (init.elapsed() - t_fx_layout).as_millis(),
            init.elapsed().as_millis()
        );
        Ok(Self {
            config,
            pipeline,
            canvas_bgl: bind_group_layout,
            canvas_sampler: sampler,
            uniform,
            tonemap,
            tone,
            source_scale: 1.0,
            importer,
            hdr_source,
            frame: Some(frame_tex),
            comp_pipeline,
            comp_bind_group,
            comp_bgl: comp_layout,
            egui_sampler,
            preview_bgl,
            preview_sampler,
            preview_pipeline,
            mask_bgl,
            mask_pipeline_normal,
            mask_pipeline_multiply,
            mask_sampler,
            mask_resources: Vec::new(),
            blit_bgl,
            blit_pipeline,
            blit_resources: Vec::new(),
            fx_scratch: None,
            fx_bgl,
            fx_layout,
            fx_shader,
            fx_mosaic_down: None,
            fx_mosaic_up: None,
            fx_blur_scratch: None,
            fx_blur_target: None,
            fx_resources: Vec::new(),
            mosaic_lut: None,
            blur_a: None,
            blur_b: None,
            preview_source: None,
            frame_size: (width, height),
        })
    }

    /// Returns `true` when a frame was presented, `false` when the caller
    /// should retry (timeout/outdated/occluded).
    pub fn frame_size(&self) -> (u32, u32) {
        self.frame_size
    }

    /// Replace the frozen frame in-place (parked overlay reuse).
    pub fn upload_frame(
        &mut self,
        gpu: &GpuContext,
        frame: &mut CapturedFrame,
    ) -> Result<(), String> {
        if !self.accepts_frame(frame) {
            return Err("frame no longer matches the canvas".into());
        }
        let (width, height) = self.frame_size;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        self.ensure_frame(gpu);
        self.tone = iris_core::color::load_app_tonemap(&frame.color_state);
        self.source_scale = frame.color_state.source_scale();
        let frame_tex = self.frame.as_ref().expect("frame textures");
        self.hdr_source = upload_textures(
            gpu,
            &self.importer,
            &self.tonemap,
            &self.tone,
            UploadTargets {
                base: &frame_tex.base,
                composite: &frame_tex.composite,
            },
            frame,
            size,
        )?;
        self.clear_resources();
        Ok(())
    }

    fn ensure_frame(&mut self, gpu: &GpuContext) {
        if self.frame.is_none() {
            self.frame = Some(FrameTextures::new(
                gpu,
                &self.canvas_bgl,
                &self.canvas_sampler,
                &self.uniform,
                self.frame_size,
            ));
        }
    }

    /// Frame size still fits this canvas.
    pub fn accepts_frame(&self, frame: &CapturedFrame) -> bool {
        frame.width == self.frame_size.0 && frame.height == self.frame_size.1
    }

    pub fn tone(&self) -> &ToneMapSettings {
        &self.tone
    }

    /// Re-run the tone map from the retained scRGB source (live curve edits).
    pub fn set_tone(&mut self, gpu: &GpuContext, settings: ToneMapSettings) -> Result<(), String> {
        self.tone = settings.sanitized();
        let Some(source) = self.hdr_source.as_ref() else {
            return Ok(());
        };
        let Some(frame_tex) = self.frame.as_ref() else {
            return Ok(());
        };
        log::info!(
            "retone: paper={:.0} peak={:.0} exposure={:.2} knee={:.2} shoulder={:.2} toe={:+.2} contrast={:+.2}",
            self.tone.paper_white_nits,
            self.tone.peak_nits,
            self.tone.exposure,
            self.tone.knee,
            self.tone.shoulder,
            self.tone.toe,
            self.tone.contrast
        );
        let (width, height) = self.frame_size;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
        let base_view = frame_tex
            .base
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("retone"),
            });
        self.tonemap.record(
            gpu,
            &mut encoder,
            &source_view,
            &base_view,
            &self.tone,
            self.source_scale,
        );
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &frame_tex.base,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &frame_tex.composite,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            size,
        );
        gpu.queue.submit([encoder.finish()]);
        self.clear_resources();
        Ok(())
    }

    /// Drop the retained scRGB source; the next capture supplies a new one.
    pub fn release_hdr_source(&mut self) {
        self.hdr_source = None;
    }
    /// Rebind the egui composite to a replacement UI target texture.
    pub fn rebind_ui(&mut self, gpu: &GpuContext, view: &wgpu::TextureView) {
        self.comp_bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("comp-bg"),
            layout: &self.comp_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.egui_sampler),
                },
            ],
        });
    }

    /// Drop per-annotation GPU resources, keeping the frozen frame.
    pub fn clear_resources(&mut self) {
        self.mask_resources.clear();
        self.fx_resources.clear();
        self.blit_resources.clear();
        self.fx_scratch = None;
        self.mosaic_lut = None;
        self.blur_a = None;
        self.blur_b = None;
        self.preview_source = None;
    }

    /// Compile lazily created mosaic/blur pipelines while the overlay is
    /// hidden, so the next warm shot's first effect does not hitch.
    pub fn prewarm_effects(&mut self, gpu: &GpuContext) {
        self.ensure_fx(gpu, true, true);
    }

    /// Read back a rectangle of `composite_tex` as sRGB-encoded RGBA8 pixels.
    pub fn read_crop(&self, gpu: &GpuContext, rect: RectI) -> Result<Vec<u8>, String> {
        let Some(frame_tex) = self.frame.as_ref() else {
            return Err("no frame".into());
        };
        self.read_texture_crop(gpu, &frame_tex.composite, rect)
    }

    /// Read a downscaled copy of the composite as sRGB-encoded RGBA8 pixels.
    /// The downsample runs on the GPU so the pre-show cover never pays for a
    /// full-resolution readback and channel swizzle.
    pub fn read_preview(
        &self,
        gpu: &GpuContext,
        max_dimension: u32,
    ) -> Result<(u32, u32, Vec<u8>), String> {
        let Some(frame_tex) = self.frame.as_ref() else {
            return Err("no frame".into());
        };
        let (frame_width, frame_height) = self.frame_size;
        if frame_width == 0 || frame_height == 0 {
            return Err("empty frame".into());
        }
        let max_dimension = max_dimension.max(1);
        let longest = frame_width.max(frame_height);
        if longest <= max_dimension {
            let rgba = self.read_texture_crop(
                gpu,
                &frame_tex.composite,
                RectI::new(0, 0, frame_width as i32, frame_height as i32),
            )?;
            return Ok((frame_width, frame_height, rgba));
        }
        let scale = max_dimension as f64 / longest as f64;
        let width = ((frame_width as f64 * scale).round() as u32).max(1);
        let height = ((frame_height as f64 * scale).round() as u32).max(1);
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cover-preview"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: CANVAS_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cover-preview-bg"),
            layout: &self.preview_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&frame_tex.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.preview_sampler),
                },
            ],
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("cover-preview"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cover-preview-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.preview_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);
        let rgba =
            self.read_texture_region(gpu, &texture, RectI::new(0, 0, width as i32, height as i32))?;
        Ok((width, height, rgba))
    }

    /// Read annotation-free pixels for OCR / QR recognition. Returns the
    /// clamped rectangle so crop coordinates can be mapped back to the frame.
    pub fn read_base_crop(
        &self,
        gpu: &GpuContext,
        rect: RectI,
    ) -> Result<(RectI, Vec<u8>), String> {
        let Some(frame_tex) = self.frame.as_ref() else {
            return Err("no frame".into());
        };
        let (width, height) = self.frame_size;
        let clamped = clamp_rect_i(rect, width, height);
        let rgba = self.read_texture_crop(gpu, &frame_tex.base, clamped)?;
        Ok((clamped, rgba))
    }

    fn read_texture_crop(
        &self,
        gpu: &GpuContext,
        texture: &wgpu::Texture,
        rect: RectI,
    ) -> Result<Vec<u8>, String> {
        let (width, height) = self.frame_size;
        let rect = clamp_rect_i(rect, width, height);
        if rect.is_empty() {
            return Err("empty crop".into());
        }
        self.read_texture_region(gpu, texture, rect)
    }

    fn read_texture_region(
        &self,
        gpu: &GpuContext,
        texture: &wgpu::Texture,
        rect: RectI,
    ) -> Result<Vec<u8>, String> {
        let w = rect.width_u32();
        let h = rect.height_u32();
        let bytes_per_row = (w as usize * 4).div_ceil(256) * 256;
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (bytes_per_row * h as usize) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("readback"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x as u32,
                    y: rect.y as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row as u32),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit([encoder.finish()]);

        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        gpu.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|e| format!("poll: {e}"))?;
        rx.recv()
            .map_err(|e| format!("map recv: {e}"))?
            .map_err(|e| format!("map: {e}"))?;

        let data = slice
            .get_mapped_range()
            .map_err(|e| format!("mapped range: {e}"))?;
        // The composite is Bgra8UnormSrgb, so the mapped bytes are already
        // sRGB-encoded; only the channel order changes for PNG/RGBA consumers.
        // Work in fixed-size rows instead of extending a Vec per pixel.
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        for (dst_row, src_row) in pixels
            .chunks_exact_mut(w as usize * 4)
            .zip(data.chunks(bytes_per_row))
        {
            for (dst, src) in dst_row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src_row.as_chunks::<4>().0)
            {
                let bgra = u32::from_le_bytes([src[0], src[1], src[2], src[3]]);
                // AARRGGBB -> AABBGGRR: swap the red and blue bytes.
                let rgba = (bgra & 0xFF00_FF00)
                    | ((bgra & 0x00FF_0000) >> 16)
                    | ((bgra & 0x0000_00FF) << 16);
                dst.copy_from_slice(&rgba.to_le_bytes());
            }
        }
        drop(data);
        buffer.unmap();
        Ok(pixels)
    }

    pub fn render(
        &mut self,
        gpu: &GpuContext,
        surface: &wgpu::Surface<'_>,
        selection: Option<RectF>,
    ) -> Result<bool, String> {
        let Some(frame_tex) = self.frame.as_ref() else {
            return Ok(false);
        };
        let (selection_min, selection_max) = match selection {
            Some(r) => ([r.x, r.y], [r.right(), r.bottom()]),
            None => ([f32::MAX, f32::MAX], [f32::MIN, f32::MIN]),
        };
        let uniform = CanvasUniform {
            screen_size: [self.frame_size.0 as f32, self.frame_size.1 as f32],
            selection_min,
            selection_max,
            dim_factor: SELECTION_DIM,
            _pad: 0.0,
        };
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));

        let surface_texture = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => t,
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                log::debug!("surface acquire: timeout/occluded, retrying");
                return Ok(false);
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                log::info!("surface outdated, reconfiguring");
                surface.configure(&gpu.device, &self.config);
                return Ok(false);
            }
            wgpu::CurrentSurfaceTexture::Lost => return Err("surface lost".into()),
            wgpu::CurrentSurfaceTexture::Validation => return Err("surface validation".into()),
        };

        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("canvas"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("canvas-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &frame_tex.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui-composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.comp_pipeline);
            pass.set_bind_group(0, &self.comp_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);
        gpu.queue.present(surface_texture);
        Ok(true)
    }

    /// Replace the composite with `base + ops`, in annotation order.
    pub fn rebuild(&mut self, gpu: &GpuContext, ops: &[CompositeOp]) -> Result<(), String> {
        self.preview_source = None;
        let need_mosaic = ops.iter().any(|op| {
            matches!(
                op,
                CompositeOp::Mosaic { .. } | CompositeOp::MaskedMosaic { .. }
            )
        });
        let need_blur = ops.iter().any(|op| {
            matches!(
                op,
                CompositeOp::Blur { .. } | CompositeOp::MaskedBlur { .. }
            )
        });
        self.ensure_fx(gpu, need_mosaic, need_blur);
        let Some(frame_tex) = self.frame.as_ref() else {
            return Ok(());
        };
        let base_texture = frame_tex.base.clone();
        let frame_view = frame_tex.view.clone();
        let (width, height) = self.frame_size;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("composite-rebuild"),
            });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &frame_tex.base,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &frame_tex.composite,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            size,
        );

        let mut mask_resources = Vec::new();
        let mut fx_resources = Vec::new();
        let mut blit_resources = Vec::new();
        for op in ops {
            match op {
                CompositeOp::Mask(draw, blend) => {
                    if let Some(res) = self.build_mask(gpu, draw, *blend) {
                        self.record_mask(&mut encoder, &res, &frame_view);
                        mask_resources.push(res);
                    }
                }
                CompositeOp::Mosaic { rect, block } => {
                    self.apply_mosaic(
                        gpu,
                        &mut encoder,
                        &mut fx_resources,
                        &frame_view,
                        *rect,
                        *block,
                    );
                }
                CompositeOp::Blur { rect, radius } => {
                    self.apply_blur(
                        gpu,
                        &mut encoder,
                        &mut fx_resources,
                        &frame_view,
                        *rect,
                        *radius,
                    );
                }
                CompositeOp::MaskedMosaic { mask, block } => {
                    self.apply_masked_effect(
                        gpu,
                        &mut encoder,
                        &mut fx_resources,
                        &mut blit_resources,
                        &frame_view,
                        mask,
                        MaskedEffect::Mosaic(*block),
                    );
                }
                CompositeOp::MaskedBlur { mask, radius } => {
                    self.apply_masked_effect(
                        gpu,
                        &mut encoder,
                        &mut fx_resources,
                        &mut blit_resources,
                        &frame_view,
                        mask,
                        MaskedEffect::Blur(*radius),
                    );
                }
                CompositeOp::Restore(mask) => {
                    let base_view =
                        base_texture.create_view(&wgpu::TextureViewDescriptor::default());
                    self.blit_mask(
                        gpu,
                        &mut encoder,
                        &frame_view,
                        &base_view,
                        mask,
                        1.0,
                        &mut blit_resources,
                    );
                }
            }
        }

        gpu.queue.submit([encoder.finish()]);
        self.mask_resources = mask_resources;
        self.fx_resources = fx_resources;
        self.blit_resources = blit_resources;
        Ok(())
    }

    /// Preview a single topmost effect over the committed composite. The
    /// committed image is snapshotted once; each update restores it and runs
    /// the same GPU effect pass used by `rebuild`, so preview and commit are
    /// pixel-identical.
    pub fn preview_effect(
        &mut self,
        gpu: &GpuContext,
        op: Option<&CompositeOp>,
    ) -> Result<(), String> {
        let Some(frame_tex) = self.frame.as_ref() else {
            return Ok(());
        };
        let (width, height) = self.frame_size;
        let composite = frame_tex.composite.clone();
        let frame_view = frame_tex.view.clone();
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        fn tex_info(texture: &wgpu::Texture) -> wgpu::TexelCopyTextureInfo<'_> {
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            }
        }
        if op.is_none() {
            if let Some(source) = self.preview_source.take() {
                let mut encoder =
                    gpu.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("preview-restore"),
                        });
                encoder.copy_texture_to_texture(tex_info(&source), tex_info(&composite), size);
                gpu.queue.submit([encoder.finish()]);
            }
            return Ok(());
        }
        if self.preview_source.is_none() {
            let source = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("preview-source"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: CANVAS_FORMAT,
                usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("preview-snapshot"),
                });
            encoder.copy_texture_to_texture(tex_info(&composite), tex_info(&source), size);
            gpu.queue.submit([encoder.finish()]);
            self.preview_source = Some(source);
        }
        let source = self
            .preview_source
            .as_ref()
            .expect("preview source created")
            .clone();
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("preview-effect"),
            });
        encoder.copy_texture_to_texture(tex_info(&source), tex_info(&composite), size);
        let mut fx_resources = Vec::new();
        let mut blit_resources = Vec::new();
        let mut mask_resources = Vec::new();
        match op.expect("checked above") {
            CompositeOp::Mask(draw, blend) => {
                if let Some(res) = self.build_mask(gpu, draw, *blend) {
                    self.record_mask(&mut encoder, &res, &frame_view);
                    mask_resources.push(res);
                }
            }
            CompositeOp::Mosaic { rect, block } => {
                self.ensure_fx(gpu, true, false);
                self.apply_mosaic(
                    gpu,
                    &mut encoder,
                    &mut fx_resources,
                    &frame_view,
                    *rect,
                    *block,
                );
            }
            CompositeOp::Blur { rect, radius } => {
                self.ensure_fx(gpu, false, true);
                self.apply_blur(
                    gpu,
                    &mut encoder,
                    &mut fx_resources,
                    &frame_view,
                    *rect,
                    *radius,
                );
            }
            CompositeOp::MaskedMosaic { mask, block } => {
                self.ensure_fx(gpu, true, false);
                self.apply_masked_effect(
                    gpu,
                    &mut encoder,
                    &mut fx_resources,
                    &mut blit_resources,
                    &frame_view,
                    mask,
                    MaskedEffect::Mosaic(*block),
                );
            }
            CompositeOp::MaskedBlur { mask, radius } => {
                self.ensure_fx(gpu, false, true);
                self.apply_masked_effect(
                    gpu,
                    &mut encoder,
                    &mut fx_resources,
                    &mut blit_resources,
                    &frame_view,
                    mask,
                    MaskedEffect::Blur(*radius),
                );
            }
            _ => {}
        }
        gpu.queue.submit([encoder.finish()]);
        self.mask_resources = mask_resources;
        self.fx_resources = fx_resources;
        self.blit_resources = blit_resources;
        Ok(())
    }

    fn ensure_fx_scratch(&mut self, gpu: &GpuContext) -> Option<wgpu::TextureView> {
        if self.fx_scratch.is_none() {
            let (width, height) = self.frame_size;
            self.fx_scratch = Some(gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("fx-scratch"),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: CANVAS_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            }));
        }
        self.fx_scratch
            .as_ref()
            .map(|tex| tex.create_view(&wgpu::TextureViewDescriptor::default()))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "composite builder needs every resource"
    )]
    fn apply_masked_effect(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        fx_resources: &mut Vec<FxRes>,
        blit_resources: &mut Vec<BlitRes>,
        target: &wgpu::TextureView,
        mask: &Mask,
        effect: MaskedEffect,
    ) {
        let Some(composite) = self.frame.as_ref().map(|f| f.composite.clone()) else {
            return;
        };
        let Some(scratch_view) = self.ensure_fx_scratch(gpu) else {
            return;
        };
        let (width, height) = self.frame_size;
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &composite,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: self.fx_scratch.as_ref().expect("scratch"),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        match effect {
            MaskedEffect::Mosaic(block) => {
                self.apply_mosaic(gpu, encoder, fx_resources, &scratch_view, mask.rect, block)
            }
            MaskedEffect::Blur(radius) => {
                self.apply_blur(gpu, encoder, fx_resources, &scratch_view, mask.rect, radius)
            }
        }
        self.blit_mask(
            gpu,
            encoder,
            target,
            &scratch_view,
            mask,
            1.0,
            blit_resources,
        );
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "blit needs source, mask and target"
    )]
    fn blit_mask(
        &self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        source: &wgpu::TextureView,
        mask: &Mask,
        opacity: f32,
        resources: &mut Vec<BlitRes>,
    ) {
        let (width, height) = self.frame_size;
        let rect = clamp_rect_i(mask.rect, width, height);
        if rect.is_empty() || mask.rect.w <= 0 || mask.rect.h <= 0 {
            return;
        }
        let mask_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("blit-mask"),
            size: wgpu::Extent3d {
                width: mask.width().max(1),
                height: mask.height().max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mw = mask.width().max(1);
        let mh = mask.height().max(1);
        let padded = (mw as usize).div_ceil(256) * 256;
        let mut data = vec![0u8; padded * mh as usize];
        for y in 0..mh as usize {
            let src = &mask.data[y * mw as usize..(y + 1) * mw as usize];
            data[y * padded..y * padded + mw as usize].copy_from_slice(src);
        }
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &mask_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded as u32),
                rows_per_image: Some(mh),
            },
            wgpu::Extent3d {
                width: mw,
                height: mh,
                depth_or_array_layers: 1,
            },
        );
        let mask_view = mask_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let uniform_data = [
            rect.x as f32,
            rect.y as f32,
            rect.w as f32,
            rect.h as f32,
            0.0,
            0.0,
            mw as f32,
            mh as f32,
            opacity,
            0.0,
            width as f32,
            height as f32,
        ];
        let uniform = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blit-uniform"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue
            .write_buffer(&uniform, 0, bytemuck::cast_slice(&uniform_data));
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blit-bg"),
            layout: &self.blit_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("blit-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(rect.x as u32, rect.y as u32, rect.w as u32, rect.h as u32);
        pass.set_pipeline(&self.blit_pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..6, 0..1);
        resources.push(BlitRes {
            _mask: mask_tex,
            _uniform: uniform,
            _bind: bind,
        });
    }

    fn ensure_fx(&mut self, gpu: &GpuContext, mosaic: bool, blur: bool) {
        if mosaic && self.fx_mosaic_down.is_none() {
            self.fx_mosaic_down = Some(fx_pipeline(
                gpu,
                &self.fx_layout,
                &self.fx_shader,
                "mosaic_down",
                CANVAS_FORMAT,
                "fx-mosaic-down",
            ));
            self.fx_mosaic_up = Some(fx_pipeline(
                gpu,
                &self.fx_layout,
                &self.fx_shader,
                "mosaic_up",
                CANVAS_FORMAT,
                "fx-mosaic-up",
            ));
        }
        if blur && self.fx_blur_scratch.is_none() {
            self.fx_blur_scratch = Some(fx_pipeline(
                gpu,
                &self.fx_layout,
                &self.fx_shader,
                "fx_blur",
                wgpu::TextureFormat::Rgba16Float,
                "fx-blur-scratch",
            ));
            self.fx_blur_target = Some(fx_pipeline(
                gpu,
                &self.fx_layout,
                &self.fx_shader,
                "fx_blur",
                CANVAS_FORMAT,
                "fx-blur-target",
            ));
        }
    }

    fn build_mask(&self, gpu: &GpuContext, draw: &MaskDraw, blend: MaskBlend) -> Option<MaskRes> {
        let mask = &draw.mask;
        let w = mask.width().max(1);
        let h = mask.height().max(1);
        if mask.rect.w <= 0 || mask.rect.h <= 0 {
            return None;
        }
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mask"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let padded = (w as usize).div_ceil(256) * 256;
        let mut data = vec![0u8; padded * h as usize];
        for y in 0..h as usize {
            let src = &mask.data[y * w as usize..(y + 1) * w as usize];
            data[y * padded..y * padded + w as usize].copy_from_slice(src);
        }
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded as u32),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        let mut uniform_data = [0f32; 12];
        uniform_data[0] = mask.rect.x as f32;
        uniform_data[1] = mask.rect.y as f32;
        uniform_data[2] = mask.rect.w as f32;
        uniform_data[3] = mask.rect.h as f32;
        uniform_data[4] = draw.color.r;
        uniform_data[5] = draw.color.g;
        uniform_data[6] = draw.color.b;
        uniform_data[7] = draw.color.a;
        uniform_data[8] = self.frame_size.0 as f32;
        uniform_data[9] = self.frame_size.1 as f32;
        let uniform = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mask-uniform"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue
            .write_buffer(&uniform, 0, bytemuck::cast_slice(&uniform_data));

        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mask-bg"),
            layout: &self.mask_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.mask_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        Some(MaskRes {
            _tex: tex,
            bind,
            _uniform: uniform,
            rect: mask.rect,
            blend,
        })
    }

    fn record_mask(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        res: &MaskRes,
        target: &wgpu::TextureView,
    ) {
        let (width, height) = self.frame_size;
        let x = res.rect.x.max(0) as u32;
        let y = res.rect.y.max(0) as u32;
        let rw = (res.rect.right().min(width as i32) - x as i32).max(0) as u32;
        let rh = (res.rect.bottom().min(height as i32) - y as i32).max(0) as u32;
        if rw == 0 || rh == 0 {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mask-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(x, y, rw, rh);
        pass.set_pipeline(match res.blend {
            MaskBlend::Normal => &self.mask_pipeline_normal,
            MaskBlend::Multiply => &self.mask_pipeline_multiply,
        });
        pass.set_bind_group(0, &res.bind, &[]);
        pass.draw(0..6, 0..1);
    }

    fn fx_uniform(&self, gpu: &GpuContext, data: [f32; 12]) -> wgpu::Buffer {
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fx-uniform"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue
            .write_buffer(&buffer, 0, bytemuck::cast_slice(&data));
        buffer
    }

    fn fx_bind(
        &self,
        gpu: &GpuContext,
        source: &wgpu::TextureView,
        uniform: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fx-bg"),
            layout: &self.fx_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform.as_entire_binding(),
                },
            ],
        })
    }

    fn record_fx(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        bind: &wgpu::BindGroup,
        scissor: Option<(u32, u32, u32, u32)>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("fx-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some((x, y, w, h)) = scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }

    fn apply_mosaic(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut Vec<FxRes>,
        target: &wgpu::TextureView,
        rect: RectI,
        block: u32,
    ) {
        let (width, height) = self.frame_size;
        let block = block.clamp(1, 64);
        let rect = clamp_rect_i(rect, width, height);
        if rect.is_empty() {
            return;
        }
        let lw = width.div_ceil(block).max(1);
        let lh = height.div_ceil(block).max(1);
        let view = ensure_fx_slot(
            &mut self.mosaic_lut,
            gpu,
            lw,
            lh,
            CANVAS_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            "mosaic-lut",
        );
        let x0 = rect.x.max(0) as u32;
        let y0 = rect.y.max(0) as u32;
        let x1 = ((rect.x + rect.w).max(0) as u32).min(width);
        let y1 = ((rect.y + rect.h).max(0) as u32).min(height);
        let bx0 = (x0 / block).min(lw - 1);
        let by0 = (y0 / block).min(lh - 1);
        let bx1 = x1.div_ceil(block).clamp(bx0 + 1, lw);
        let by1 = y1.div_ceil(block).clamp(by0 + 1, lh);
        let down_scissor = Some((bx0, by0, bx1 - bx0, by1 - by0));

        // Pass 1: block averages (global (0,0) phase), scoped to the blocks
        // touched by the annotation rect instead of the whole frame.
        let down_uniform = self.fx_uniform(
            gpu,
            [
                0.0,
                0.0,
                lw as f32,
                lh as f32,
                width as f32,
                height as f32,
                0.0,
                block as f32,
                0.0,
                0.0,
                0.0,
                0.0,
            ],
        );
        let down_bind = self.fx_bind(gpu, target, &down_uniform);
        self.record_fx(
            encoder,
            &view,
            self.fx_mosaic_down.as_ref().expect("mosaic pipeline"),
            &down_bind,
            down_scissor,
        );

        // Pass 2: nearest upsample, scissored to the annotation rect.
        let up_uniform = self.fx_uniform(
            gpu,
            [
                0.0,
                0.0,
                width as f32,
                height as f32,
                lw as f32,
                lh as f32,
                0.0,
                block as f32,
                0.0,
                0.0,
                0.0,
                0.0,
            ],
        );
        let up_bind = self.fx_bind(gpu, &view, &up_uniform);
        self.record_fx(
            encoder,
            target,
            self.fx_mosaic_up.as_ref().expect("mosaic pipeline"),
            &up_bind,
            Some((rect.x as u32, rect.y as u32, rect.w as u32, rect.h as u32)),
        );

        resources.push(FxRes {
            _textures: Vec::new(),
            _binds: vec![down_bind, up_bind],
            _uniforms: vec![down_uniform, up_uniform],
        });
    }

    fn apply_blur(
        &mut self,
        gpu: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut Vec<FxRes>,
        target: &wgpu::TextureView,
        rect: RectI,
        radius: f32,
    ) {
        let (width, height) = self.frame_size;
        let radius = radius.clamp(1.0, 64.0);
        let halo = radius.ceil() as i32 + 1;
        let rect = clamp_rect_i(rect, width, height);
        if rect.is_empty() {
            return;
        }
        let x0 = (rect.x - halo).max(0);
        let y0 = (rect.y - halo).max(0);
        let x1 = (rect.right() + halo).min(width as i32);
        let y1 = (rect.bottom() + halo).min(height as i32);
        let ew = (x1 - x0) as u32;
        let eh = (y1 - y0) as u32;
        if ew == 0 || eh == 0 {
            return;
        }
        let blur_usage =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let view_a = ensure_fx_slot(
            &mut self.blur_a,
            gpu,
            ew,
            eh,
            wgpu::TextureFormat::Rgba16Float,
            blur_usage,
            "blur-a",
        );
        let view_b = ensure_fx_slot(
            &mut self.blur_b,
            gpu,
            ew,
            eh,
            wgpu::TextureFormat::Rgba16Float,
            blur_usage,
            "blur-b",
        );

        let mut binds = Vec::new();
        let mut uniforms = Vec::new();

        // Pass 1: composite -> a (horizontal, clamped to the frame edge).
        let u = self.fx_uniform(
            gpu,
            [
                x0 as f32,
                y0 as f32,
                ew as f32,
                eh as f32,
                width as f32 - 1.0,
                height as f32 - 1.0,
                radius,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
            ],
        );
        let b = self.fx_bind(gpu, target, &u);
        self.record_fx(
            encoder,
            &view_a,
            self.fx_blur_scratch.as_ref().expect("blur pipeline"),
            &b,
            None,
        );
        binds.push(b);
        uniforms.push(u);

        // Passes 2-5: a<->b (vertical, horizontal, vertical, horizontal).
        let steps = [
            (true, false, 1.0f32, 0.0f32),
            (false, true, 0.0, 1.0),
            (true, false, 1.0, 0.0),
            (false, true, 0.0, 1.0),
        ];
        for (from_a, to_a, mode, _unused) in steps {
            let u = self.fx_uniform(
                gpu,
                [
                    0.0,
                    0.0,
                    ew as f32,
                    eh as f32,
                    ew as f32 - 1.0,
                    eh as f32 - 1.0,
                    radius,
                    0.0,
                    mode,
                    0.0,
                    0.0,
                    0.0,
                ],
            );
            let source = if from_a { &view_a } else { &view_b };
            let target = if to_a { &view_a } else { &view_b };
            let b = self.fx_bind(gpu, source, &u);
            self.record_fx(
                encoder,
                target,
                self.fx_blur_scratch.as_ref().expect("blur pipeline"),
                &b,
                None,
            );
            binds.push(b);
            uniforms.push(u);
        }

        // Pass 6: a -> composite, scissored to the annotation rect.
        let u = self.fx_uniform(
            gpu,
            [
                -x0 as f32,
                -y0 as f32,
                width as f32,
                height as f32,
                ew as f32 - 1.0,
                eh as f32 - 1.0,
                radius,
                0.0,
                1.0,
                0.0,
                0.0,
                0.0,
            ],
        );
        let b = self.fx_bind(gpu, &view_a, &u);
        self.record_fx(
            encoder,
            target,
            self.fx_blur_target.as_ref().expect("blur pipeline"),
            &b,
            Some((rect.x as u32, rect.y as u32, rect.w as u32, rect.h as u32)),
        );
        binds.push(b);
        uniforms.push(u);

        resources.push(FxRes {
            _textures: Vec::new(),
            _binds: binds,
            _uniforms: uniforms,
        });
    }
}

struct UploadTargets<'a> {
    base: &'a wgpu::Texture,
    composite: &'a wgpu::Texture,
}

fn upload_textures(
    gpu: &GpuContext,
    importer: &std::sync::Arc<dyn iris_gpu_api::SharedTextureImporter>,
    tonemap: &TonemapPass,
    tone: &ToneMapSettings,
    targets: UploadTargets<'_>,
    frame: &mut CapturedFrame,
    size: wgpu::Extent3d,
) -> Result<Option<wgpu::Texture>, String> {
    let (base, composite) = (targets.base, targets.composite);
    let imported = if let Some(shared) = frame.shared.take() {
        match importer.import(&gpu.device, &gpu.queue, shared, frame.width, frame.height)? {
            iris_gpu_api::ImportedFrame::Texture(texture) => Some(texture),
            iris_gpu_api::ImportedFrame::CpuFallback { bytes, reason } => {
                log::warn!("Shared import failed ({reason}), uploading CPU pixels");
                frame.bytes = bytes;
                None
            }
        }
    } else {
        None
    };
    if frame.format == FrameFormat::Bgra8Srgb
        && let Some(imported) = &imported
    {
        // Both textures are Bgra8UnormSrgb, so a plain GPU copy suffices.
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sdr-shared-upload"),
            });
        encoder.copy_texture_to_texture(imported.as_image_copy(), base.as_image_copy(), size);
        copy_base_to_composite(&mut encoder, base, composite, size);
        gpu.queue.submit([encoder.finish()]);
        // No hdr_source for SDR: the tone pass never re-runs, and the
        // imported texture outlives the submitted copy internally.
        return Ok(None);
    }
    if frame.format == FrameFormat::Rgba16FloatScRgb {
        if let Some(imported) = imported {
            // Zero-copy: tone-map straight from the shared scRGB texture and
            // keep it alive so the curve panel can re-run the pass.
            let source = imported.create_view(&wgpu::TextureViewDescriptor::default());
            let target = base.create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("hdr-upload"),
                });
            tonemap.record(
                gpu,
                &mut encoder,
                &source,
                &target,
                tone,
                frame.color_state.source_scale(),
            );
            copy_base_to_composite(&mut encoder, base, composite, size);
            gpu.queue.submit([encoder.finish()]);
            return Ok(Some(imported));
        }
        // CPU HDR frame (e.g. portal PipeWire capture): keep the raw FP16
        // source in a texture so curve edits re-run the same GPU tone pass.
        let hdr_source = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr-cpu-source"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let row = frame.width as usize * 8;
        let total = row * frame.height as usize;
        let (data, bytes_per_row) = if frame.stride == row
            && row.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize)
            && frame.bytes.len() >= total
        {
            (
                std::borrow::Cow::Borrowed(&frame.bytes[..total]),
                row as u32,
            )
        } else {
            let (packed, padded) = pack_frame(frame);
            (std::borrow::Cow::Owned(packed), padded)
        };
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &hdr_source,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(size.height),
            },
            size,
        );
        let source = hdr_source.create_view(&wgpu::TextureViewDescriptor::default());
        let target = base.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("hdr-upload"),
            });
        tonemap.record(
            gpu,
            &mut encoder,
            &source,
            &target,
            tone,
            frame.color_state.source_scale(),
        );
        copy_base_to_composite(&mut encoder, base, composite, size);
        gpu.queue.submit([encoder.finish()]);
        return Ok(Some(hdr_source));
    }

    // A tightly packed row that is already 256-byte aligned can be uploaded
    // straight from the capture buffer; only odd widths need repacking.
    let row = frame.width as usize * frame.format.bytes_per_pixel();
    if frame.stride == row
        && row.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize)
        && frame.bytes.len() >= row * frame.height as usize
    {
        write_and_copy(
            gpu,
            base,
            composite,
            &frame.bytes[..row * frame.height as usize],
            row as u32,
            size,
        );
        return Ok(None);
    }
    let (data, bytes_per_row) = pack_frame(frame);
    write_and_copy(gpu, base, composite, &data, bytes_per_row, size);
    Ok(None)
}

fn write_and_copy(
    gpu: &GpuContext,
    base: &wgpu::Texture,
    composite: &wgpu::Texture,
    data: &[u8],
    bytes_per_row: u32,
    size: wgpu::Extent3d,
) {
    gpu.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: base,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(size.height),
        },
        size,
    );
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("upload-frame"),
        });
    copy_base_to_composite(&mut encoder, base, composite, size);
    gpu.queue.submit([encoder.finish()]);
}

fn copy_base_to_composite(
    encoder: &mut wgpu::CommandEncoder,
    base: &wgpu::Texture,
    composite: &wgpu::Texture,
    size: wgpu::Extent3d,
) {
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: base,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: composite,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        size,
    );
}

fn fx_pipeline(
    gpu: &GpuContext,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    entry: &str,
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::RenderPipeline {
    gpu.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("fx_vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(entry),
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
        })
}

fn clamp_rect_i(rect: RectI, width: u32, height: u32) -> RectI {
    let x0 = rect.x.max(0);
    let y0 = rect.y.max(0);
    let x1 = rect.right().min(width as i32);
    let y1 = rect.bottom().min(height as i32);
    RectI::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

fn align_up(value: usize, align: usize) -> usize {
    value.div_ceil(align) * align
}

/// Pack the frame rows (BGRA8 or RGBA16F) padded to 256 bytes.
fn pack_frame(frame: &CapturedFrame) -> (Vec<u8>, u32) {
    let bpp = frame.format.bytes_per_pixel();
    let row = frame.width as usize * bpp;
    let padded = align_up(row, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
    let mut data = vec![0u8; padded * frame.height as usize];
    for y in 0..frame.height as usize {
        let src = &frame.bytes[y * frame.stride..y * frame.stride + row];
        data[y * padded..y * padded + row].copy_from_slice(src);
    }
    (data, padded as u32)
}
