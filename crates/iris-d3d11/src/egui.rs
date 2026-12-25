//! Minimal D3D11 renderer for egui's tessellated meshes.
//!
//! egui-wgpu renders into an offscreen texture which the canvas composites.
//! This module fills the same role without allocating a wgpu/DX12 device.

use std::collections::HashMap;

/// `Color32` and epaint `Vertex` are `repr(C)` byte layouts without a
/// bytemuck `Pod` impl; view their storage directly for the dynamic buffers.
unsafe fn bytes_of_slice<T>(slice: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr() as *const u8, std::mem::size_of_val(slice)) }
}

use egui::TexturesDelta;
use egui::epaint::{ClippedPrimitive, ImageData, Primitive, Vertex};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::D3d11Device;

const EGUI_VS: &[u8] = include_bytes!("../shaders/egui_vs.cso");
const EGUI_PS: &[u8] = include_bytes!("../shaders/egui_ps.cso");

/// Pixel layout of the egui target (same as the wgpu `Hud` target).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiTextureFormat {
    Bgra8,
}
struct Texture {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

struct DynamicBuffer {
    buffer: ID3D11Buffer,
    capacity: usize,
}

pub struct D3d11Ui {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    layout_state: ID3D11RasterizerState,
    locals: ID3D11Buffer,
    vertices: Option<DynamicBuffer>,
    indices: Option<DynamicBuffer>,
    textures: HashMap<egui::TextureId, Texture>,
    target: Option<crate::canvas::Target>,
    size: (u32, u32),
}

impl D3d11Ui {
    pub fn new(gpu: &D3d11Device) -> Result<Self, String> {
        let device = &gpu.device;
        let mut vs = None;
        let mut ps = None;
        unsafe {
            device
                .CreateVertexShader(EGUI_VS, None, Some(&mut vs))
                .map_err(|e| format!("egui CreateVertexShader: {e}"))?;
            device
                .CreatePixelShader(EGUI_PS, None, Some(&mut ps))
                .map_err(|e| format!("egui CreatePixelShader: {e}"))?;
        }
        let vs = vs.ok_or_else(|| "no egui vertex shader".to_string())?;
        let ps = ps.ok_or_else(|| "no egui pixel shader".to_string())?;
        let desc = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("POSITION"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 8,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("COLOR"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32_UINT,
                InputSlot: 0,
                AlignedByteOffset: 16,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
        ];
        let mut layout = None;
        unsafe {
            device
                .CreateInputLayout(&desc, EGUI_VS, Some(&mut layout))
                .map_err(|e| format!("egui CreateInputLayout: {e}"))?;
        }
        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ..Default::default()
        };
        let mut sampler = None;
        let mut blend = None;
        let mut layout_state = None;
        unsafe {
            device
                .CreateSamplerState(&sampler_desc, Some(&mut sampler))
                .map_err(|e| format!("egui CreateSamplerState: {e}"))?;
            let blend_desc = D3D11_BLEND_DESC {
                RenderTarget: [D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: D3D11_BLEND_ONE,
                    DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                }; 8],
                ..Default::default()
            };
            device
                .CreateBlendState(&blend_desc, Some(&mut blend))
                .map_err(|e| format!("egui CreateBlendState: {e}"))?;
            let raster = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                ScissorEnable: true.into(),
                ..Default::default()
            };
            device
                .CreateRasterizerState(&raster, Some(&mut layout_state))
                .map_err(|e| format!("egui CreateRasterizerState: {e}"))?;
        }
        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut locals = None;
        unsafe {
            device
                .CreateBuffer(&cb_desc, None, Some(&mut locals))
                .map_err(|e| format!("egui CreateBuffer(locals): {e}"))?;
        }
        Ok(Self {
            vs,
            ps,
            layout: layout.ok_or_else(|| "no egui input layout".to_string())?,
            sampler: sampler.ok_or_else(|| "no egui sampler".to_string())?,
            blend: blend.ok_or_else(|| "no egui blend state".to_string())?,
            layout_state: layout_state.ok_or_else(|| "no egui rasterizer state".to_string())?,
            locals: locals.ok_or_else(|| "no egui locals buffer".to_string())?,
            vertices: None,
            indices: None,
            textures: HashMap::new(),
            target: None,
            size: (0, 0),
        })
    }

    pub fn resize(&mut self, gpu: &D3d11Device, width: u32, height: u32) -> Result<(), String> {
        if self.size == (width, height) && self.target.is_some() {
            return Ok(());
        }
        self.size = (width, height);
        self.target = Some(crate::canvas::target(gpu, width.max(1), height.max(1))?);
        Ok(())
    }

    pub fn view(&self) -> Option<&ID3D11ShaderResourceView> {
        self.target.as_ref().map(|t| &t.srv)
    }

    pub fn apply_delta(&mut self, gpu: &D3d11Device, delta: &TexturesDelta) -> Result<(), String> {
        for id in &delta.free {
            self.textures.remove(id);
        }
        for (id, updates) in &delta.set {
            for update in updates {
                let (w, h, pixels) = match &update.image {
                    ImageData::Color(image) => (
                        image.size[0] as u32,
                        image.size[1] as u32,
                        unsafe { bytes_of_slice(&image.pixels) }.to_vec(),
                    ),
                };
                if let Some(pos) = update.pos
                    && let Some(tex) = self.textures.get(id)
                {
                    self.update_region(gpu, tex, pos, w, h, &pixels)?;
                    continue;
                }
                let data = D3D11_SUBRESOURCE_DATA {
                    pSysMem: pixels.as_ptr() as *const core::ffi::c_void,
                    SysMemPitch: w * 4,
                    SysMemSlicePitch: 0,
                };
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w.max(1),
                    Height: h.max(1),
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut texture = None;
                unsafe {
                    gpu.device
                        .CreateTexture2D(&desc, Some(&data), Some(&mut texture))
                        .map_err(|e| format!("egui CreateTexture2D: {e}"))?;
                }
                let texture = texture.ok_or_else(|| "no egui texture".to_string())?;
                let resource: ID3D11Resource = texture.cast().map_err(|e| e.to_string())?;
                let mut view = None;
                unsafe {
                    gpu.device
                        .CreateShaderResourceView(&resource, None, Some(&mut view))
                        .map_err(|e| format!("egui CreateShaderResourceView: {e}"))?;
                }
                self.textures.insert(
                    *id,
                    Texture {
                        texture,
                        view: view.ok_or_else(|| "no egui texture view".to_string())?,
                    },
                );
            }
        }
        Ok(())
    }

    fn update_region(
        &self,
        gpu: &D3d11Device,
        texture: &Texture,
        pos: [usize; 2],
        w: u32,
        h: u32,
        pixels: &[u8],
    ) -> Result<(), String> {
        let staging = crate::canvas::texture2d(
            gpu,
            w,
            h,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            D3D11_USAGE_STAGING,
            0,
            D3D11_CPU_ACCESS_WRITE.0 as u32,
            None,
        )?;
        let ctx = &gpu.context;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            ctx.Map(&staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))
                .map_err(|e| format!("egui Map(staging): {e}"))?;
            for (row, src) in (0..h as usize).zip(pixels.chunks_exact(w as usize * 4)) {
                let dst = (mapped.pData as *mut u8).add(row * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(src.as_ptr(), dst, w as usize * 4);
            }
            ctx.Unmap(&staging, 0);
            let dst: ID3D11Resource = texture.texture.clone().cast().map_err(|e| e.to_string())?;
            // Source box is in the staging texture's own coordinates; the
            // destination offset is passed separately to CopySubresourceRegion.
            let box_ = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: w,
                bottom: h,
                back: 1,
            };
            ctx.CopySubresourceRegion(
                &dst,
                0,
                pos[0] as u32,
                pos[1] as u32,
                0,
                &staging,
                0,
                Some(&box_),
            );
        }
        Ok(())
    }

    /// Rasterize one egui frame into the offscreen target.
    pub fn render(
        &mut self,
        gpu: &D3d11Device,
        ctx: &egui::Context,
        mut output: egui::FullOutput,
        screen_points: egui::Vec2,
    ) -> Result<(), String> {
        let target = match self.target.clone() {
            Some(t) => t,
            None => return Ok(()),
        };
        self.apply_delta(gpu, &output.textures_delta)?;
        output.textures_delta.clear();
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        let locals = [screen_points.x, screen_points.y, 0.0f32, 0.0];
        let device_ctx = &gpu.context;
        unsafe {
            device_ctx.UpdateSubresource(&self.locals, 0, None, locals.as_ptr() as *const _, 0, 0);
            device_ctx.OMSetRenderTargets(
                Some(&[Some(target.rtv.clone())]),
                None::<&ID3D11DepthStencilView>,
            );
            device_ctx.ClearRenderTargetView(&target.rtv, &[0.0, 0.0, 0.0, 0.0]);
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.size.0 as f32,
                Height: self.size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            device_ctx.RSSetViewports(Some(&[vp]));
            device_ctx.IASetInputLayout(&self.layout);
            device_ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            device_ctx.VSSetShader(&self.vs, None);
            device_ctx.PSSetShader(&self.ps, None);
            device_ctx.VSSetConstantBuffers(0, Some(&[Some(self.locals.clone())]));
            device_ctx.PSSetConstantBuffers(0, Some(&[Some(self.locals.clone())]));
            device_ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            device_ctx.RSSetState(&self.layout_state);
            device_ctx.OMSetBlendState(Some(&self.blend), Some(&[0.0; 4]), 0xFFFF_FFFF);
        }
        for primitive in primitives {
            let ClippedPrimitive {
                clip_rect,
                primitive,
            } = primitive;
            let mesh = match primitive {
                Primitive::Mesh(mesh) => mesh,
                Primitive::Callback(_) => continue,
            };
            if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                continue;
            }
            if !self.upload_vertices(gpu, &mesh.vertices)
                || !self.upload_indices(gpu, &mesh.indices)
            {
                continue;
            }
            let scale = output.pixels_per_point;
            let rect = RECT {
                left: (clip_rect.min.x * scale).floor() as i32,
                top: (clip_rect.min.y * scale).floor() as i32,
                right: (clip_rect.max.x * scale).ceil() as i32,
                bottom: (clip_rect.max.y * scale).ceil() as i32,
            };
            unsafe {
                device_ctx.RSSetScissorRects(Some(&[rect]));
                let vb = self.vertices.as_ref().unwrap().buffer.clone();
                let stride = size_of::<Vertex>() as u32;
                device_ctx.IASetVertexBuffers(0, 1, Some(&Some(vb)), Some(&stride), Some(&0));
                let ib = self.indices.as_ref().unwrap().buffer.clone();
                device_ctx.IASetIndexBuffer(&ib, DXGI_FORMAT_R32_UINT, 0);
                if let Some(tex) = self.textures.get(&mesh.texture_id) {
                    device_ctx.PSSetShaderResources(0, Some(&[Some(tex.view.clone())]));
                } else {
                    device_ctx.PSSetShaderResources(0, Some(&[None]));
                }
                device_ctx.DrawIndexed(mesh.indices.len() as u32, 0, 0);
            }
        }
        unsafe {
            device_ctx.PSSetShaderResources(0, Some(&[None]));
            device_ctx.OMSetBlendState(None, Some(&[0.0; 4]), 0xFFFF_FFFF);
        }
        Ok(())
    }

    fn upload_vertices(&mut self, gpu: &D3d11Device, vertices: &[Vertex]) -> bool {
        let needed = std::mem::size_of_val(vertices);
        if self
            .vertices
            .as_ref()
            .map(|b| b.capacity < needed)
            .unwrap_or(true)
        {
            self.vertices = Some(dynamic_buffer(
                gpu,
                needed.max(1024),
                D3D11_BIND_VERTEX_BUFFER.0 as u32,
            ));
        }
        let buffer = &self.vertices.as_ref().unwrap().buffer;
        map_write(gpu, buffer, unsafe { bytes_of_slice(vertices) })
    }

    fn upload_indices(&mut self, gpu: &D3d11Device, indices: &[u32]) -> bool {
        let needed = std::mem::size_of_val(indices);
        if self
            .indices
            .as_ref()
            .map(|b| b.capacity < needed)
            .unwrap_or(true)
        {
            self.indices = Some(dynamic_buffer(
                gpu,
                needed.max(1024),
                D3D11_BIND_INDEX_BUFFER.0 as u32,
            ));
        }
        let buffer = &self.indices.as_ref().unwrap().buffer;
        map_write(gpu, buffer, unsafe { bytes_of_slice(indices) })
    }
}

fn dynamic_buffer(gpu: &D3d11Device, bytes: usize, bind: u32) -> DynamicBuffer {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: bytes as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: bind,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
        StructureByteStride: 0,
    };
    let mut buffer = None;
    unsafe {
        gpu.device
            .CreateBuffer(&desc, None, Some(&mut buffer))
            .expect("CreateBuffer(dynamic)");
    }
    DynamicBuffer {
        buffer: buffer.expect("dynamic buffer"),
        capacity: bytes,
    }
}

fn map_write(gpu: &D3d11Device, buffer: &ID3D11Buffer, data: &[u8]) -> bool {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        if gpu
            .context
            .Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .is_err()
        {
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), mapped.pData as *mut u8, data.len());
        gpu.context.Unmap(buffer, 0);
    }
    true
}
