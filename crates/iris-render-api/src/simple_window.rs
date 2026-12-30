//! Generic egui-only windows (about, settings, tool panels).
//!
//! The application selects a backend once (`RendererKind`); a
//! [`SimpleWindowHost`] builds every such window with that backend. Content is
//! backend-neutral: it receives egui input and returns the output plus a close
//! request, so a new window never has to know whether it runs on wgpu or D3D11.

use std::time::Instant;

use egui::{Context, FullOutput, RawInput};
use winit::dpi::Position;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowId};

/// One backend-neutral egui window body. The host owns the platform window,
/// surface, input state and presenter.
pub trait SimpleUi {
    /// Invalidate resources belonging to the previous window and egui context.
    fn on_window_recreated(&mut self) {}

    /// Restore the user's stacking preference when remapping a floating pin.
    fn pin_topmost(&self) -> bool {
        true
    }

    /// Draw one frame. `close` means the window should be dropped after this
    /// frame (the host also closes on `CloseRequested` / Esc).
    fn show(&mut self, ctx: &Context, raw: RawInput) -> (FullOutput, bool);

    /// Observe a native window event before the host's egui state handles it.
    ///
    /// Content can use this to start a native window drag or resize from a
    /// mouse press (e.g. `window.drag_window()` for borderless pin windows).
    /// The default implementation does nothing.
    fn on_window_event(&mut self, _window: &Window, _event: &WindowEvent) {}

    /// Called before the host drops the window on a native close request.
    /// Return `false` to keep it open (e.g. to show an unsaved-changes guard).
    fn allow_close(&mut self) -> bool {
        true
    }

    /// Surface-level opacity multiplier applied by hosts on platforms without
    /// native window-wide opacity (e.g. Wayland premultiplied transparency).
    fn surface_opacity(&self) -> f32 {
        1.0
    }
}

/// A remappable window keeps its UI alive when the compositor requires
/// destroying the native window to hide it. All access is on the UI thread.
impl<T: SimpleUi> SimpleUi for std::rc::Rc<std::cell::RefCell<T>> {
    fn show(&mut self, ctx: &Context, raw: RawInput) -> (FullOutput, bool) {
        self.borrow_mut().show(ctx, raw)
    }
    fn on_window_event(&mut self, window: &Window, event: &WindowEvent) {
        self.borrow_mut().on_window_event(window, event);
    }
    fn allow_close(&mut self) -> bool {
        self.borrow_mut().allow_close()
    }
    fn surface_opacity(&self) -> f32 {
        self.borrow().surface_opacity()
    }
    fn pin_topmost(&self) -> bool {
        self.borrow().pin_topmost()
    }
    fn on_window_recreated(&mut self) {
        self.borrow_mut().on_window_recreated();
    }
}

pub trait SimpleWindow {
    fn window(&self) -> &Window;
    fn window_id(&self) -> WindowId;
    fn deadline(&self) -> Option<Instant>;
    /// Returns `true` when the window should be dropped.
    fn handle_event(&mut self, event_loop: &ActiveEventLoop, event: &WindowEvent) -> bool;
    /// Render and present exactly one frame while the window is still hidden.
    ///
    /// Call between `WindowOps::prepare_floating_window` and
    /// `set_visible(true)`: the compositor would otherwise show the empty
    /// window backing (a white flash on both macOS and Windows) between the
    /// show and the first `RedrawRequested` present. The default is a no-op
    /// for hosts that already present before showing.
    fn paint_once(&mut self) {}
}

/// Platform hook applied to window attributes before creation.
///
/// Receives the requested application id (or the default) and returns the
/// adjusted attributes. Keeps OS window properties out of renderer backends.
pub type PlatformWindowAttributes =
    fn(&str, winit::window::WindowAttributes) -> winit::window::WindowAttributes;

/// Creation-time policy shared by every simple window.
#[derive(Clone, Debug)]
pub struct SimpleWindowOptions {
    pub title: String,
    /// Requested inner size in physical pixels, or logical points when
    /// [`Self::logical_size`] is set.
    pub size: (u32, u32),
    /// Interpret [`Self::size`] as logical points and let the window system
    /// apply the actual (including fractional) window scale factor. Needed
    /// on Wayland where no primary monitor is reported before creation.
    pub logical_size: bool,
    pub resizable: bool,
    /// `true` (the default) closes on Esc. Set `false` when the content uses
    /// Esc for its own cancel/edit action.
    pub close_on_escape: bool,
    /// Whether the window stays above ordinary windows. Defaults to `false`.
    pub always_on_top: bool,
    /// Whether the window has the platform's standard title bar and borders.
    /// Defaults to `true`; set `false` together with a content drag hook for
    /// borderless windows.
    pub decorations: bool,
    /// Initial window position (physical or logical). `None` leaves placement
    /// to the platform.
    pub position: Option<Position>,
    /// Show the window at creation. `false` lets the caller apply native
    /// taskbar/transition attributes before the first paint.
    pub visible: bool,
    /// Request a transparent window backing and premultiplied surface alpha.
    pub transparent: bool,
    /// Allow dithering when reducing gradients to the surface bit depth.
    pub dithering: bool,
    /// Optional platform application ID (e.g. Wayland `xdg_toplevel.app_id`).
    pub app_id: Option<String>,
    /// Platform attribute hook applied at window creation (see
    /// [`PlatformWindowAttributes`]).
    pub platform_attributes: Option<PlatformWindowAttributes>,
}

impl SimpleWindowOptions {
    pub fn new(title: impl Into<String>, size: (u32, u32)) -> Self {
        Self {
            title: title.into(),
            size,
            logical_size: false,
            resizable: false,
            close_on_escape: true,
            always_on_top: false,
            decorations: true,
            position: None,
            visible: true,
            transparent: false,
            dithering: true,
            app_id: None,
            platform_attributes: None,
        }
    }

    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// Interpret [`Self::size`] as logical points instead of physical pixels.
    pub fn logical_size(mut self, logical_size: bool) -> Self {
        self.logical_size = logical_size;
        self
    }

    pub fn close_on_escape(mut self, close: bool) -> Self {
        self.close_on_escape = close;
        self
    }

    /// Keep this window above ordinary windows.
    pub fn always_on_top(mut self, always_on_top: bool) -> Self {
        self.always_on_top = always_on_top;
        self
    }

    /// Show or hide the platform's standard title bar and borders.
    pub fn decorations(mut self, decorations: bool) -> Self {
        self.decorations = decorations;
        self
    }

    /// Place the window at the given physical or logical screen position.
    /// Use `Position::Logical` on mixed-DPI desktops where physical pixels
    /// have no coherent global coordinate space.
    pub fn position(mut self, position: impl Into<Position>) -> Self {
        self.position = Some(position.into());
        self
    }

    /// Control visibility at creation time (see [`Self::visible`]).
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Request a transparent window backing (see [`Self::transparent`]).
    pub fn transparent(mut self, transparent: bool) -> Self {
        self.transparent = transparent;
        self
    }

    pub fn dithering(mut self, enabled: bool) -> Self {
        self.dithering = enabled;
        self
    }

    /// Set the platform application ID (see [`Self::app_id`]).
    pub fn app_id(mut self, app_id: impl Into<String>) -> Self {
        self.app_id = Some(app_id.into());
        self
    }

    /// Install the platform attributes hook applied at creation.
    pub fn platform_attributes(mut self, hook: Option<PlatformWindowAttributes>) -> Self {
        self.platform_attributes = hook;
        self
    }
}

/// Backend factory for [`SimpleWindow`]. One per process, selected from
/// `RendererKind`, so no window can silently pick the other GPU API.
pub trait SimpleWindowHost {
    fn create(
        &mut self,
        event_loop: &ActiveEventLoop,
        options: SimpleWindowOptions,
        content: Box<dyn SimpleUi>,
    ) -> Result<Box<dyn SimpleWindow>, String>;
}
