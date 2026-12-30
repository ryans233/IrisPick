use std::sync::Arc;
use std::time::{Duration, Instant};

use iris_render_api::{SimpleUi, SimpleWindow, SimpleWindowHost, SimpleWindowOptions};
use winit::dpi::{LogicalSize, PhysicalSize, Size};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId, WindowLevel};

use crate::presenter::D3d11UiPresenter;
use crate::{D3d11Device, D3d11Surface, D3d11Ui, SurfaceMode};

pub struct D3d11SimpleWindow {
    window: Arc<Window>,
    surface: D3d11Surface,
    device: D3d11Device,
    ui: D3d11Ui,
    presenter: D3d11UiPresenter,
    state: egui_winit::State,
    ctx: egui::Context,
    content: Box<dyn SimpleUi>,
    close_on_escape: bool,
    size: (u32, u32),
    close_requested: bool,
    deadline: Option<Instant>,
}

fn hwnd(window: &Window) -> Option<isize> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

impl D3d11SimpleWindow {
    pub fn new(
        event_loop: &ActiveEventLoop,
        options: SimpleWindowOptions,
        device: D3d11Device,
        content: Box<dyn SimpleUi>,
    ) -> Result<Self, String> {
        let requested_size: Size = if options.logical_size {
            LogicalSize::new(options.size.0, options.size.1).into()
        } else {
            PhysicalSize::new(options.size.0, options.size.1).into()
        };
        let mut attrs = Window::default_attributes()
            .with_title(&options.title)
            .with_inner_size(requested_size)
            .with_resizable(options.resizable)
            .with_decorations(options.decorations)
            .with_visible(options.visible);
        if let Some(hook) = options.platform_attributes {
            let app_id = options
                .app_id
                .as_deref()
                .unwrap_or("io.github.irispick.IrisPick");
            attrs = hook(app_id, attrs);
        }
        if options.always_on_top {
            attrs = attrs.with_window_level(WindowLevel::AlwaysOnTop);
        }
        if let Some(position) = options.position {
            attrs = attrs.with_position(position);
        }
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|e| format!("create_window: {e}"))?,
        );
        let inner = window.inner_size();
        let size = (inner.width.max(1), inner.height.max(1));
        let hwnd = hwnd(&window).ok_or_else(|| "no native window handle".to_string())?;
        let surface = D3d11Surface::new(&device, hwnd, size.0, size.1, SurfaceMode::Flip)?;
        let mut ui = D3d11Ui::new(&device)?;
        ui.resize(&device, size.0, size.1)?;
        let presenter = D3d11UiPresenter::new(&device)?;
        let ctx = egui::Context::default();
        iris_fonts::install(&ctx);
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            // D3D11 feature level 11 guarantees 16384 px texture sides.
            Some(16_384),
        );
        Ok(Self {
            window,
            surface,
            device,
            ui,
            presenter,
            state,
            ctx,
            content,
            close_on_escape: options.close_on_escape,
            size,
            close_requested: false,
            deadline: None,
        })
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    pub fn window_id(&self) -> WindowId {
        self.window.id()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Returns `true` when the window should be dropped.
    pub fn handle_event(&mut self, event_loop: &ActiveEventLoop, event: &WindowEvent) -> bool {
        self.content.on_window_event(&self.window, event);
        let response = self.state.on_window_event(&self.window, event);
        if response.repaint {
            self.window.request_redraw();
        }
        match event {
            WindowEvent::CloseRequested => {
                if !self.content.allow_close() {
                    self.window.request_redraw();
                    return false;
                }
                return true;
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.close_on_escape
                    && event.state == ElementState::Pressed
                    && matches!(event.logical_key, Key::Named(NamedKey::Escape))
                {
                    return true;
                }
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    self.size = (size.width, size.height);
                    if let Err(err) = self.surface.resize(&self.device, size.width, size.height) {
                        log::warn!("about surface resize: {err}");
                    }
                    if let Err(err) = self.ui.resize(&self.device, size.width, size.height) {
                        log::warn!("about ui resize: {err}");
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let delay = self.render();
                if self.close_requested {
                    return true;
                }
                let now = Instant::now();
                if delay.is_zero() {
                    self.deadline = None;
                    self.window.request_redraw();
                } else {
                    let deadline = now + delay;
                    self.deadline = Some(deadline);
                    event_loop
                        .set_control_flow(winit::event_loop::ControlFlow::WaitUntil(deadline));
                }
            }
            _ => {}
        }
        false
    }

    fn render(&mut self) -> Duration {
        let raw = self.state.take_egui_input(&self.window);
        let (mut output, close) = self.content.show(&self.ctx, raw);
        if close {
            self.close_requested = true;
        }
        let delay = output
            .viewport_output
            .values()
            .fold(Duration::from_secs(3600), |d, v| d.min(v.repaint_delay));
        self.state
            .handle_platform_output(&self.window, std::mem::take(&mut output.platform_output));
        let scale = self.window.scale_factor() as f32;
        let points = egui::vec2(self.size.0 as f32 / scale, self.size.1 as f32 / scale);
        if let Err(err) = self.ui.render(&self.device, &self.ctx, output, points) {
            log::error!("d3d11 about egui render: {err}");
            return Duration::from_millis(100);
        }
        let Some(view) = self.ui.view() else {
            return Duration::from_millis(100);
        };
        if !self.presenter.present_ui(&self.surface, view) {
            return Duration::from_millis(100);
        }
        delay
    }
}

impl SimpleWindow for D3d11SimpleWindow {
    fn window(&self) -> &Window {
        &self.window
    }

    fn window_id(&self) -> WindowId {
        self.window.id()
    }

    fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn paint_once(&mut self) {
        let _ = self.render();
    }

    fn handle_event(&mut self, event_loop: &ActiveEventLoop, event: &WindowEvent) -> bool {
        D3d11SimpleWindow::handle_event(self, event_loop, event)
    }
}

/// Backend factory for D3D11 simple windows. One device is shared by every
/// simple window; each window still owns its swapchain and egui target.
pub struct D3d11WindowHost {
    device: Option<D3d11Device>,
}

impl D3d11WindowHost {
    pub fn new() -> Self {
        Self { device: None }
    }
}

impl Default for D3d11WindowHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SimpleWindowHost for D3d11WindowHost {
    fn create(
        &mut self,
        event_loop: &ActiveEventLoop,
        options: SimpleWindowOptions,
        content: Box<dyn SimpleUi>,
    ) -> Result<Box<dyn SimpleWindow>, String> {
        let device = match self.device.as_ref() {
            Some(device) => device.clone_handle(),
            None => D3d11Device::new(0)?,
        };
        let window = D3d11SimpleWindow::new(event_loop, options, device.clone_handle(), content)?;
        self.device = Some(device);
        Ok(Box::new(window))
    }
}
