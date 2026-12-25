//! Headless HDR adapter/surface diagnostics.
//!
//! Kept in the wgpu renderer so the application never imports `wgpu` directly.

use std::sync::Arc;

use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::NATIVE_BACKENDS;

pub fn hdr_report(event_loop: &ActiveEventLoop) -> Result<Vec<String>, String> {
    let mut out = Vec::new();

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = NATIVE_BACKENDS;
    let instance = wgpu::Instance::new(desc);

    for adapter in pollster::block_on(instance.enumerate_adapters(NATIVE_BACKENDS)) {
        let info = adapter.get_info();
        out.push(format!(
            "adapter: {} [{:?}/{:?}]",
            info.name, info.backend, info.device_type
        ));
        let limits = adapter.limits();
        out.push(format!(
            "  max_texture_dimension_2d={} max_buffer_size={}",
            limits.max_texture_dimension_2d, limits.max_buffer_size
        ));
    }

    for (i, monitor) in event_loop.available_monitors().enumerate() {
        let size = monitor.size();
        out.push(format!(
            "monitor[{i}]: {:?} {}x{} scale={:.2}",
            monitor.name(),
            size.width,
            size.height,
            monitor.scale_factor()
        ));
    }

    let window = Arc::new(
        event_loop
            .create_window(
                Window::default_attributes()
                    .with_title("IrisPick HDR probe")
                    .with_visible(false),
            )
            .map_err(|e| format!("create_window: {e}"))?,
    );
    let surface = instance
        .create_surface(window)
        .map_err(|e| format!("create_surface: {e}"))?;

    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .map_err(|e| format!("request_adapter: {e}"))?;
    let info = adapter.get_info();
    out.push(format!(
        "surface adapter: {} [{:?}]",
        info.name, info.backend
    ));

    let caps = surface.get_capabilities(&adapter);
    out.push(format!("surface formats: {:?}", caps.formats));
    out.push(format!("present modes: {:?}", caps.present_modes));
    out.push(format!("alpha modes: {:?}", caps.alpha_modes));

    let mut hdr_surface = false;
    for fc in &caps.format_capabilities {
        out.push(format!("  {:?}: {:?}", fc.format, fc.color_spaces));
        if fc.format == wgpu::TextureFormat::Rgba16Float
            && fc
                .color_spaces
                .contains(wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR)
        {
            hdr_surface = true;
        }
    }
    out.push(format!(
        "HDR surface capability (informational; IrisPick renders SDR): {hdr_surface}"
    ));

    let hdr = surface.display_hdr_info(&adapter);
    out.push(format!(
        "display_hdr_info: coarse={:?} luminance={:?} headroom={:?} bits_per_color={:?} chromaticity={:?}",
        hdr.coarse, hdr.luminance, hdr.headroom, hdr.bits_per_color, hdr.chromaticity
    ));

    Ok(out)
}

/// Read a full texture back as tightly packed rows of raw bytes.
///
/// Diagnostics only (`--zero-copy-probe` compares an imported shared capture
/// against a CPU capture of the same screen). `bytes_per_pixel` must match
/// the texture format; no swizzle or colour conversion happens here.
pub fn read_texture_bytes(
    gpu: &crate::GpuContext,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
) -> Result<Vec<u8>, String> {
    let row = width as usize * bytes_per_pixel as usize;
    let bytes_per_row = row.div_ceil(256) * 256;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zero-copy-readback"),
        size: (bytes_per_row * height as usize) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("zero-copy-readback"),
        });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row as u32),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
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

    let mut out = vec![0u8; row * height as usize];
    for (dst, src) in out.chunks_exact_mut(row).zip(data.chunks(bytes_per_row)) {
        dst.copy_from_slice(&src[..row]);
    }
    drop(data);
    buffer.unmap();
    Ok(out)
}
