//! Renderer seam consumed by the overlay.
//!
//! `iris-ui` owns the window and interaction state; a renderer implementation
//! owns the GPU device, canvas and egui presentation. The host keeps warm GPU
//! state across overlays so the UI never sees a backend type.

pub mod about;
pub mod settings_ui;
pub mod simple_window;

pub use about::{ABOUT_WINDOW_SIZE, AboutUi, AboutUpdate};
pub use settings_ui::SettingsUi;
pub use simple_window::{SimpleUi, SimpleWindow, SimpleWindowHost, SimpleWindowOptions};

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::Context;
use iris_core::color::{ColorState, ToneMapSettings};
use iris_core::frame::CapturedFrame;
use iris_core::geometry::{RectF, RectI};
use iris_core::render::{CanvasInfo, CompositeOp};
use winit::event::WindowEvent;
use winit::window::Window;

/// Dim factor applied outside the active selection, including when no
/// selection exists yet. Both canvas backends must use the same value.
pub const SELECTION_DIM: f32 = 0.65;

/// One uploaded canvas plus the egui layer.
pub trait OverlayRenderer {
    fn egui_ctx(&self) -> &Context;
    fn on_event(&mut self, window: &Window, event: &WindowEvent) -> bool;
    fn frame_size(&self) -> (u32, u32);
    fn frame(&self) -> Option<CanvasInfo>;
    fn accepts_frame(&self, frame: &CapturedFrame) -> bool {
        self.frame_size() == (frame.width.max(1), frame.height.max(1))
    }
    fn tone(&self) -> &ToneMapSettings;
    fn upload_frame(&mut self, frame: &mut CapturedFrame) -> Result<(), String>;
    fn set_tone(&mut self, tone: ToneMapSettings) -> Result<(), String>;
    fn rebuild(&mut self, ops: &[CompositeOp]) -> Result<(), String>;
    /// Preview one topmost effect op over the current composite (draft mosaic/
    /// blur/solid or an effect being moved/resized). `None` restores the
    /// committed composite and releases the preview snapshot.
    fn preview_effect(&mut self, _op: Option<&CompositeOp>) {}
    fn clear_resources(&mut self);
    fn release_source(&mut self);
    fn read_crop(&self, rect: RectI) -> Result<Vec<u8>, String>;
    fn read_base_crop(&self, rect: RectI) -> Result<(RectI, Vec<u8>), String>;
    /// Read a tone-mapped SDR preview whose longest edge is at most
    /// `max_dimension` pixels. Returns `(width, height, rgba8)`. Backends may
    /// downscale on the GPU; the default reads the full composite.
    fn read_preview(&self, max_dimension: u32) -> Result<(u32, u32, Vec<u8>), String> {
        let (width, height) = self.frame_size();
        let rgba = self.read_crop(RectI::new(0, 0, width as i32, height as i32))?;
        let _ = max_dimension;
        Ok((width, height, rgba))
    }
    fn render_ui(&mut self, window: &Window, build: &mut dyn FnMut(&Context)) -> Duration;
    fn render(&mut self, selection: Option<RectF>) -> Result<bool, String>;
    fn park(&mut self) {
        self.clear_resources();
        self.release_source();
    }
    /// Backend warm-up while the overlay is parked and hidden (wgpu compiles
    /// its lazily created mosaic/blur pipelines here). Default is a no-op.
    fn prewarm_effects(&mut self) {}
    fn trim(&mut self);
    fn restore(&mut self) -> Result<(), String>;
    fn poll(&self);
}

/// Everything a backend needs to build a renderer for one overlay window.
pub struct RendererInit {
    pub window: Arc<Window>,
    pub size: (u32, u32),
    pub scale: f32,
    pub color_state: ColorState,
    /// Native monitor handle; also the warm-cache key.
    pub monitor_handle: isize,
    /// Adapter LUID owning the monitor (Windows); `0` = default adapter.
    /// Binds the render device to the capture adapter so shared NT-handle
    /// textures stay on one GPU.
    pub adapter_luid: u64,
    /// Native window handle (D3D11 swapchain); `None` when unavailable.
    pub window_handle: Option<isize>,
    /// Display connection handle owned by the event loop; required by wgpu
    /// on Wayland when initializing the global instance.
    pub display_handle: Option<winit::event_loop::OwnedDisplayHandle>,
}

/// Backend selector and warm-state cache. The application owns one host for
/// the process; `iris-ui` only asks it for a renderer.
pub trait RendererHost {
    fn create(&mut self, init: RendererInit) -> Result<Box<dyn OverlayRenderer>, String>;
    /// Refresh the warm-cache lifetime after an overlay is parked or dropped.
    fn adopt(&mut self, monitor_handle: isize);
    /// When the retained adapter/device must be released.
    fn cache_deadline(&self) -> Option<Instant>;
    /// True while a retained GPU device blocks working-set trimming.
    fn retains_device(&self) -> bool;
    fn expire(&mut self);
}
