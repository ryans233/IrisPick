//! GPU-framework seam shared by the platform capture backends and the wgpu
//! renderer. Only the shared-texture import lives here; the rest of the
//! platform traits stay in `iris-platform`.

#[cfg(feature = "wgpu")]
use iris_core::frame::SharedTexture;

/// A producer may still have the original pixels when GPU import fails.
/// Returning them lets the renderer use its normal upload path without
/// requesting a second screenshot.
#[cfg(feature = "wgpu")]
pub enum ImportedFrame {
    Texture(wgpu::Texture),
    CpuFallback {
        bytes: std::sync::Arc<[u8]>,
        reason: String,
    },
}

#[cfg(feature = "wgpu")]
impl ImportedFrame {
    /// Require a genuine GPU import in the zero-copy probe.
    pub fn into_texture(self) -> Result<wgpu::Texture, String> {
        match self {
            Self::Texture(texture) => Ok(texture),
            Self::CpuFallback { reason, .. } => Err(reason),
        }
    }
}

/// Import a platform shared texture using the renderer's device and queue.
///
/// Takes ownership of `shared`; the platform handle is invalidated after this
/// call whether the import succeeded or not.
pub trait SharedTextureImporter: Send + Sync {
    /// Import a platform shared texture as a wgpu texture.
    ///
    /// Only present when the `wgpu` feature is enabled; Windows D3D11-only
    /// builds compile this crate without wgpu types.
    #[cfg(feature = "wgpu")]
    fn import(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: SharedTexture,
        width: u32,
        height: u32,
    ) -> Result<ImportedFrame, String>;
}
