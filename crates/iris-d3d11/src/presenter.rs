//! Minimal UI-only presenter: composes the egui target over black and presents
//! it to a swapchain. Used by `SimpleWindow` so settings/about windows do not
//! build the full canvas/effects/mask pipeline set.

use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::canvas::{
    COMP_PS, FULLSCREEN_VS, no_cull, pixel_shader, sampler, srv, texture2d, vertex_shader,
};
use crate::{D3d11Device, D3d11Surface};

pub(crate) struct D3d11UiPresenter {
    gpu: D3d11Device,
    fullscreen_vs: ID3D11VertexShader,
    comp_ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    no_cull: ID3D11RasterizerState,
    black: ID3D11ShaderResourceView,
}

impl D3d11UiPresenter {
    pub fn new(gpu: &D3d11Device) -> Result<Self, String> {
        let device = &gpu.device;
        let fullscreen_vs = vertex_shader(device, FULLSCREEN_VS)?;
        let comp_ps = pixel_shader(device, COMP_PS)?;
        let sampler = sampler(device)?;
        let no_cull = no_cull(device)?;

        let black_px = [0u8; 4];
        let black_data = D3D11_SUBRESOURCE_DATA {
            pSysMem: black_px.as_ptr() as *const core::ffi::c_void,
            SysMemPitch: 4,
            SysMemSlicePitch: 0,
        };
        let black_texture = texture2d(
            gpu,
            1,
            1,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_USAGE_IMMUTABLE,
            D3D11_BIND_SHADER_RESOURCE.0 as u32,
            0,
            Some(&black_data),
        )?;
        let black = srv(gpu, &black_texture, None)?;
        Ok(Self {
            gpu: gpu.clone_handle(),
            fullscreen_vs,
            comp_ps,
            sampler,
            no_cull,
            black,
        })
    }

    pub fn present_ui(&self, surface: &D3d11Surface, ui: &ID3D11ShaderResourceView) -> bool {
        let Some(rtv) = surface.render_target() else {
            return false;
        };
        let (sw, sh) = surface.size();
        let ctx = self.gpu.context.clone();
        unsafe {
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None::<&ID3D11DepthStencilView>);
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: sw.max(1) as f32,
                Height: sh.max(1) as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            ctx.RSSetViewports(Some(&[vp]));
            ctx.VSSetShader(&self.fullscreen_vs, None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.RSSetState(&self.no_cull);
            ctx.PSSetShader(&self.comp_ps, None);
            ctx.PSSetShaderResources(0, Some(&[Some(self.black.clone()), Some(ui.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.OMSetBlendState(None, Some(&[0.0; 4]), 0xFFFF_FFFF);
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None, None]));
        }
        surface.present(false)
    }
}
