//! Renderer selection: one host per process, one renderer per overlay, and one
//! backend family for every secondary window.

use std::sync::Arc;

use iris_gpu_api::SharedTextureImporter;

pub use iris_render_api::{
    ABOUT_WINDOW_SIZE, AboutUi, AboutUpdate, OverlayRenderer, RendererHost, RendererInit,
    SettingsUi, SimpleUi, SimpleWindow, SimpleWindowHost, SimpleWindowOptions,
};
#[cfg(feature = "wgpu-backend")]
pub use iris_render_wgpu::{
    GpuContext, NATIVE_BACKENDS, hdr_report, instance, instance_with_display, read_texture_bytes,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RendererKind {
    #[cfg(any(not(windows), feature = "wgpu-backend"))]
    #[cfg_attr(not(windows), default)]
    Wgpu,
    #[cfg(windows)]
    #[cfg_attr(windows, default)]
    D3d11,
}

/// Build the process-wide renderer host.
///
/// `cache_enabled` is false when the user opted out of the warm overlay path;
/// `keep_gpu` additionally retains the wgpu device between overlays, and
/// `d3d11_keep_gpu` gates the D3D11 render-device cache
/// (`IRISPICK_D3D11_KEEP_GPU`, default on).
pub fn host(
    kind: RendererKind,
    cache_enabled: bool,
    keep_gpu: bool,
    d3d11_keep_gpu: bool,
    importer: Arc<dyn SharedTextureImporter>,
) -> Box<dyn RendererHost> {
    #[cfg(not(feature = "wgpu-backend"))]
    let _ = (cache_enabled, keep_gpu, &importer);
    // The D3D11 arm only exists on Windows; keep the flag consumed elsewhere.
    #[cfg(not(windows))]
    let _ = d3d11_keep_gpu;
    match kind {
        #[cfg(feature = "wgpu-backend")]
        RendererKind::Wgpu => Box::new(iris_render_wgpu::WgpuHost::new(
            cache_enabled,
            keep_gpu,
            importer,
        )),
        #[cfg(all(not(windows), not(feature = "wgpu-backend")))]
        RendererKind::Wgpu => panic!("wgpu-backend feature is required on non-Windows targets"),
        #[cfg(windows)]
        RendererKind::D3d11 => {
            let _ = importer;
            Box::new(iris_d3d11::D3d11Host::new(d3d11_keep_gpu))
        }
    }
}

/// Build the simple-window factory for the same backend family. About,
/// settings and other secondary windows go through this, so they cannot
/// silently create the other GPU API.
pub fn window_host(kind: RendererKind) -> Box<dyn SimpleWindowHost> {
    match kind {
        #[cfg(feature = "wgpu-backend")]
        RendererKind::Wgpu => Box::new(iris_render_wgpu::WgpuWindowHost::new()),
        #[cfg(all(not(windows), not(feature = "wgpu-backend")))]
        RendererKind::Wgpu => panic!("wgpu-backend feature is required on non-Windows targets"),
        #[cfg(windows)]
        RendererKind::D3d11 => Box::new(iris_d3d11::D3d11WindowHost::new()),
    }
}
