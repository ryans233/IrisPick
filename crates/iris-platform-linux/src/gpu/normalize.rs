//! Convert an imported PipeWire plane to an opaque texture owned by the renderer.

use wgpu::{ErrorFilter, TextureFormat};

pub(super) fn normalize(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &wgpu::Texture,
) -> Result<wgpu::Texture, String> {
    let format = match source.format() {
        TextureFormat::Rgb10a2Unorm => TextureFormat::Rgba16Float,
        TextureFormat::Bgra8Unorm | TextureFormat::Rgba8Unorm => TextureFormat::Bgra8UnormSrgb,
        other => return Err(format!("unsupported PipeWire texture format {other:?}")),
    };
    let oom = device.push_error_scope(ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(ErrorFilter::Internal);
    let validation = device.push_error_scope(ErrorFilter::Validation);
    let hdr = format == TextureFormat::Rgba16Float;
    // SDR samples already contain sRGB codes. Render through the plain UNORM
    // view to keep those bytes intact while forcing the padding channel opaque.
    let render_format = format.remove_srgb_suffix();
    let output = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pipewire-frame"),
        size: source.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: if hdr {
            &[]
        } else {
            &[TextureFormat::Bgra8Unorm]
        },
    });
    let target = output.create_view(&wgpu::TextureViewDescriptor {
        format: Some(render_format),
        ..Default::default()
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("pipewire-normalize"),
        source: wgpu::ShaderSource::Wgsl(include_str!("normalize.wgsl").into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pipewire-normalize"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(if hdr { "pq_to_scrgb" } else { "opaque_sdr" }),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: render_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let view = source.create_view(&Default::default());
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::TextureView(&view),
    }];
    let lut;
    if hdr {
        let bytes = crate::pipewire_capture::PQ_LUT.map(f32::to_ne_bytes);
        lut = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pipewire-pq-lut"),
            size: std::mem::size_of_val(&bytes) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&lut, 0, bytes.as_flattened());
        entries.push(wgpu::BindGroupEntry {
            binding: 1,
            resource: lut.as_entire_binding(),
        });
    }
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pipewire-normalize"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pipewire-normalize"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
    queue.submit([encoder.finish()]);
    // The producer can reuse the DMA-BUF as soon as we return. Drain the
    // queue before reporting errors, even if submission validation failed.
    let finished = device.poll(wgpu::PollType::wait_indefinitely());
    for scope in [validation, internal, oom] {
        if let Some(error) = futures_lite::future::block_on(scope.pop()) {
            return Err(format!("PipeWire GPU conversion: {error}"));
        }
    }
    finished.map_err(|err| format!("waiting for PipeWire GPU conversion: {err}"))?;
    Ok(output)
}
