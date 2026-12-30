//! Platform seams shared by the Windows, macOS and Linux implementations.
//!
//! The UI layer talks to the platform, element and renderer seams only; it
//! never imports an OS module. A platform backend supplies:
//!
//! - [`Capture`]: monitor enumeration + one frame (CPU pixels or a shared
//!   texture).
//! - [`Clipboard`]: integer-scaled image copy (CF_DIBV5 + PNG on Windows).
//! - [`WindowOps`]: per-window tweaks (transitions/taskbar/IME), process
//!   initialization, memory trimming and native error dialogs.
//!
//! Shared-texture import is a separate wgpu-facing seam in `iris-gpu-api`, so
//! this crate stays free of GPU framework types.
//!
//! Everything else (`iris-core`, `iris-ui`) is platform-independent. The
//! Windows, macOS and Linux backends implement the same traits; target-specific
//! choices are resolved in `iris-native`, so `iris-ui::overlay` and the canvas
//! do not change.

pub use iris_element::UiElementDetector;
use std::sync::Arc;

use iris_core::export::SaveFormat;
use iris_core::frame::{CapturedFrame, MonitorInfo};

/// Outcome of ensuring the platform element-detection helper is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElementSetup {
    /// This desktop does not need a helper extension.
    NotApplicable,
    /// Window/element detection is ready now.
    Ready,
    /// A helper was installed or enabled; restarting the session activates it.
    NeedsRestart,
    /// Installing or enabling the helper extension failed.
    Declined(String),
}

/// Result of the interactive element-detection setup flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementSetupResult {
    /// Nothing changed.
    Unchanged,
    /// The user declined; the preference was disabled and persisted.
    DisabledPreference,
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("screen capture is unavailable")]
    Unsupported,
    #[error("capture timed out")]
    Timeout,
    #[error("HDR capture format rejected")]
    HdrFormatRejected,
    #[error("capture backend: {0}")]
    Backend(String),
    #[error("no monitor")]
    NoMonitor,
    #[error("screen capture permission denied")]
    PermissionDenied,
    #[error("screen capture cancelled")]
    Cancelled,
}

impl CaptureError {
    /// Only retry errors that could be specific to shared-texture capture.
    pub fn can_retry_cpu(&self) -> bool {
        matches!(
            self,
            Self::Backend(_) | Self::HdrFormatRejected | Self::Unsupported
        )
    }
}

/// Events raised by the OS tray / status-bar integration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    Screenshot,
    About,
    /// Open the settings window (tray / status-bar menu).
    Settings,
    Quit,
    /// Hotkey-triggered clipboard pin; the pin lands centred on the cursor.
    PinClipboard,
    /// Tray-menu clipboard pin; the pin lands at the centre of the screen.
    TrayPinClipboard,
    /// Hotkey-triggered restore of the last closed pin.
    RestorePin,
    /// Tray-menu restore of the last closed pin.
    TrayRestorePin,
    TogglePins,
    PinFiles(Vec<std::path::PathBuf>),
    PinText(String),
}

/// Actions exposed by a pin's context menu. Kept backend-neutral so the
/// native menu can be built by the platform implementation without leaking
/// Win32/AppKit types into `iris-ui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinMenuAction {
    CopyImage,
    SaveImage,
    SaveImageAs,
    CopyOriginal,
    SaveOriginal,
    /// Format chosen from the save-as submenu.
    SaveImageFormat(SaveFormat),
    Thumbnail,
    Brighten,
    Darken,
    RestoreImage,
    ResetZoom,
    CopyText,
    PlainText,
    Topmost,
    Lock,
    Passthrough,
    OpacityDown,
    OpacityUp,
    Close,
}

impl PinMenuAction {
    /// Short localized label for native platform context menus.
    pub fn label(self) -> &'static str {
        match self {
            Self::CopyImage => iris_i18n::t("Copy image"),
            Self::SaveImage => iris_i18n::t("Save image"),
            Self::SaveImageAs => iris_i18n::t("Save image as…"),
            Self::CopyOriginal => iris_i18n::t("Copy original image"),
            Self::SaveOriginal => iris_i18n::t("Save original image as"),
            Self::SaveImageFormat(format) => match format {
                SaveFormat::Png => iris_i18n::t("Save as PNG"),
                SaveFormat::Jpeg => iris_i18n::t("Save as JPG"),
                SaveFormat::Webp => iris_i18n::t("Save as WebP"),
                SaveFormat::Bmp => iris_i18n::t("Save as BMP"),
                SaveFormat::Gif => iris_i18n::t("Save as GIF"),
            },
            Self::Thumbnail => iris_i18n::t("Thumbnail mode"),
            Self::Brighten => iris_i18n::t("Brightness +10%"),
            Self::Darken => iris_i18n::t("Brightness -10%"),
            Self::RestoreImage => iris_i18n::t("Restore original image"),
            Self::ResetZoom => iris_i18n::t("Reset zoom to 100%"),
            Self::CopyText => iris_i18n::t("Copy all text"),
            Self::PlainText => iris_i18n::t("Ignore formatting"),
            Self::Topmost => iris_i18n::t("Pin on top"),
            Self::Lock => iris_i18n::t("Lock"),
            Self::Passthrough => iris_i18n::t("Mouse passthrough"),
            Self::OpacityDown => iris_i18n::t("Opacity -5%"),
            Self::OpacityUp => iris_i18n::t("Opacity +5%"),
            Self::Close => iris_i18n::t("Close"),
        }
    }
}

/// Outcome of a native context menu. `Unsupported` lets `iris-ui` fall back
/// to its in-window egui menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinMenuResult {
    Unsupported,
    Cancelled,
    /// The menu consumed an Escape key press that the owner window may also
    /// observe; the owner should ignore that duplicate Escape.
    CancelledByEscape,
    Selected(PinMenuAction),
}

/// Owned native tray / status-bar service. Dropping it removes the tray item
/// and stops hotkey delivery.
pub trait AppService {
    /// Hidden owner window for transient UI; `0` when the platform has none.
    fn native_handle(&self) -> isize;

    /// Refresh language-dependent native chrome (tray menu/tooltip) after the
    /// interface language changes at runtime. Default is a no-op.
    fn refresh_language(&self) {}

    /// Show a transient OS notification (tray balloon on Windows, Notification
    /// Center on macOS, notification daemon on Linux). Default is a no-op for
    /// backends without one.
    fn notify(&self, _title: &str, _body: &str) {}
}

/// Screen capture backend. Implementations own their capture thread/session
/// and must be safe to call from the UI thread.
pub trait Capture: Send + Sync {
    /// Interactive capture may need a system picker and may return another
    /// output. Wait for its frame before preparing the overlay in that case.
    fn interactive_capture(&self) -> bool {
        false
    }
    fn monitors(&self) -> Vec<MonitorInfo>;
    fn monitor_at_pointer(&self) -> Option<MonitorInfo>;
    /// Blocking capture of one monitor. `shared` asks for a platform shared
    /// texture instead of CPU pixels (ignored when the display is SDR).
    fn capture(&self, monitor: &MonitorInfo, shared: bool) -> Result<CapturedFrame, CaptureError>;
    /// Start background work so the first capture does not pay one-time costs
    /// (macOS: `SCShareableContent` enumeration). Only the resident calls
    /// this; probes keep measuring the cold path. The default is a no-op for
    /// backends without such a split.
    fn warm_up(&self) {}
    /// Drop any retained frame so the next capture cannot return stale pixels.
    fn discard(&self);
    /// Release the capture stream/session but keep the capture device warm
    /// (WGC session on Windows; a stopped stream on macOS). The resident keeps
    /// the stream alive through the park window and uses
    /// [`Self::release_idle`] at expiry; this covers one-shot and probe paths.
    /// The default is a no-op for backends without such a split.
    fn end_capture(&self) {}
    /// Release backend resources that are only useful between capture bursts
    /// (WGC device/pool on Windows; a stopped stream on macOS). Called when the
    /// parked overlay expires or on quit.
    fn release_idle(&self);
}

/// Image clipboard writer.
pub trait Clipboard: Send + Sync {
    /// `owner` is the native window handle that should own the clipboard
    /// contents (the overlay on Windows); other platforms may ignore it.
    fn copy_image(
        &self,
        owner: Option<isize>,
        width: u32,
        height: u32,
        rgba: &[u8],
        png: &[u8],
    ) -> Result<(), String>;

    /// Copy plain text (recognition results) to the clipboard.
    fn copy_text(&self, _text: &str) -> Result<(), String> {
        Err(iris_i18n::t("Text clipboard is not available on this platform").into())
    }

    /// Put a saved file on the clipboard (CF_HDROP / file URL) so it can be
    /// pasted as an attachment. Defaults to unavailable for other backends.
    fn copy_file(&self, _path: &std::path::Path) -> Result<(), String> {
        Err(iris_i18n::t("File clipboard is not available on this platform").into())
    }
    /// Read plain text, used by the inline text editor's paste action.
    fn read_text(&self) -> Result<String, String> {
        Err(iris_i18n::t("Text clipboard is not available on this platform").into())
    }

    /// Read an image from the clipboard as RGBA8, if the platform can supply
    /// one. Defaults to unavailable so other backends stay source-compatible.
    fn read_image(&self) -> Result<iris_core::pin::PinImage, String> {
        Err(iris_i18n::t("Image clipboard reading is not available on this platform").into())
    }

    /// Files dropped on the clipboard (CF_HDROP / NSPasteboardTypeFileURL).
    fn read_files(&self) -> Vec<std::path::PathBuf> {
        Vec::new()
    }
}

/// Per-window and process hooks.
pub trait WindowOps: Send + Sync {
    /// Process-wide setup (DPI awareness on Windows; no-op on macOS).
    fn init_process(&self);
    /// Local UTC offset in seconds (DST included) for save time templates.
    /// Defaults to 0 for backends without timezone lookup.
    fn local_utc_offset_secs(&self) -> i32 {
        0
    }
    /// IrisPick save directory under the OS Pictures folder (Windows can
    /// redirect it away from `%USERPROFILE%\Pictures`). `None` means callers
    /// should use the pure path-policy fallback.
    fn pictures_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Adjust creation-time attributes for the screenshot overlay. Runs before
    /// `create_window`, so flags winit only accepts at creation (an owned window
    /// on Windows, a transparent backing store on macOS) stay in the platform
    /// backend instead of leaking `cfg` branches into the UI.
    fn overlay_attributes(
        &self,
        attrs: winit::window::WindowAttributes,
        _owner: Option<isize>,
        _monitor: &iris_core::frame::MonitorInfo,
    ) -> winit::window::WindowAttributes {
        attrs
    }
    /// Apply overlay window traits before the first show.
    fn prepare_overlay(&self, window: &winit::window::Window);
    /// Position and size the overlay to cover a monitor exactly. macOS needs
    /// a native AppKit path: winit's window creation converts position/size
    /// with the *main* display's scale for every monitor, which misplaces and
    /// shrinks overlays on a secondary display with a different scale.
    /// The default relies on winit's window attributes.
    fn place_overlay(
        &self,
        _window: &winit::window::Window,
        _monitor: &iris_core::frame::MonitorInfo,
    ) {
    }
    /// Re-apply traits that the window system resets on show.
    fn overlay_shown(&self, window: &winit::window::Window);
    /// Native handle for clipboard ownership and similar APIs.
    fn native_handle(&self, window: &winit::window::Window) -> Option<isize>;
    /// Return unused pages to the OS after a transient spike.
    fn trim_memory(&self);
    /// Blocking, user-visible failure report.
    fn show_error(&self, title: &str, message: &str);
    /// Allow/deny IME input on a window (text annotations).
    fn set_ime_allowed(&self, _window: &winit::window::Window, _allowed: bool) {}

    /// Paint a captured frame into the window before the GPU surface presents
    /// its first frame. Backends without a native first-paint path ignore it.
    fn show_overlay_snapshot(
        &self,
        _window: &winit::window::Window,
        _frame: &iris_core::frame::CapturedFrame,
        _preview: Option<iris_core::export::Crop>,
    ) {
    }

    /// Whether this platform paints a native first-paint cover through
    /// [`WindowOps::show_overlay_snapshot`]. When false the overlay skips the
    /// HDR composite readback used to build the cover preview.
    fn paints_overlay_snapshot(&self) -> bool {
        false
    }

    /// Reveal the overlay after the first frame has been presented.
    fn reveal_overlay(&self, _window: &winit::window::Window) {}

    /// Set a pinned window's overall opacity (1.0 = opaque).
    fn set_window_opacity(&self, _window: &winit::window::Window, _opacity: f32) {}

    /// Whether the platform supports window-wide opacity directly. When
    /// `false` (Wayland), pin windows request a transparent premultiplied
    /// surface and scale output alpha during rendering instead.
    fn supports_window_opacity(&self) -> bool {
        true
    }

    /// Whether presenting a GPU frame before `set_visible(true)` is valid.
    /// Wayland forbids committing a buffer to an `xdg_surface` before the
    /// first `xdg_surface.configure` event.
    fn can_present_before_show(&self) -> bool {
        true
    }

    /// Whether hiding an overlay window (`set_visible(false)`) actually
    /// unmaps it for warm parking. On Wayland `set_visible(false)` is a no-op,
    /// so the overlay window/surface must be dropped on close instead.
    fn supports_window_parking(&self) -> bool {
        true
    }

    /// Whether a window created with `visible(false)` stays unmapped.
    /// Wayland has no creation-time visibility flag, so a persistent helper
    /// window would still register with the compositor and appear as a
    /// taskbar/dock entry. Callers skip such helper windows when this is false.
    fn supports_hidden_windows(&self) -> bool {
        true
    }

    /// Let pointer events fall through a pinned window to the apps behind it.
    fn set_mouse_passthrough(&self, _window: &winit::window::Window, _enabled: bool) {}

    /// Keep the exit control interactive during passthrough. Its rectangle is
    /// in physical pixels relative to the content area. None restores input.
    fn set_pin_input_region(
        &self,
        window: &winit::window::Window,
        exit: Option<iris_core::geometry::RectI>,
    ) -> bool {
        self.set_mouse_passthrough(window, exit.is_some());
        true
    }

    /// Apply a pin's requested stacking level. Return false when the desktop
    /// cannot change it so the UI keeps the previous state.
    fn set_pin_topmost(&self, window: &winit::window::Window, enabled: bool) -> bool {
        window.set_window_level(if enabled {
            winit::window::WindowLevel::AlwaysOnTop
        } else {
            winit::window::WindowLevel::Normal
        });
        true
    }

    /// Backing scale of the display where a new pin will be created, used to
    /// convert the logical image border into physical window pixels.
    fn pin_window_scale(&self) -> f64 {
        1.0
    }

    /// Convert a pin window's desired top-left from global physical screen
    /// pixels into the position convention used when the window is shown:
    /// the same physical position on Windows, winit `Position::Logical` in
    /// global CG points on macOS, where physical pixels have no coherent
    /// global meaning on mixed-DPI desktops. `None` leaves placement to the
    /// window system.
    fn pin_position_from_physical(&self, _x: f64, _y: f64) -> Option<winit::dpi::Position> {
        None
    }

    /// Current global cursor position in physical pixels. Used by the overlay
    /// colour picker before the first mouse-move event.
    fn cursor_position(&self) -> Option<winit::dpi::PhysicalPosition<i32>> {
        None
    }

    /// True when this platform's primary shortcut modifier is Command (⌘)
    /// instead of Control. Used by shared UI for pin keyboard shortcuts and
    /// their labels.
    fn primary_modifier_is_command(&self) -> bool {
        false
    }

    /// Whether a chord modifier (Ctrl/Alt/⌘/Win) is physically held right
    /// now, read from live OS key state rather than per-window event
    /// tracking. A window that gains focus in the middle of a global chord
    /// never saw the modifier keydown (it was delivered to another process),
    /// so bare-key shortcuts consult this before acting. Defaults to
    /// `false` (nothing known held).
    fn chord_modifiers_down(&self) -> bool {
        false
    }

    /// Prepare a floating tool window before its first show: suppress native
    /// show/hide animations so pins appear instantly.
    fn prepare_floating_window(&self, _window: &winit::window::Window) {}

    /// Re-apply taskbar/tool-window attributes after the first show; some
    /// window systems reset them while applying visibility flags.
    fn floating_window_shown(&self, _window: &winit::window::Window) {}

    /// Current physical origins by unique pin title before unmapping windows.
    fn pin_window_positions(&self) -> std::collections::HashMap<String, (f64, f64)> {
        Default::default()
    }

    /// Apply per-pin placement in physical pixels and stacking on each map.
    fn pin_window_shown(
        &self,
        window: &winit::window::Window,
        _topmost: bool,
        _bounds: Option<iris_core::geometry::RectF>,
    ) {
        self.floating_window_shown(window);
    }

    /// Open a native, non-clipped context menu for a pin at physical screen
    /// coordinates. The default is unsupported (in-window fallback).
    fn show_pin_menu(
        &self,
        _window: &winit::window::Window,
        _position: winit::dpi::PhysicalPosition<i32>,
        _items: &[PinMenuAction],
    ) -> PinMenuResult {
        PinMenuResult::Unsupported
    }
}

#[derive(Clone)]
pub struct Platform {
    pub capture: Arc<dyn Capture>,
    pub clipboard: Arc<dyn Clipboard>,
    pub window: Arc<dyn WindowOps>,
    /// Absent on platforms without a window/accessibility backend (e.g.
    /// macOS); element mode is simply disabled in that case.
    pub element_detector: Option<Arc<dyn UiElementDetector>>,
}

impl Platform {
    pub fn new(
        capture: Arc<dyn Capture>,
        clipboard: Arc<dyn Clipboard>,
        window: Arc<dyn WindowOps>,
    ) -> Self {
        Self {
            capture,
            clipboard,
            window,
            element_detector: None,
        }
    }

    pub fn with_element_detector(mut self, detector: Arc<dyn UiElementDetector>) -> Self {
        self.element_detector = Some(detector);
        self
    }
}
