//! Renderer-neutral composite descriptors shared by the wgpu and D3D11
//! canvases. Only CPU-side data lives here; GPU resources stay in the
//! rendering backends.

use crate::geometry::RectI;
use crate::mask::{Mask, MaskDraw};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MaskBlend {
    Normal,
    Multiply,
}

/// One entry in the composite stack, in annotation order.
#[derive(Clone, Debug)]
pub enum CompositeOp {
    /// Tint a CPU-rasterized coverage mask.
    Mask(MaskDraw, MaskBlend),
    /// Mosaic a rectangle in place.
    Mosaic { rect: RectI, block: u32 },
    /// Blur a rectangle in place.
    Blur { rect: RectI, radius: f32 },
    /// Mosaic limited to a brush coverage mask.
    MaskedMosaic { mask: Mask, block: u32 },
    /// Blur limited to a brush coverage mask.
    MaskedBlur { mask: Mask, radius: f32 },
    /// Restore base-frame pixels where the mask is set (eraser).
    Restore(Mask),
}

/// Size and color state of an uploaded canvas frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasInfo {
    pub width: u32,
    pub height: u32,
    pub hdr: bool,
}
