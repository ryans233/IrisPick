//! Overlay interaction state and recognition UI.
//!
//! GPU canvas, egui presentation and the about window live in the renderer
//! crates; this crate only owns the screenshot overlay.

mod save_dialog;

pub mod overlay;
pub mod pin;
pub mod recognition;

/// Create a floating overlay window that paints above the annotation preview
/// layer. The preview layer (selection border, handles, annotations, labels)
/// is a raw `Order::Foreground` painter, so a default `Order::Middle` window
/// would be covered by it. Every overlay dialog/panel must go through here.
pub(crate) fn overlay_window<'a>(title: impl egui::IntoAtoms<'a>) -> egui::Window<'a> {
    egui::Window::new(title).order(egui::Order::Foreground)
}
