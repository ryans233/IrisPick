//! Offscreen PipeWire import checks using a synthetic linear DMA-BUF.

use std::time::Duration;

use ash::vk;
use futures_lite::future::block_on;
use half::f16;
use iris_core::frame::FrameFormat;
use iris_gpu_api::{ImportedFrame, SharedTextureImporter};
use pipewire::spa::param::video::VideoFormat;
use wgpu::TextureFormat;

use super::{
    AllocatedDmabuf, DRM_FORMAT_MOD_LINEAR, DmabufAllocator, LinuxImporter, import_pipewire,
    pipewire_texture,
};
use crate::pipewire_capture::{CaptureMode, convert_frame};

const WIDTH: u32 = 63;
const HEIGHT: u32 = 17;

fn write_plane(plane: &AllocatedDmabuf, bytes: &[u8]) {
    // SAFETY: This allocation is host-visible and coherent. The input ends
    // at the last pixel in its final row, and no GPU work is in flight.
    unsafe {
        let ptr = plane
            .device
            .map_memory(
                plane.memory,
                plane.offset,
                bytes.len() as u64,
                vk::MemoryMapFlags::empty(),
            )
            .unwrap();
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
        plane.device.unmap_memory(plane.memory);
    }
}

fn readback(device: &wgpu::Device, queue: &wgpu::Queue, image: &wgpu::Texture) -> Vec<u8> {
    let row = WIDTH * image.format().block_copy_size(None).unwrap();
    let pitch = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(pitch * HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        image.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(pitch),
                ..Default::default()
            },
        },
        image.size(),
    );
    queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |result| result.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(10)),
        })
        .unwrap();
    let data = buffer.get_mapped_range(..).unwrap();
    data.chunks_exact(pitch as usize)
        .flat_map(|line| &line[..row as usize])
        .copied()
        .collect()
}

fn pattern(mode: CaptureMode, stride: usize) -> Vec<u8> {
    let mut bytes = vec![0xa5; stride * (HEIGHT as usize - 1) + WIDTH as usize * 4];
    for i in 0..WIDTH * HEIGHT {
        let word = match mode {
            // Cover every PQ code, then primaries outside the sRGB gamut.
            // The high two bits are padding and must not affect alpha.
            CaptureMode::Hdr => {
                let rgb = if i < 1024 {
                    i | (i << 10) | (i << 20)
                } else {
                    1023 << (10 * (i % 3))
                };
                rgb | ((i % 4) << 30)
            }
            // Distinct channel values, including the ignored high byte.
            CaptureMode::Sdr => i.wrapping_mul(0x9e37_79b9),
        };
        let pos = (i / WIDTH) as usize * stride + (i % WIDTH) as usize * 4;
        bytes[pos..pos + 4].copy_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn check_scrgb(actual: &[u8], expected: &[u8]) {
    for (i, (got, want)) in actual
        .as_chunks::<2>()
        .0
        .iter()
        .zip(expected.as_chunks::<2>().0)
        .enumerate()
    {
        let got = f16::from_le_bytes(*got);
        let want = f16::from_le_bytes(*want);
        if i % 4 == 3 {
            assert_eq!(got, f16::ONE);
        } else {
            // Fused multiply-add can shift a result by one FP16 ULP.
            assert!(
                got == want || got.to_bits().abs_diff(want.to_bits()) <= 1,
                "pixel {}, channel {}: {got} vs {want}",
                i / 4,
                i % 4,
            );
        }
    }
}

#[test]
fn dropping_an_unclaimed_frame_releases_the_capture_worker() {
    let (shared, rx) = pipewire_texture(FrameFormat::Bgra8Srgb);
    drop(shared);
    assert!(matches!(
        rx.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
}

#[test]
#[ignore = "requires a Vulkan GPU with mappable linear DMA-BUF export and import"]
fn pipewire_dmabuf_matches_cpu_after_source_reuse() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let adapter = block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF,
        ..Default::default()
    }))
    .unwrap();
    // An expired stream must reject a late importer even if the frame
    // itself is still alive.
    let (stale, rx) = pipewire_texture(FrameFormat::Bgra8Srgb);
    drop(rx);
    assert!(
        LinuxImporter
            .import(&device, &queue, stale, WIDTH, HEIGHT)
            .is_err()
    );

    let allocator = DmabufAllocator::new(None).unwrap();
    for (format, vk_format, fourcc, spa_format, mode) in [
        (
            TextureFormat::Rgb10a2Unorm,
            vk::Format::A2B10G10R10_UNORM_PACK32,
            *b"XB30",
            VideoFormat::xBGR_210LE,
            CaptureMode::Hdr,
        ),
        (
            TextureFormat::Bgra8Unorm,
            vk::Format::B8G8R8A8_UNORM,
            *b"XR24",
            VideoFormat::BGRx,
            CaptureMode::Sdr,
        ),
        (
            TextureFormat::Rgba8Unorm,
            vk::Format::R8G8B8A8_UNORM,
            *b"XB24",
            VideoFormat::RGBx,
            CaptureMode::Sdr,
        ),
    ] {
        // Reserve at least one padding pixel. All three source formats
        // have four bytes per pixel, including packed 10-bit HDR.
        let frame_format = if mode == CaptureMode::Hdr {
            FrameFormat::Rgba16FloatScRgb
        } else {
            FrameFormat::Bgra8Srgb
        };
        let plane = allocator
            .try_allocate_with_modifier(
                WIDTH + 1,
                HEIGHT,
                u32::from_le_bytes(fourcc),
                vk_format,
                // The allocator checks the raw pitch. Packed PQ uses the
                // same four-byte stride as BGRA8 before GPU conversion.
                FrameFormat::Bgra8Srgb,
                vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC,
                DRM_FORMAT_MOD_LINEAR,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )
            .unwrap();
        let mut bytes = pattern(mode, plane.stride as usize);
        let convert = || {
            convert_frame(
                &bytes,
                0,
                plane.stride as i32,
                WIDTH as usize,
                HEIGHT as usize,
                spa_format,
                mode,
            )
        };
        let expected = convert().unwrap();
        write_plane(&plane, &bytes);
        // Simulate an incompatible renderer. It must receive the original
        // CPU pixels, but the strict zero-copy probe must reject the result.
        std::thread::scope(|scope| {
            let (shared, rx) = pipewire_texture(frame_format);
            let renderer =
                scope.spawn(|| LinuxImporter.import(&device, &queue, shared, WIDTH, HEIGHT));
            let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            request.finish(Err("unsupported import".into()), convert);
            let fallback = renderer.join().unwrap().unwrap();
            assert!(
                matches!(&fallback, ImportedFrame::CpuFallback {bytes, ..} if **bytes == expected)
            );
            assert_eq!(fallback.into_texture().unwrap_err(), "unsupported import");
        });

        let image = std::thread::scope(|scope| {
            let (shared, rx) = pipewire_texture(frame_format);
            let renderer =
                scope.spawn(|| LinuxImporter.import(&device, &queue, shared, WIDTH, HEIGHT));
            let request = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let result = import_pipewire(
                &request.device,
                &request.queue,
                plane.as_fd(),
                (WIDTH, HEIGHT),
                format,
                plane.stride,
                plane.offset,
            );
            request.finish(result, || panic!("unexpected CPU read"));
            renderer.join().unwrap().unwrap().into_texture().unwrap()
        });

        // A PipeWire producer can reuse the source immediately on return.
        bytes.fill(0);
        write_plane(&plane, &bytes);
        assert_eq!((image.width(), image.height()), (WIDTH, HEIGHT));
        let actual = readback(&device, &queue, &image);
        assert_eq!(actual.len(), expected.len());
        if mode == CaptureMode::Sdr {
            assert_eq!(image.format(), TextureFormat::Bgra8UnormSrgb);
            for (i, (gpu, cpu)) in actual
                .as_chunks::<4>()
                .0
                .iter()
                .zip(expected.as_chunks::<4>().0)
                .enumerate()
            {
                assert_eq!(gpu, cpu, "{format:?} pixel {i}");
            }
        } else {
            assert_eq!(image.format(), TextureFormat::Rgba16Float);
            check_scrgb(&actual, &expected);
        }
    }
}
