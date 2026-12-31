//! IOSurface -> Metal -> wgpu import for the HDR capture path.
//!
//! FRAGILE EDGE: this is the repo's most wgpu-version-sensitive code. It uses
//! the semi-internal HAL surface (`as_hal`, `texture_from_raw`,
//! `create_texture_from_hal`), whose signatures have changed across wgpu
//! releases. After ANY wgpu version bump, re-verify this importer first and
//! run `--zero-copy-probe` on an HDR display before shipping.

use std::ptr::NonNull;

use iris_core::frame::SharedTexture;
use iris_gpu_api::{ImportedFrame, SharedTextureImporter};
use objc2_core_foundation::CFRetained;
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetIOSurface};
use objc2_metal::{
    MTLDevice, MTLPixelFormat, MTLStorageMode, MTLTextureDescriptor, MTLTextureType,
    MTLTextureUsage,
};

pub struct MetalImporter;

impl SharedTextureImporter for MetalImporter {
    fn import(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        shared: SharedTexture,
        width: u32,
        height: u32,
    ) -> Result<ImportedFrame, String> {
        let (mtl_format, format) = match shared.format() {
            iris_core::frame::FrameFormat::Rgba16FloatScRgb => (
                MTLPixelFormat::RGBA16Float,
                wgpu::TextureFormat::Rgba16Float,
            ),
            // The SCK SDR path never shares today, but the import maps the
            // format anyway so `SharedTexture::format` stays authoritative.
            iris_core::frame::FrameFormat::Bgra8Srgb => (
                MTLPixelFormat::BGRA8Unorm_sRGB,
                wgpu::TextureFormat::Bgra8UnormSrgb,
            ),
        };
        let raw = shared.raw();
        let pixel = unsafe { &*(raw as *const CVPixelBuffer) };
        let surface = CVPixelBufferGetIOSurface(Some(pixel))
            .ok_or_else(|| "CVPixelBuffer has no IOSurface".to_string())?;

        let hal_device = unsafe { device.as_hal::<wgpu::hal::metal::Api>() }
            .ok_or_else(|| "device has no Metal hal".to_string())?;
        let metal = hal_device.raw_device();

        let descriptor = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                mtl_format,
                width as usize,
                height as usize,
                false,
            )
        };
        descriptor.setUsage(MTLTextureUsage::ShaderRead);
        descriptor.setStorageMode(MTLStorageMode::Shared);
        let texture = metal
            .newTextureWithDescriptor_iosurface_plane(&descriptor, &surface, 0)
            .ok_or_else(|| "newTextureWithDescriptor:iosurface:plane: failed".to_string())?;

        // The MTLTexture references the IOSurface, but the CVPixelBuffer owns
        // the mapping. Keep one retain until wgpu releases the imported texture.
        let kept = unsafe {
            CFRetained::<CVPixelBuffer>::retain(NonNull::new_unchecked(raw as *mut CVPixelBuffer))
        };
        let kept = CFRetained::into_raw(kept).as_ptr() as usize;
        let drop_callback = Some(Box::new(move || unsafe {
            let Some(ptr) = NonNull::new(kept as *mut CVPixelBuffer) else {
                return;
            };
            drop(CFRetained::<CVPixelBuffer>::from_raw(ptr));
        }) as wgpu::hal::DropCallback);

        let hal_texture = unsafe {
            wgpu::hal::metal::Device::texture_from_raw(
                texture,
                format,
                MTLTextureType::Type2D,
                1,
                1,
                wgpu::hal::CopyExtent {
                    width,
                    height,
                    depth: 1,
                },
                drop_callback,
            )
        };
        let desc = wgpu::TextureDescriptor {
            label: Some("mac-shared-frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        };
        Ok(ImportedFrame::Texture(unsafe {
            device.create_texture_from_hal::<wgpu::hal::metal::Api>(
                hal_texture,
                &desc,
                wgpu::TextureUses::UNINITIALIZED,
            )
        }))
    }
}
