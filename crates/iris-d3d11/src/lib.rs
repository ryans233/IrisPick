//! Lightweight D3D11 presentation backend.
//!
//! A single D3D11 device is kept resident for capture and presentation.
//! This crate follows that model for IrisPick's overlay: a ~17 MB working-set
//! D3D11 device (the driver still commits per-device VRAM; see
//! `renderer.rs`) replaces the ~205 MB wgpu/DX12 device while keeping the
//! same 8-bit sRGB canvas, tone map, annotation masks and egui layer.

#![cfg(windows)]

mod canvas;
mod egui;
mod presenter;
mod renderer;
#[cfg(test)]
mod shader_freshness;
mod simple_window;

use windows::Win32::Foundation::{DXGI_STATUS_OCCLUDED, HWND};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11Device1, ID3D11DeviceContext,
    ID3D11RenderTargetView, ID3D11Resource, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_DISCARD, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1, IDXGISwapChain1,
};
use windows::core::Interface;

pub use canvas::D3d11Canvas;
pub use egui::{D3d11Ui, UiTextureFormat};
pub use renderer::{D3d11Host, D3d11Renderer};
pub use simple_window::{D3d11SimpleWindow, D3d11WindowHost};

/// D3D11 device + immediate context shared by every pass of one overlay.
pub struct D3d11Device {
    pub(crate) device: ID3D11Device,
    pub(crate) device1: ID3D11Device1,
    pub(crate) context: ID3D11DeviceContext,
}

impl D3d11Device {
    /// Create a hardware device with BGRA support (needed by DXGI swapchains).
    /// `adapter_luid` binds the device to the adapter owning the capture
    /// monitor — shared NT-handle textures are per-adapter, so a device on
    /// another GPU cannot open them; `0` uses the default adapter. Internal
    /// threading optimisations are disabled to match the capture device's low
    /// idle footprint.
    pub fn new(adapter_luid: u64) -> Result<Self, String> {
        let (adapter, driver) = match find_adapter(adapter_luid)? {
            Some(adapter) => (Some(adapter), D3D_DRIVER_TYPE_UNKNOWN),
            None => (
                None,
                windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            ),
        };
        let mut device = None;
        let mut context = None;
        let mut level = D3D_FEATURE_LEVEL_11_0;
        unsafe {
            D3D11CreateDevice(
                adapter.as_ref(),
                driver,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT
                    | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
            .map_err(|e| format!("D3D11CreateDevice: {e}"))?;
        }
        let device = device.ok_or_else(|| "no D3D11 device".to_string())?;
        let context = context.ok_or_else(|| "no D3D11 context".to_string())?;
        let device1 = device
            .cast()
            .map_err(|e| format!("cast ID3D11Device1: {e}"))?;
        log::info!(
            "d3d11 backend: device ready, feature level 0x{:x}, adapter luid 0x{:x}",
            level.0,
            adapter_luid
        );
        Ok(Self {
            device,
            device1,
            context,
        })
    }

    fn dxgi_factory() -> Result<windows::Win32::Graphics::Dxgi::IDXGIFactory2, String> {
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
            .map_err(|e| format!("CreateDXGIFactory2: {e}"))
    }

    /// Cheap COM-handle clone for passing the device across backend helpers.
    pub fn clone_handle(&self) -> Self {
        Self {
            device: self.device.clone(),
            device1: self.device1.clone(),
            context: self.context.clone(),
        }
    }
}

/// Resolve a monitor adapter LUID to its DXGI adapter. `None` for `0` (use the
/// default adapter) and when no adapter matches — a detached monitor can keep
/// a stale LUID alive in `MonitorInfo`.
fn find_adapter(luid: u64) -> Result<Option<IDXGIAdapter>, String> {
    if luid == 0 {
        return Ok(None);
    }
    let factory: IDXGIFactory1 = D3d11Device::dxgi_factory()
        .ok()
        .and_then(|factory| factory.cast().ok())
        .ok_or_else(|| "no DXGI factory".to_string())?;
    for index in 0.. {
        let adapter: IDXGIAdapter1 = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(_) => break,
        };
        let desc = unsafe { adapter.GetDesc1() }.map_err(|e| format!("GetDesc1: {e}"))?;
        let value =
            ((desc.AdapterLuid.HighPart as u32 as u64) << 32) | desc.AdapterLuid.LowPart as u64;
        if value == luid {
            return Ok(Some(
                adapter
                    .cast()
                    .map_err(|e| format!("cast IDXGIAdapter: {e}"))?,
            ));
        }
    }
    log::warn!("d3d11 backend: adapter luid 0x{luid:x} not found; using default adapter");
    Ok(None)
}

pub struct D3d11Surface {
    swapchain: IDXGISwapChain1,
    backbuffer: Option<ID3D11Texture2D>,
    rtv: Option<ID3D11RenderTargetView>,
    width: u32,
    height: u32,
}

/// Swap effect of an HWND swapchain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SurfaceMode {
    /// Flip model. Lower latency; a fullscreen window may be promoted to an
    /// independent-flip scanout.
    Flip,
    /// BitBlt model. DWM always composites the window, so a fullscreen window
    /// can never become an independent-flip scanout. Required for the overlay:
    /// independent flip makes the monitor enter/exit its variable-refresh mode
    /// (FreeSync/G-Sync) whenever the screenshot UI appears or closes, and the
    /// mode switch is visible as a hitch.
    Composited,
}

impl D3d11Surface {
    pub fn new(
        device: &D3d11Device,
        hwnd: isize,
        width: u32,
        height: u32,
        mode: SurfaceMode,
    ) -> Result<Self, String> {
        let factory = D3d11Device::dxgi_factory()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: match mode {
                SurfaceMode::Flip => DXGI_SWAP_EFFECT_FLIP_DISCARD,
                SurfaceMode::Composited => DXGI_SWAP_EFFECT_DISCARD,
            },
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };
        let swapchain = unsafe {
            factory.CreateSwapChainForHwnd(
                &device.device,
                HWND(hwnd as *mut core::ffi::c_void),
                &desc,
                None,
                None::<&windows::Win32::Graphics::Dxgi::IDXGIOutput>,
            )
        }
        .map_err(|e| format!("CreateSwapChainForHwnd: {e}"))?;
        let mut surface = Self {
            swapchain,
            backbuffer: None,
            rtv: None,
            width: 0,
            height: 0,
        };
        surface.resize(device, width, height)?;
        Ok(surface)
    }

    /// Resize the back buffer. Called on DPI/monitor changes and on the park
    /// trim (1×1) / warm restart path.
    pub fn resize(&mut self, device: &D3d11Device, width: u32, height: u32) -> Result<(), String> {
        if self.width == width && self.height == height && self.rtv.is_some() {
            return Ok(());
        }
        self.rtv = None;
        self.backbuffer = None;
        unsafe {
            self.swapchain
                .ResizeBuffers(
                    2,
                    width.max(1),
                    height.max(1),
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
                .map_err(|e| format!("ResizeBuffers: {e}"))?;
            let backbuffer: ID3D11Texture2D = self
                .swapchain
                .GetBuffer(0)
                .map_err(|e| format!("GetBuffer: {e}"))?;
            let resource: ID3D11Resource = backbuffer.cast().map_err(|e| format!("cast: {e}"))?;
            let mut rtv = None;
            device
                .device
                .CreateRenderTargetView(&resource, None, Some(&mut rtv))
                .map_err(|e| format!("CreateRenderTargetView: {e}"))?;
            self.rtv = rtv;
            self.backbuffer = Some(backbuffer);
        }
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn render_target(&self) -> Option<&ID3D11RenderTargetView> {
        self.rtv.as_ref()
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Present the composed back buffer. `DXGI_PRESENT_TEST` is used by callers
    /// that need an acquire-style readiness check without flipping.
    pub fn present(&self, test: bool) -> bool {
        let flags = if test {
            windows::Win32::Graphics::Dxgi::DXGI_PRESENT_TEST
        } else {
            windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0)
        };
        let hr = unsafe { self.swapchain.Present(0, flags) };
        // DXGI_STATUS_OCCLUDED is a success HRESULT, but the frame was
        // discarded. Reporting it as presented reveals a black swapchain on
        // the first shot; keep retrying until the window is composited.
        hr.is_ok() && hr != DXGI_STATUS_OCCLUDED
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_SHARED,
        D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
    use windows::Win32::Graphics::Dxgi::{
        DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIResource1,
    };

    #[test]
    fn shared_capture_texture_can_be_sampled() {
        let producer = D3d11Device::new(0).unwrap();
        let renderer = D3d11Device::new(0).unwrap();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 8,
            Height: 4,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                as u32,
        };
        let mut texture = None;
        unsafe {
            producer
                .device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .unwrap();
        }
        let texture = texture.unwrap();
        let resource: IDXGIResource1 = texture.cast().unwrap();
        let handle = unsafe {
            resource.CreateSharedHandle(
                None,
                DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
                windows::core::PCWSTR::null(),
            )
        }
        .unwrap();
        let opened: ID3D11Texture2D =
            unsafe { renderer.device1.OpenSharedResource1(handle) }.unwrap();
        let view = crate::canvas::srv(&renderer, &opened, None).unwrap();
        let _ = view;
    }

    #[test]
    fn trim_then_restart_reallocates_frame() {
        use std::sync::Arc;

        use iris_core::color::ColorState;
        use iris_core::frame::{CapturedFrame, FrameFormat, MonitorInfo};
        use iris_core::geometry::RectI;

        let device = D3d11Device::new(0).unwrap();
        let mut canvas = crate::D3d11Canvas::new(&device).unwrap();
        let frame = CapturedFrame {
            width: 8,
            height: 4,
            stride: 32,
            format: FrameFormat::Bgra8Srgb,
            bytes: Arc::from(vec![40u8; 8 * 4 * 4].into_boxed_slice()),
            shared: None,
            monitor: MonitorInfo {
                id: 0,
                device_name: String::new(),
                bounds_phys: RectI::new(0, 0, 8, 4),
                work_phys: RectI::new(0, 0, 8, 4),
                scale: 1.0,
                hdr: None,
                native_handle: 0,
                adapter_luid: 0,
            },
            color_state: ColorState::SDR,
        };
        canvas.upload_frame(&frame).unwrap();
        assert_eq!(
            canvas
                .read_base_crop(RectI::new(0, 0, 8, 4))
                .unwrap()
                .1
                .len(),
            8 * 4 * 4
        );

        canvas.trim();
        assert!(canvas.read_base_crop(RectI::new(0, 0, 8, 4)).is_err());

        // `frame_size` survives trim so the caller can restore; the targets
        // themselves must be recreated before the next frame is drawn.
        canvas.set_size(8, 4).unwrap();
        canvas.upload_frame(&frame).unwrap();
        assert_eq!(
            canvas
                .read_base_crop(RectI::new(0, 0, 8, 4))
                .unwrap()
                .1
                .len(),
            8 * 4 * 4
        );
    }
}
