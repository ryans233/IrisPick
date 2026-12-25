//! GPU-framework seam shared by the platform capture backends and the wgpu
//! renderer. Only the shared-texture import lives here; the rest of the
//! platform traits stay in `iris-platform`.

#[cfg(feature = "wgpu")]
use iris_core::frame::SharedTexture;

/// Import a platform shared texture as a wgpu texture.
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
        shared: SharedTexture,
        width: u32,
        height: u32,
    ) -> Result<wgpu::Texture, String>;
}
