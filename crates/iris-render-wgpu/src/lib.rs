//! wgpu renderer: HDR canvas, egui HUD and the about window.

mod canvas;
mod diagnostics;
mod gpu;
mod host;
mod hud;
mod renderer;
mod simple_window;

pub use diagnostics::{hdr_report, read_texture_bytes};
pub use gpu::{GpuContext, NATIVE_BACKENDS, instance, instance_with_display};
pub use host::WgpuHost;
pub use renderer::WgpuRenderer;
pub use simple_window::{WgpuSimpleWindow, WgpuWindowHost};
