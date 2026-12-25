//! 8-bit sRGB canvas: one-shot tone map, selection dim, annotation masks,
//! mosaic/blur effects and readback. Mirrors `iris_ui::canvas` with D3D11.

use std::mem::size_of;

use iris_core::color::ToneMapSettings;
use iris_core::frame::{CapturedFrame, FrameFormat};
use iris_core::geometry::{RectF, RectI};
use iris_core::mask::Mask;
use iris_core::render::{CanvasInfo, CompositeOp, MaskBlend};
use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_SRV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::{D3d11Device, D3d11Surface};

pub(crate) const FULLSCREEN_VS: &[u8] = include_bytes!("../shaders/fullscreen_vs.cso");
const TONEMAP_PS: &[u8] = include_bytes!("../shaders/tonemap_ps.cso");
const CANVAS_PS: &[u8] = include_bytes!("../shaders/canvas_ps.cso");
pub(crate) const COMP_PS: &[u8] = include_bytes!("../shaders/comp_ps.cso");
const MASK_VS: &[u8] = include_bytes!("../shaders/mask_vs.cso");
const MASK_PS: &[u8] = include_bytes!("../shaders/mask_ps.cso");
const BLUR_PS: &[u8] = include_bytes!("../shaders/blur_ps.cso");
const MOSAIC_DOWN_PS: &[u8] = include_bytes!("../shaders/mosaic_down_ps.cso");
const MOSAIC_UP_PS: &[u8] = include_bytes!("../shaders/mosaic_up_ps.cso");
const BLIT_MASK_PS: &[u8] = include_bytes!("../shaders/blit_mask_ps.cso");

#[repr(C)]
#[derive(Clone, Copy)]
struct ToneData {
    p0: [f32; 4],
    p1: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CanvasData {
    p0: [f32; 4],
    p1: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MaskData {
    rect: [f32; 4],
    color: [f32; 4],
    screen: [f32; 4],
    src_offset: [f32; 4],
    mask_size: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FxData {
    f0: [f32; 4],
    f1: [f32; 4],
}

struct Pipelines {
    fullscreen_vs: ID3D11VertexShader,
    tonemap_ps: ID3D11PixelShader,
    canvas_ps: ID3D11PixelShader,
    comp_ps: ID3D11PixelShader,
    mask_vs: ID3D11VertexShader,
    mask_ps: ID3D11PixelShader,
    blit_mask_ps: ID3D11PixelShader,
    blur_ps: ID3D11PixelShader,
    mosaic_down_ps: ID3D11PixelShader,
    mosaic_up_ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    blend_normal: ID3D11BlendState,
    blend_multiply: ID3D11BlendState,
    no_cull: ID3D11RasterizerState,
    scissor: ID3D11RasterizerState,
}
#[derive(Clone)]
struct FrameTextures {
    base: Target,
    composite: Target,
}

#[derive(Clone)]
pub(crate) struct Target {
    pub(crate) texture: ID3D11Texture2D,
    pub(crate) rtv: ID3D11RenderTargetView,
    pub(crate) srv: ID3D11ShaderResourceView,
    pub(crate) width: u32,
    pub(crate) height: u32,
}
#[derive(Clone)]
struct MaskTexture {
    target: ID3D11ShaderResourceView,
    rect: RectI,
    color: [f32; 4],
    blend: MaskBlend,
}

pub struct D3d11Canvas {
    gpu: D3d11Device,
    pipes: Pipelines,
    tone_cb: ID3D11Buffer,
    canvas_cb: ID3D11Buffer,
    mask_cb: ID3D11Buffer,
    fx_cb: ID3D11Buffer,
    frame: Option<FrameTextures>,
    frame_size: (u32, u32),
    frame_info: Option<CanvasInfo>,
    source: Option<ID3D11ShaderResourceView>,
    source_texture: Option<ID3D11Texture2D>,
    source_scale: f32,
    tone: ToneMapSettings,
    masks: Vec<MaskTexture>,
    effects: Vec<CompositeOp>,
    fx_a: Option<Target>,
    fx_b: Option<Target>,
    mosaic_small: Option<Target>,
    fx_scratch: Option<Target>,
    preview_op: Option<CompositeOp>,
}

enum MaskedEffect {
    Mosaic(u32, RectI),
    Blur(f32, RectI),
}

impl D3d11Canvas {
    pub fn new(gpu: &D3d11Device) -> Result<Self, String> {
        let device = &gpu.device;
        let pipes = Pipelines {
            fullscreen_vs: vertex_shader(device, FULLSCREEN_VS)?,
            tonemap_ps: pixel_shader(device, TONEMAP_PS)?,
            canvas_ps: pixel_shader(device, CANVAS_PS)?,
            comp_ps: pixel_shader(device, COMP_PS)?,
            mask_vs: vertex_shader(device, MASK_VS)?,
            mask_ps: pixel_shader(device, MASK_PS)?,
            blit_mask_ps: pixel_shader(device, BLIT_MASK_PS)?,
            blur_ps: pixel_shader(device, BLUR_PS)?,
            mosaic_down_ps: pixel_shader(device, MOSAIC_DOWN_PS)?,
            mosaic_up_ps: pixel_shader(device, MOSAIC_UP_PS)?,
            sampler: sampler(device)?,
            blend_normal: blend(device, D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA)?,
            blend_multiply: blend(device, D3D11_BLEND_DEST_COLOR, D3D11_BLEND_INV_SRC_ALPHA)?,
            no_cull: no_cull(device)?,
            scissor: scissor_state(device)?,
        };
        Ok(Self {
            gpu: D3d11Device {
                device: device.clone(),
                device1: gpu.device1.clone(),
                context: gpu.context.clone(),
            },
            pipes,
            tone_cb: constant(device, size_of::<ToneData>() as u32)?,
            canvas_cb: constant(device, size_of::<CanvasData>() as u32)?,
            mask_cb: constant(device, size_of::<MaskData>() as u32)?,
            fx_cb: constant(device, size_of::<FxData>() as u32)?,
            frame: None,
            frame_size: (0, 0),
            frame_info: None,
            source: None,
            source_texture: None,
            source_scale: 1.0,
            tone: ToneMapSettings::default(),
            masks: Vec::new(),
            effects: Vec::new(),
            fx_a: None,
            fx_b: None,
            mosaic_small: None,
            fx_scratch: None,
            preview_op: None,
        })
    }

    pub fn frame(&self) -> Option<CanvasInfo> {
        self.frame_info
    }

    pub fn frame_size(&self) -> (u32, u32) {
        self.frame_size
    }

    pub fn tone(&self) -> &ToneMapSettings {
        &self.tone
    }

    pub fn accepts(&self, width: u32, height: u32) -> bool {
        self.frame_size == (width, height)
    }

    /// Allocate the frozen-frame targets before the first capture arrives.
    pub fn set_size(&mut self, width: u32, height: u32) -> Result<(), String> {
        let (width, height) = (width.max(1), height.max(1));
        if self.frame.is_none() || self.frame_size != (width, height) {
            self.frame = Some(FrameTextures {
                base: target(&self.gpu, width, height)?,
                composite: target(&self.gpu, width, height)?,
            });
            self.frame_size = (width, height);
        }
        Ok(())
    }

    pub fn upload_frame(&mut self, frame: &CapturedFrame) -> Result<(), String> {
        let width = frame.width.max(1);
        let height = frame.height.max(1);
        self.set_size(width, height)?;
        self.source_scale = frame.color_state.source_scale();
        let hdr = frame.format == FrameFormat::Rgba16FloatScRgb;
        self.frame_info = Some(CanvasInfo { width, height, hdr });
        self.masks.clear();
        self.effects.clear();

        let texture = if let Some(shared) = frame.shared.as_ref() {
            // HDR shares FP16 scRGB, SDR shares B8G8R8A8_UNORM_SRGB (the
            // sRGB suffix is already baked in, so the SRV below samples it
            // exactly like the CPU-uploaded texture).
            let handle = HANDLE(shared.raw() as *mut core::ffi::c_void);
            unsafe { self.gpu.device1.OpenSharedResource1(handle) }
                .map_err(|e| format!("OpenSharedResource1: {e}"))?
        } else {
            let format = if hdr {
                DXGI_FORMAT_R16G16B16A16_FLOAT
            } else {
                DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
            };
            let data = D3D11_SUBRESOURCE_DATA {
                pSysMem: frame.bytes.as_ptr() as *const core::ffi::c_void,
                SysMemPitch: frame.stride as u32,
                SysMemSlicePitch: 0,
            };
            texture2d(
                &self.gpu,
                width,
                height,
                format,
                D3D11_USAGE_DEFAULT,
                D3D11_BIND_SHADER_RESOURCE.0 as u32,
                0,
                Some(&data),
            )?
        };
        // SDR bytes are sRGB-encoded: sample through an sRGB view so the
        // tone-map/canvas targets (also sRGB views) get linear light.
        self.source = Some(srv(&self.gpu, &texture, None)?);
        self.source_texture = Some(texture);
        self.retone()
    }

    pub fn set_tone(&mut self, settings: ToneMapSettings) -> Result<(), String> {
        if self.tone != settings {
            self.tone = settings;
            if self.source.is_some() {
                self.retone()?;
            }
        }
        Ok(())
    }

    fn retone(&mut self) -> Result<(), String> {
        let (frame, source) = match (&self.frame, &self.source) {
            (Some(f), Some(s)) => (f.clone(), s.clone()),
            _ => return Ok(()),
        };
        let hdr = self.frame_info.map(|v| v.hdr).unwrap_or(false);
        let data = ToneData {
            p0: [
                self.tone.scale(),
                self.source_scale,
                self.tone.peak_ratio(),
                self.tone.knee,
            ],
            p1: [
                self.tone.shoulder,
                self.tone.toe,
                self.tone.contrast,
                if hdr { 3.0 } else { 0.0 },
            ],
        };
        let ctx = &self.gpu.context;
        unsafe {
            ctx.UpdateSubresource(&self.tone_cb, 0, None, &data as *const _ as *const _, 0, 0);
            ctx.OMSetRenderTargets(
                Some(&[Some(frame.base.rtv.clone())]),
                None::<&ID3D11DepthStencilView>,
            );
            self.viewport(self.frame_size);
            self.fullscreen();
            ctx.PSSetShader(&self.pipes.tonemap_ps, None);
            ctx.PSSetShaderResources(0, Some(&[Some(source)]));
            ctx.PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.tone_cb.clone())]));
            self.blend(None);
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None]));
            let src: ID3D11Resource = frame.base.texture.cast().map_err(|e| e.to_string())?;
            let dst: ID3D11Resource = frame.composite.texture.cast().map_err(|e| e.to_string())?;
            ctx.CopyResource(&dst, &src);
        }
        Ok(())
    }

    pub fn rebuild(&mut self, effects: Vec<CompositeOp>) -> Result<(), String> {
        self.preview_op = None;
        self.masks.clear();
        for effect in &effects {
            let mask = match effect {
                CompositeOp::Mask(draw, blend) => {
                    let mask = &draw.mask;
                    let view = srv(
                        &self.gpu,
                        &mask_texture(&self.gpu, mask)?,
                        Some(DXGI_FORMAT_R8_UNORM),
                    )?;
                    self.masks.push(MaskTexture {
                        target: view,
                        rect: mask.rect,
                        color: [draw.color.r, draw.color.g, draw.color.b, draw.color.a],
                        blend: *blend,
                    });
                    continue;
                }
                CompositeOp::MaskedMosaic { mask, .. }
                | CompositeOp::MaskedBlur { mask, .. }
                | CompositeOp::Restore(mask) => mask,
                CompositeOp::Mosaic { .. } | CompositeOp::Blur { .. } => continue,
            };
            let view = srv(
                &self.gpu,
                &mask_texture(&self.gpu, mask)?,
                Some(DXGI_FORMAT_R8_UNORM),
            )?;
            self.masks.push(MaskTexture {
                target: view,
                rect: mask.rect,
                color: [0.0, 0.0, 0.0, 1.0],
                blend: MaskBlend::Normal,
            });
        }
        self.effects = effects;
        Ok(())
    }

    /// D3D11 replays the committed stack from `base` on every present, so a
    /// preview op is simply stored and applied after committed effects during
    /// `render` (no composite snapshot needed).
    pub fn preview_effect(&mut self, op: Option<&CompositeOp>) -> Result<(), String> {
        self.preview_op = op.cloned();
        Ok(())
    }

    fn apply_preview_op(&mut self, op: &CompositeOp, frame: &FrameTextures) -> Result<(), String> {
        match op {
            CompositeOp::Mask(draw, blend) => {
                let texture = mask_texture(&self.gpu, &draw.mask)?;
                let target = srv(&self.gpu, &texture, Some(DXGI_FORMAT_R8_UNORM))?;
                let mt = MaskTexture {
                    target,
                    rect: draw.mask.rect,
                    color: [draw.color.r, draw.color.g, draw.color.b, draw.color.a],
                    blend: *blend,
                };
                self.draw_mask(&mt, frame)
            }
            CompositeOp::Mosaic { .. } | CompositeOp::Blur { .. } => {
                self.effect_on(op, &frame.composite.srv, &frame.composite)
            }
            CompositeOp::MaskedMosaic { mask, block } => {
                let texture = mask_texture(&self.gpu, mask)?;
                let target = srv(&self.gpu, &texture, Some(DXGI_FORMAT_R8_UNORM))?;
                let mt = MaskTexture {
                    target,
                    rect: mask.rect,
                    color: [0.0; 4],
                    blend: MaskBlend::Normal,
                };
                self.masked_effect(frame, &mt, MaskedEffect::Mosaic(*block, mask.rect))
            }
            CompositeOp::MaskedBlur { mask, radius } => {
                let texture = mask_texture(&self.gpu, mask)?;
                let target = srv(&self.gpu, &texture, Some(DXGI_FORMAT_R8_UNORM))?;
                let mt = MaskTexture {
                    target,
                    rect: mask.rect,
                    color: [0.0; 4],
                    blend: MaskBlend::Normal,
                };
                self.masked_effect(frame, &mt, MaskedEffect::Blur(*radius, mask.rect))
            }
            CompositeOp::Restore(mask) => {
                let texture = mask_texture(&self.gpu, mask)?;
                let target = srv(&self.gpu, &texture, Some(DXGI_FORMAT_R8_UNORM))?;
                let mt = MaskTexture {
                    target,
                    rect: mask.rect,
                    color: [0.0; 4],
                    blend: MaskBlend::Normal,
                };
                self.blit_mask(&frame.composite, &frame.base.srv, &mt, 1.0)
            }
        }
    }

    pub fn clear_resources(&mut self) {
        self.masks.clear();
        self.effects.clear();
        self.fx_scratch = None;
        self.preview_op = None;
    }

    /// Drop the 4K FP16 source texture when the overlay parks. The next upload
    /// brings a fresh handle, so retaining it only holds GPU memory hostage.
    pub fn release_source(&mut self) {
        self.source = None;
        self.source_texture = None;
        self.frame_info = None;
    }

    /// Second park stage: drop all 4K GPU allocations. `frame_size` survives so
    /// the next `upload_frame` can rebuild them for a warm restart.
    pub fn trim(&mut self) {
        self.frame = None;
        self.fx_a = None;
        self.fx_b = None;
        self.mosaic_small = None;
        self.fx_scratch = None;
        self.masks.clear();
        self.effects.clear();
        self.release_source();
    }

    pub fn read_base_crop(&self, rect: RectI) -> Result<(RectI, Vec<u8>), String> {
        let (w, h) = self.frame_size;
        let rect = clamp(rect, w, h);
        if rect.w <= 0 || rect.h <= 0 {
            return Err("empty crop".into());
        }
        let pixels = self.read(&rect, true)?;
        Ok((rect, pixels))
    }

    pub fn read_crop(&self, rect: RectI) -> Result<Vec<u8>, String> {
        let (w, h) = self.frame_size;
        self.read(&clamp(rect, w, h), false)
    }

    fn read(&self, rect: &RectI, base: bool) -> Result<Vec<u8>, String> {
        let frame = self.frame.as_ref().ok_or_else(|| "no frame".to_string())?;
        let (w, h) = (rect.w as u32, rect.h as u32);
        let staging = texture2d(
            &self.gpu,
            w,
            h,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_USAGE_STAGING,
            0,
            D3D11_CPU_ACCESS_READ.0 as u32,
            None,
        )?;
        let src: ID3D11Resource = (if base {
            &frame.base.texture
        } else {
            &frame.composite.texture
        })
        .clone()
        .cast()
        .map_err(|e| e.to_string())?;
        let dst: ID3D11Resource = staging.cast().map_err(|e| e.to_string())?;
        let region = D3D11_BOX {
            left: rect.x as u32,
            top: rect.y as u32,
            front: 0,
            right: (rect.x + rect.w) as u32,
            bottom: (rect.y + rect.h) as u32,
            back: 1,
        };
        let ctx = &self.gpu.context;
        unsafe {
            ctx.CopySubresourceRegion(&dst, 0, 0, 0, 0, &src, 0, Some(&region));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&dst, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| format!("Map(readback): {e}"))?;
            let mut out = vec![0u8; w as usize * h as usize * 4];
            let pitch = mapped.RowPitch as usize;
            for (y, row) in out.chunks_exact_mut(w as usize * 4).enumerate() {
                let src_row = (mapped.pData as *const u8).add(y * pitch);
                for (d, s) in row.as_chunks_mut::<4>().0.iter_mut().zip(
                    std::slice::from_raw_parts(src_row, w as usize * 4)
                        .as_chunks::<4>()
                        .0,
                ) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
            }
            ctx.Unmap(&dst, 0);
            Ok(out)
        }
    }

    pub fn render(
        &mut self,
        surface: &D3d11Surface,
        selection: Option<RectF>,
        ui: Option<&ID3D11ShaderResourceView>,
    ) -> Result<bool, String> {
        let (frame, rtv) = match (&self.frame, surface.render_target()) {
            (Some(f), Some(rtv)) => (f.clone(), rtv.clone()),
            _ => return Ok(false),
        };
        let (sw, sh) = surface.size();
        let (fw, fh) = self.frame_size;
        let sel = selection
            .map(|r| [r.x, r.y, r.x + r.w, r.y + r.h])
            .unwrap_or([0.0; 4]);
        let dim = if selection.is_some() { 0.45 } else { 1.0 };
        let data = CanvasData {
            p0: [fw as f32, fh as f32, dim, 0.0],
            p1: sel,
        };
        let ctx = self.gpu.context.clone();
        unsafe {
            ctx.UpdateSubresource(
                &self.canvas_cb,
                0,
                None,
                &data as *const _ as *const _,
                0,
                0,
            );
            ctx.OMSetRenderTargets(
                Some(&[Some(frame.composite.rtv.clone())]),
                None::<&ID3D11DepthStencilView>,
            );
            self.viewport((fw, fh));
            self.fullscreen();
            ctx.PSSetShader(&self.pipes.canvas_ps, None);
            ctx.PSSetShaderResources(0, Some(&[Some(frame.base.srv.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.canvas_cb.clone())]));
            self.blend(None);
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None]));
        }
        let effects = std::mem::take(&mut self.effects);
        let masks = self.masks.clone();
        let mut mask_index = 0usize;
        for effect in &effects {
            let result = match effect {
                CompositeOp::Mask(..) => {
                    let mask = masks.get(mask_index);
                    mask_index += 1;
                    match mask {
                        Some(mask) => self.draw_mask(mask, &frame),
                        None => Ok(()),
                    }
                }
                CompositeOp::MaskedMosaic {
                    mask: coverage,
                    block,
                } => {
                    let mask = masks.get(mask_index);
                    mask_index += 1;
                    match mask {
                        Some(mask) => self.masked_effect(
                            &frame,
                            mask,
                            MaskedEffect::Mosaic(*block, coverage.rect),
                        ),
                        None => Ok(()),
                    }
                }
                CompositeOp::MaskedBlur {
                    mask: coverage,
                    radius,
                } => {
                    let mask = masks.get(mask_index);
                    mask_index += 1;
                    match mask {
                        Some(mask) => self.masked_effect(
                            &frame,
                            mask,
                            MaskedEffect::Blur(*radius, coverage.rect),
                        ),
                        None => Ok(()),
                    }
                }
                CompositeOp::Restore(_) => {
                    let mask = masks.get(mask_index);
                    mask_index += 1;
                    match mask {
                        Some(mask) => self.blit_mask(&frame.composite, &frame.base.srv, mask, 1.0),
                        None => Ok(()),
                    }
                }
                CompositeOp::Mosaic { .. } | CompositeOp::Blur { .. } => {
                    self.effect(effect, &frame)
                }
            };
            if let Err(err) = result {
                log::warn!("canvas effect: {err}");
            }
        }
        if let Some(preview) = self.preview_op.clone()
            && let Err(err) = self.apply_preview_op(&preview, &frame)
        {
            log::warn!("canvas preview: {err}");
        }
        self.effects = effects;

        let blank = self.frame.as_ref().map(|f| f.base.srv.clone());
        let ui = ui.or(blank.as_ref());
        unsafe {
            ctx.OMSetRenderTargets(Some(&[Some(rtv)]), None::<&ID3D11DepthStencilView>);
            self.viewport((sw, sh));
            self.fullscreen();
            ctx.PSSetShader(&self.pipes.comp_ps, None);
            if let Some(ui) = ui {
                ctx.PSSetShaderResources(
                    0,
                    Some(&[Some(frame.composite.srv.clone()), Some(ui.clone())]),
                );
            }
            ctx.PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
            self.blend(None);
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None, None]));
        }
        Ok(surface.present(false))
    }

    fn effect(&mut self, effect: &CompositeOp, frame: &FrameTextures) -> Result<(), String> {
        self.effect_on(effect, &frame.composite.srv, &frame.composite)
    }

    fn effect_on(
        &mut self,
        effect: &CompositeOp,
        src: &ID3D11ShaderResourceView,
        dst: &Target,
    ) -> Result<(), String> {
        let ctx = self.gpu.context.clone();
        let (fw, fh) = self.frame_size;
        match effect {
            CompositeOp::Mask(..)
            | CompositeOp::MaskedMosaic { .. }
            | CompositeOp::MaskedBlur { .. }
            | CompositeOp::Restore(_) => return Ok(()),
            CompositeOp::Mosaic { rect, block } => {
                if rect.w <= 0 || rect.h <= 0 || *block == 0 {
                    return Ok(());
                }
                // Match the wgpu backend: one full-frame LUT so the upsample
                // can index blocks by absolute pixel position.
                let (dw, dh) = (fw.div_ceil(*block).max(1), fh.div_ceil(*block).max(1));
                let small = match ensure_target(&mut self.mosaic_small, &self.gpu, dw, dh) {
                    Ok(v) => v,
                    Err(e) => {
                        log::warn!("mosaic scratch: {e}");
                        return Ok(());
                    }
                };
                let data = FxData {
                    f0: [0.0, 0.0, fw as f32, fh as f32],
                    f1: [0.0, *block as f32, 0.0, 0.0],
                };
                let x0 = rect.x.max(0) as u32;
                let y0 = rect.y.max(0) as u32;
                let x1 = ((rect.x + rect.w).max(0) as u32).min(fw);
                let y1 = ((rect.y + rect.h).max(0) as u32).min(fh);
                if x1 <= x0 || y1 <= y0 {
                    return Ok(());
                }
                let bx0 = (x0 / (*block).max(1)).min(dw.saturating_sub(1));
                let by0 = (y0 / (*block).max(1)).min(dh.saturating_sub(1));
                let bx1 = x1.div_ceil((*block).max(1)).clamp(bx0 + 1, dw);
                let by1 = y1.div_ceil((*block).max(1)).clamp(by0 + 1, dh);
                unsafe {
                    ctx.UpdateSubresource(
                        &self.fx_cb,
                        0,
                        None,
                        &data as *const _ as *const _,
                        0,
                        0,
                    );
                    ctx.OMSetRenderTargets(
                        Some(&[Some(small.rtv)]),
                        None::<&ID3D11DepthStencilView>,
                    );
                    self.viewport((dw, dh));
                    self.fullscreen_scissored();
                    ctx.RSSetState(&self.pipes.scissor);
                    let down = RECT {
                        left: bx0 as i32,
                        top: by0 as i32,
                        right: bx1 as i32,
                        bottom: by1 as i32,
                    };
                    ctx.RSSetScissorRects(Some(&[down]));
                    ctx.PSSetShader(&self.pipes.mosaic_down_ps, None);
                    ctx.PSSetShaderResources(0, Some(&[Some(src.clone())]));
                    ctx.PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
                    ctx.PSSetConstantBuffers(0, Some(&[Some(self.fx_cb.clone())]));
                    self.blend(None);
                    ctx.Draw(3, 0);
                    ctx.PSSetShaderResources(0, Some(&[None]));

                    ctx.OMSetRenderTargets(
                        Some(&[Some(dst.rtv.clone())]),
                        None::<&ID3D11DepthStencilView>,
                    );
                    self.viewport((fw, fh));
                    ctx.RSSetState(&self.pipes.scissor);
                    let rect = RECT {
                        left: rect.x.max(0),
                        top: rect.y.max(0),
                        right: rect.right().min(fw as i32),
                        bottom: rect.bottom().min(fh as i32),
                    };
                    ctx.RSSetScissorRects(Some(&[rect]));
                    ctx.PSSetShader(&self.pipes.mosaic_up_ps, None);
                    ctx.PSSetShaderResources(0, Some(&[Some(small.srv)]));
                    ctx.Draw(3, 0);
                    ctx.PSSetShaderResources(0, Some(&[None]));
                }
            }
            CompositeOp::Blur { rect, radius } => {
                if *radius <= 0.0 || rect.w <= 0 || rect.h <= 0 {
                    return Ok(());
                }
                let r = radius.clamp(1.0, 32.0);
                let x0 = rect.x.max(0) as u32;
                let y0 = rect.y.max(0) as u32;
                let x1 = (rect.x + rect.w).min(fw as i32).max(x0 as i32) as u32;
                let y1 = (rect.y + rect.h).min(fh as i32).max(y0 as i32) as u32;
                let (ew, eh) = (x1 - x0, y1 - y0);
                if ew == 0 || eh == 0 {
                    return Ok(());
                }
                let a = ensure_float_target(&mut self.fx_a, &self.gpu, ew, eh)?;
                let b = ensure_float_target(&mut self.fx_b, &self.gpu, ew, eh)?;
                // Same five separable box passes as the wgpu backend.
                let steps = [
                    (
                        src.clone(),
                        a.rtv.clone(),
                        [x0 as f32, y0 as f32, fw as f32, fh as f32],
                        0.0,
                    ),
                    (
                        a.srv.clone(),
                        b.rtv.clone(),
                        [0.0, 0.0, ew as f32, eh as f32],
                        1.0,
                    ),
                    (
                        b.srv.clone(),
                        a.rtv.clone(),
                        [0.0, 0.0, ew as f32, eh as f32],
                        0.0,
                    ),
                    (
                        a.srv.clone(),
                        b.rtv.clone(),
                        [0.0, 0.0, ew as f32, eh as f32],
                        1.0,
                    ),
                    (
                        b.srv.clone(),
                        a.rtv.clone(),
                        [0.0, 0.0, ew as f32, eh as f32],
                        0.0,
                    ),
                ];
                for (src, rtv, limit, mode) in steps {
                    let data = FxData {
                        f0: limit,
                        f1: [r, 0.0, mode, 0.0],
                    };
                    unsafe {
                        ctx.UpdateSubresource(
                            &self.fx_cb,
                            0,
                            None,
                            &data as *const _ as *const _,
                            0,
                            0,
                        );
                        ctx.OMSetRenderTargets(Some(&[Some(rtv)]), None::<&ID3D11DepthStencilView>);
                        self.viewport((ew, eh));
                        self.fullscreen();
                        ctx.PSSetShader(&self.pipes.blur_ps, None);
                        ctx.PSSetShaderResources(0, Some(&[Some(src)]));
                        ctx.PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
                        ctx.PSSetConstantBuffers(0, Some(&[Some(self.fx_cb.clone())]));
                        self.blend(None);
                        ctx.Draw(3, 0);
                        ctx.PSSetShaderResources(0, Some(&[None]));
                    }
                }
                // Final vertical pass writes straight into the sRGB target
                // through a scissor, exactly like the wgpu backend's pass 6.
                let data = FxData {
                    f0: [-(x0 as f32), -(y0 as f32), ew as f32, eh as f32],
                    f1: [r, 0.0, 1.0, 0.0],
                };
                unsafe {
                    ctx.UpdateSubresource(
                        &self.fx_cb,
                        0,
                        None,
                        &data as *const _ as *const _,
                        0,
                        0,
                    );
                    ctx.OMSetRenderTargets(
                        Some(&[Some(dst.rtv.clone())]),
                        None::<&ID3D11DepthStencilView>,
                    );
                    self.viewport((fw, fh));
                    ctx.RSSetState(&self.pipes.scissor);
                    let scissor = RECT {
                        left: x0 as i32,
                        top: y0 as i32,
                        right: (x0 + ew) as i32,
                        bottom: (y0 + eh) as i32,
                    };
                    ctx.RSSetScissorRects(Some(&[scissor]));
                    self.fullscreen_scissored();
                    ctx.PSSetShader(&self.pipes.blur_ps, None);
                    ctx.PSSetShaderResources(0, Some(&[Some(a.srv.clone())]));
                    ctx.PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
                    ctx.PSSetConstantBuffers(0, Some(&[Some(self.fx_cb.clone())]));
                    self.blend(None);
                    ctx.Draw(3, 0);
                    ctx.PSSetShaderResources(0, Some(&[None]));
                }
            }
        }
        Ok(())
    }

    fn draw_mask(&self, mask: &MaskTexture, frame: &FrameTextures) -> Result<(), String> {
        let ctx = &self.gpu.context;
        let (fw, fh) = self.frame_size;
        let data = MaskData {
            rect: [
                mask.rect.x as f32,
                mask.rect.y as f32,
                mask.rect.w as f32,
                mask.rect.h as f32,
            ],
            color: mask.color,
            screen: [fw as f32, fh as f32, 0.0, 0.0],
            src_offset: [0.0; 4],
            mask_size: [0.0; 4],
        };
        unsafe {
            ctx.OMSetRenderTargets(
                Some(&[Some(frame.composite.rtv.clone())]),
                None::<&ID3D11DepthStencilView>,
            );
            self.viewport((fw, fh));
            ctx.RSSetState(&self.pipes.no_cull);
            ctx.VSSetShader(&self.pipes.mask_vs, None);
            ctx.PSSetShader(&self.pipes.mask_ps, None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
            ctx.UpdateSubresource(&self.mask_cb, 0, None, &data as *const _ as *const _, 0, 0);
            ctx.PSSetShaderResources(0, Some(&[Some(mask.target.clone())]));
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.mask_cb.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.mask_cb.clone())]));
            self.blend(Some(if mask.blend == MaskBlend::Normal {
                &self.pipes.blend_normal
            } else {
                &self.pipes.blend_multiply
            }));
            ctx.Draw(6, 0);
            ctx.PSSetShaderResources(0, Some(&[None]));
            self.blend(None);
        }
        Ok(())
    }

    /// Copy `src` into `dst` through the mask coverage.
    fn blit_mask(
        &self,
        dst: &Target,
        src: &ID3D11ShaderResourceView,
        mask: &MaskTexture,
        opacity: f32,
    ) -> Result<(), String> {
        if mask.rect.w <= 0 || mask.rect.h <= 0 {
            return Ok(());
        }
        let ctx = &self.gpu.context;
        let (fw, fh) = self.frame_size;
        let data = MaskData {
            rect: [
                mask.rect.x as f32,
                mask.rect.y as f32,
                mask.rect.w as f32,
                mask.rect.h as f32,
            ],
            color: [0.0, 0.0, 0.0, opacity],
            screen: [fw as f32, fh as f32, 0.0, 0.0],
            src_offset: [0.0; 4],
            mask_size: [
                mask.rect.w.max(0) as f32,
                mask.rect.h.max(0) as f32,
                0.0,
                0.0,
            ],
        };
        unsafe {
            ctx.OMSetRenderTargets(
                Some(&[Some(dst.rtv.clone())]),
                None::<&ID3D11DepthStencilView>,
            );
            self.viewport((fw, fh));
            ctx.RSSetState(&self.pipes.no_cull);
            ctx.VSSetShader(&self.pipes.mask_vs, None);
            ctx.PSSetShader(&self.pipes.blit_mask_ps, None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.PSSetSamplers(0, Some(&[Some(self.pipes.sampler.clone())]));
            ctx.UpdateSubresource(&self.mask_cb, 0, None, &data as *const _ as *const _, 0, 0);
            ctx.PSSetShaderResources(0, Some(&[Some(src.clone()), Some(mask.target.clone())]));
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.mask_cb.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.mask_cb.clone())]));
            self.blend(Some(&self.pipes.blend_normal));
            ctx.Draw(6, 0);
            ctx.PSSetShaderResources(0, Some(&[None, None]));
            self.blend(None);
        }
        Ok(())
    }

    fn masked_effect(
        &mut self,
        frame: &FrameTextures,
        mask: &MaskTexture,
        effect: MaskedEffect,
    ) -> Result<(), String> {
        if mask.rect.w <= 0 || mask.rect.h <= 0 {
            return Ok(());
        }
        let (fw, fh) = self.frame_size;
        let scratch = match ensure_target(&mut self.fx_scratch, &self.gpu, fw, fh) {
            Ok(v) => v,
            Err(e) => return Err(format!("fx scratch: {e}")),
        };
        let composite: ID3D11Resource =
            frame.composite.texture.cast().map_err(|e| e.to_string())?;
        let scratch_res: ID3D11Resource = scratch.texture.cast().map_err(|e| e.to_string())?;
        unsafe {
            self.gpu.context.CopyResource(&scratch_res, &composite);
        }
        let op = match effect {
            MaskedEffect::Mosaic(block, rect) => CompositeOp::Mosaic { rect, block },
            MaskedEffect::Blur(radius, rect) => CompositeOp::Blur { rect, radius },
        };
        self.effect_on(&op, &scratch.srv, &scratch)?;
        self.blit_mask(&frame.composite, &scratch.srv, mask, 1.0)
    }

    fn fullscreen(&self) {
        self.fullscreen_scissored();
        unsafe { self.gpu.context.RSSetState(&self.pipes.no_cull) };
    }

    fn fullscreen_scissored(&self) {
        let ctx = &self.gpu.context;
        unsafe {
            ctx.VSSetShader(&self.pipes.fullscreen_vs, None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        }
    }

    fn viewport(&self, size: (u32, u32)) {
        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size.0.max(1) as f32,
            Height: size.1.max(1) as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe { self.gpu.context.RSSetViewports(Some(&[vp])) };
    }

    fn blend(&self, state: Option<&ID3D11BlendState>) {
        unsafe {
            self.gpu
                .context
                .OMSetBlendState(state, Some(&[0.0; 4]), 0xFFFF_FFFF)
        };
    }
}

pub(crate) fn vertex_shader(
    device: &ID3D11Device,
    bytes: &[u8],
) -> Result<ID3D11VertexShader, String> {
    let mut shader = None;
    unsafe {
        device
            .CreateVertexShader(bytes, None, Some(&mut shader))
            .map_err(|e| format!("CreateVertexShader: {e}"))?;
    }
    shader.ok_or_else(|| "no vertex shader".into())
}

pub(crate) fn pixel_shader(
    device: &ID3D11Device,
    bytes: &[u8],
) -> Result<ID3D11PixelShader, String> {
    let mut shader = None;
    unsafe {
        device
            .CreatePixelShader(bytes, None, Some(&mut shader))
            .map_err(|e| format!("CreatePixelShader: {e}"))?;
    }
    shader.ok_or_else(|| "no pixel shader".into())
}

pub(crate) fn sampler(device: &ID3D11Device) -> Result<ID3D11SamplerState, String> {
    let desc = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        ..Default::default()
    };
    let mut state = None;
    unsafe {
        device
            .CreateSamplerState(&desc, Some(&mut state))
            .map_err(|e| format!("CreateSamplerState: {e}"))?;
    }
    state.ok_or_else(|| "no sampler".into())
}

fn blend(
    device: &ID3D11Device,
    src: D3D11_BLEND,
    dst: D3D11_BLEND,
) -> Result<ID3D11BlendState, String> {
    let desc = D3D11_BLEND_DESC {
        RenderTarget: [D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: src,
            DestBlend: dst,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        }; 8],
        ..Default::default()
    };
    let mut state = None;
    unsafe {
        device
            .CreateBlendState(&desc, Some(&mut state))
            .map_err(|e| format!("CreateBlendState: {e}"))?;
    }
    state.ok_or_else(|| "no blend state".into())
}

pub(crate) fn scissor_state(device: &ID3D11Device) -> Result<ID3D11RasterizerState, String> {
    let desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        ScissorEnable: true.into(),
        ..Default::default()
    };
    let mut state = None;
    unsafe {
        device
            .CreateRasterizerState(&desc, Some(&mut state))
            .map_err(|e| format!("CreateRasterizerState(scissor): {e}"))?;
    }
    state.ok_or_else(|| "no scissor rasterizer state".into())
}

pub(crate) fn no_cull(device: &ID3D11Device) -> Result<ID3D11RasterizerState, String> {
    let desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        ..Default::default()
    };
    let mut state = None;
    unsafe {
        device
            .CreateRasterizerState(&desc, Some(&mut state))
            .map_err(|e| format!("CreateRasterizerState: {e}"))?;
    }
    state.ok_or_else(|| "no rasterizer state".into())
}

fn constant(device: &ID3D11Device, size: u32) -> Result<ID3D11Buffer, String> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: size.max(16),
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        ..Default::default()
    };
    let mut buffer = None;
    unsafe {
        device
            .CreateBuffer(&desc, None, Some(&mut buffer))
            .map_err(|e| format!("CreateBuffer(constant): {e}"))?;
    }
    buffer.ok_or_else(|| "no constant buffer".into())
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the D3D11_TEXTURE2D_DESC fields"
)]
pub(crate) fn texture2d(
    gpu: &D3d11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
    usage: D3D11_USAGE,
    bind: u32,
    cpu: u32,
    data: Option<&D3D11_SUBRESOURCE_DATA>,
) -> Result<ID3D11Texture2D, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w.max(1),
        Height: h.max(1),
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind,
        CPUAccessFlags: cpu,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe {
        gpu.device
            .CreateTexture2D(&desc, data.map(|d| d as *const _), Some(&mut texture))
            .map_err(|e| format!("CreateTexture2D: {e}"))?;
    }
    texture.ok_or_else(|| "no texture".into())
}

pub(crate) fn srv(
    gpu: &D3d11Device,
    texture: &ID3D11Texture2D,
    format: Option<DXGI_FORMAT>,
) -> Result<ID3D11ShaderResourceView, String> {
    let resource: ID3D11Resource = texture.cast().map_err(|e| e.to_string())?;
    let desc = format.map(|format| D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
            },
        },
    });
    let mut view = None;
    unsafe {
        gpu.device
            .CreateShaderResourceView(
                &resource,
                desc.as_ref().map(|d| d as *const _),
                Some(&mut view),
            )
            .map_err(|e| format!("CreateShaderResourceView: {e}"))?;
    }
    view.ok_or_else(|| "no shader resource view".into())
}

pub(crate) fn rtv(
    gpu: &D3d11Device,
    texture: &ID3D11Texture2D,
) -> Result<ID3D11RenderTargetView, String> {
    rtv_format(gpu, texture, None)
}

fn rtv_format(
    gpu: &D3d11Device,
    texture: &ID3D11Texture2D,
    format: Option<DXGI_FORMAT>,
) -> Result<ID3D11RenderTargetView, String> {
    let resource: ID3D11Resource = texture.cast().map_err(|e| e.to_string())?;
    let desc = format.map(|format| D3D11_RENDER_TARGET_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 },
        },
    });
    let mut view = None;
    unsafe {
        gpu.device
            .CreateRenderTargetView(
                &resource,
                desc.as_ref().map(|d| d as *const _),
                Some(&mut view),
            )
            .map_err(|e| format!("CreateRenderTargetView: {e}"))?;
    }
    view.ok_or_else(|| "no render target view".into())
}

pub(crate) fn target(gpu: &D3d11Device, w: u32, h: u32) -> Result<Target, String> {
    let texture = texture2d(
        gpu,
        w,
        h,
        DXGI_FORMAT_B8G8R8A8_TYPELESS,
        D3D11_USAGE_DEFAULT,
        (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
        0,
        None,
    )?;
    // Frame/scratch textures stay B8G8R8A8_UNORM on disk but every render and
    // sample goes through sRGB views so blending matches wgpu's linear-light
    // sRGB canvas exactly.
    Ok(Target {
        rtv: rtv_format(gpu, &texture, Some(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB))?,
        srv: srv(gpu, &texture, Some(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB))?,
        texture,
        width: w.max(1),
        height: h.max(1),
    })
}

/// Reuse a cached scratch target until its size changes, instead of allocating
/// and releasing a render target on every frame of an effect.
fn ensure_target(
    slot: &mut Option<Target>,
    gpu: &D3d11Device,
    w: u32,
    h: u32,
) -> Result<Target, String> {
    if slot.as_ref().map(|t| (t.width, t.height)) != Some((w.max(1), h.max(1))) {
        *slot = Some(target(gpu, w, h)?);
    }
    Ok(slot.as_ref().expect("cached target").clone())
}

fn ensure_float_target(
    slot: &mut Option<Target>,
    gpu: &D3d11Device,
    w: u32,
    h: u32,
) -> Result<Target, String> {
    if slot.as_ref().map(|t| (t.width, t.height)) != Some((w.max(1), h.max(1))) {
        *slot = Some(float_target(gpu, w, h)?);
    }
    Ok(slot.as_ref().expect("cached target").clone())
}

fn float_target(gpu: &D3d11Device, w: u32, h: u32) -> Result<Target, String> {
    let texture = texture2d(
        gpu,
        w,
        h,
        DXGI_FORMAT_R16G16B16A16_FLOAT,
        D3D11_USAGE_DEFAULT,
        (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
        0,
        None,
    )?;
    Ok(Target {
        rtv: rtv(gpu, &texture)?,
        srv: srv(gpu, &texture, None)?,
        texture,
        width: w.max(1),
        height: h.max(1),
    })
}

fn mask_texture(gpu: &D3d11Device, mask: &Mask) -> Result<ID3D11Texture2D, String> {
    let (w, h) = (mask.width().max(1), mask.height().max(1));
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: mask.data.as_ptr() as *const core::ffi::c_void,
        SysMemPitch: w,
        SysMemSlicePitch: 0,
    };
    texture2d(
        gpu,
        w,
        h,
        DXGI_FORMAT_R8_UNORM,
        D3D11_USAGE_DEFAULT,
        D3D11_BIND_SHADER_RESOURCE.0 as u32,
        0,
        Some(&data),
    )
}

fn clamp(rect: RectI, w: u32, h: u32) -> RectI {
    let x = rect.x.clamp(0, w as i32);
    let y = rect.y.clamp(0, h as i32);
    let r = (rect.x + rect.w).clamp(x, w as i32);
    let b = (rect.y + rect.h).clamp(y, h as i32);
    RectI::new(x, y, r - x, b - y)
}
