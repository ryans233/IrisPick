//! DXGI shared-texture import for the zero-copy capture path.
//!
//! FRAGILE EDGE: this is the repo's most wgpu-version-sensitive code. It uses
//! the semi-internal HAL surface (`as_hal`, `texture_from_raw`,
//! `create_texture_from_hal`), whose signatures have changed across wgpu
//! releases. After ANY wgpu version bump, re-verify this importer first and
//! run `--zero-copy-probe` on an HDR display before shipping.

use iris_core::frame::SharedTexture;
use iris_gpu_api::{ImportedFrame, SharedTextureImporter};

/// Imports an NT-shared capture texture (FP16 scRGB or BGRA8 sRGB) as a wgpu
/// texture; `SharedTexture::format` picks the descriptor format.
pub struct WindowsImporter;

impl SharedTextureImporter for WindowsImporter {
    fn import(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        shared: SharedTexture,
        width: u32,
        height: u32,
    ) -> Result<ImportedFrame, String> {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

        let format = match shared.format() {
            iris_core::frame::FrameFormat::Rgba16FloatScRgb => wgpu::TextureFormat::Rgba16Float,
            iris_core::frame::FrameFormat::Bgra8Srgb => wgpu::TextureFormat::Bgra8UnormSrgb,
        };
        let hal_device = unsafe { device.as_hal::<wgpu::hal::dx12::Api>() }
            .ok_or_else(|| "device has no DX12 hal".to_string())?;
        let raw = hal_device.raw_device();

        let handle = shared.raw();
        let mut resource: Option<ID3D12Resource> = None;
        unsafe { raw.OpenSharedHandle(HANDLE(handle as *mut core::ffi::c_void), &mut resource) }
            .map_err(|e| format!("OpenSharedHandle: {e}"))?;
        let resource =
            resource.ok_or_else(|| "OpenSharedHandle returned no resource".to_string())?;

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let hal_texture = unsafe {
            wgpu::hal::dx12::Device::texture_from_raw(
                resource,
                format,
                wgpu::TextureDimension::D2,
                size,
                1,
                1,
            )
        };
        let desc = wgpu::TextureDescriptor {
            label: Some("shared-frame"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        };
        Ok(ImportedFrame::Texture(unsafe {
            device.create_texture_from_hal::<wgpu::hal::dx12::Api>(
                hal_texture,
                &desc,
                wgpu::TextureUses::UNINITIALIZED,
            )
        }))
    }
}
