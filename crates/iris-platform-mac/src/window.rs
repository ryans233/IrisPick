//! AppKit window/process hooks.

use iris_core::export::Crop;
use iris_core::frame::{CapturedFrame, FrameFormat};
use iris_platform::{PinMenuAction, PinMenuResult, WindowOps};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSAlert, NSAlertStyle, NSApplication, NSApplicationActivationOptions,
    NSApplicationActivationPolicy, NSColor, NSEvent, NSEventModifierFlags, NSRunningApplication,
    NSScreenSaverWindowLevel, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior,
};
use objc2_core_foundation::{CFData, CFRetained};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGDisplayBounds, CGImage,
    CGImageAlphaInfo, CGImageByteOrderInfo, CGMainDisplayID, kCGColorSpaceSRGB,
};
use objc2_foundation::NSString;
use objc2_quartz_core::{CALayer, kCAGravityResize};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

pub struct MacWindowOps;

const FIRST_FRAME_COVER: &str = "IrisPick.FirstFrameCover";

pub(crate) fn ns_view(window: &Window) -> Option<Retained<NSView>> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => unsafe {
            Retained::retain(appkit.ns_view.as_ptr() as *mut NSView)
        },
        _ => None,
    }
}

fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    ns_view(window)?.window()
}

fn content_layer(window: &NSWindow) -> Option<Retained<CALayer>> {
    window.contentView()?.layer()
}

fn remove_cover(layer: &CALayer) {
    if let Some(sublayers) = unsafe { layer.sublayers() } {
        for index in 0..sublayers.count() {
            let sublayer = sublayers.objectAtIndex(index);
            if sublayer
                .name()
                .is_some_and(|name| name.to_string() == FIRST_FRAME_COVER)
            {
                sublayer.removeFromSuperlayer();
            }
        }
    }
}

fn snapshot_image(
    frame: &CapturedFrame,
    preview: Option<&Crop>,
) -> Option<objc2_core_foundation::CFRetained<CGImage>> {
    if frame.format == FrameFormat::Bgra8Srgb && !frame.bytes.is_empty() {
        let width = frame.width as usize;
        let height = frame.height as usize;
        let row = width.checked_mul(4)?;
        if row == 0 || frame.bytes.len() < row * height {
            return None;
        }
        let bitmap = CGBitmapInfo::from_bits_retain(
            CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
        );
        return image_from_rgba(width, height, row, &frame.bytes[..row * height], bitmap);
    }
    let preview = preview?;
    let width = preview.width as usize;
    let height = preview.height as usize;
    let row = width.checked_mul(4)?;
    if row == 0 || preview.rgba.len() < row * height {
        return None;
    }
    let bitmap = CGBitmapInfo::from_bits_retain(
        CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
    );
    image_from_rgba(width, height, row, &preview.rgba[..row * height], bitmap)
}

fn image_from_rgba(
    width: usize,
    height: usize,
    row: usize,
    bytes: &[u8],
    bitmap: CGBitmapInfo,
) -> Option<objc2_core_foundation::CFRetained<CGImage>> {
    let data = CFData::from_bytes(bytes);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            32,
            row,
            Some(&space),
            bitmap,
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

fn apply_overlay_traits(window: &NSWindow) {
    window.setLevel(NSScreenSaverWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    window.setHidesOnDeactivate(false);
    window.setHasShadow(false);
    // A borderless window is shown before the first Metal frame arrives. Keep
    // it transparent so that gap shows the desktop instead of a white backing
    // store; the canvas presents an opaque frame immediately afterwards.
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setAcceptsMouseMovedEvents(true);
    window.setIgnoresMouseEvents(false);
    unsafe { window.setReleasedWhenClosed(false) };
}

impl WindowOps for MacWindowOps {
    fn init_process(&self) {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        }
    }
    fn local_utc_offset_secs(&self) -> i32 {
        chrono::Local::now().offset().local_minus_utc()
    }

    fn overlay_attributes(
        &self,
        attrs: winit::window::WindowAttributes,
        _owner: Option<isize>,
        _monitor: &iris_core::frame::MonitorInfo,
    ) -> winit::window::WindowAttributes {
        // The Metal surface cannot acquire a drawable until the window is on
        // screen, but the window must not expose its white backing store in
        // the gap before the first frame.
        attrs.with_transparent(true)
    }

    fn prepare_overlay(&self, window: &Window) {
        if let Some(window) = ns_window(window) {
            apply_overlay_traits(&window);
        }
    }

    fn place_overlay(&self, window: &Window, monitor: &iris_core::frame::MonitorInfo) {
        let Some(ns) = ns_window(window) else {
            return;
        };
        let display_id = monitor.native_handle as u32;
        let bounds = CGDisplayBounds(display_id);
        let main_height = CGDisplayBounds(CGMainDisplayID()).size.height;
        // CGDisplayBounds uses global points, origin at the main display's
        // top-left, y down. AppKit window frames use the main display's
        // bottom-left, y up; flip the vertical origin.
        let appkit_y = main_height - (bounds.origin.y + bounds.size.height);
        let frame = objc2_core_foundation::CGRect::new(
            objc2_core_foundation::CGPoint::new(bounds.origin.x, appkit_y),
            objc2_core_foundation::CGSize::new(bounds.size.width, bounds.size.height),
        );
        ns.setFrame_display(frame, false);
        log::debug!(
            "place_overlay: display={display_id} frame=({:.0},{:.0},{:.0},{:.0}) main_h={:.0}",
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
            main_height
        );
    }

    fn overlay_shown(&self, window: &Window) {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            // Keep the process as an accessory app: the overlay still becomes
            // active and accepts keyboard input, but without adding a Dock icon.
            app.activate();
            let running = NSRunningApplication::currentApplication();
            let ok =
                running.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
            if let Some(ns) = ns_window(window) {
                apply_overlay_traits(&ns);
                ns.orderFrontRegardless();
                ns.makeKeyAndOrderFront(None);
                log::debug!(
                    "overlay show request: activate={} running_active={} app_active={} visible={} key={} main={} can_key={} on_space={} occlusion={:?}",
                    ok,
                    running.isActive(),
                    app.isActive(),
                    ns.isVisible(),
                    ns.isKeyWindow(),
                    ns.isMainWindow(),
                    ns.canBecomeKeyWindow(),
                    ns.isOnActiveSpace(),
                    ns.occlusionState()
                );
            }
        }
    }

    fn show_overlay_snapshot(
        &self,
        window: &Window,
        frame: &CapturedFrame,
        preview: Option<&Crop>,
    ) {
        let Some(ns) = ns_window(window) else {
            return;
        };
        let Some(layer) = content_layer(&ns) else {
            return;
        };
        remove_cover(&layer);
        layer.setOpacity(1.0);

        let cover = CALayer::new();
        cover.setName(Some(&NSString::from_str(FIRST_FRAME_COVER)));
        cover.setFrame(layer.bounds());
        cover.setContentsScale(window.scale_factor());
        unsafe { cover.setContentsGravity(kCAGravityResize) };
        if let Some(image) = snapshot_image(frame, preview) {
            let contents = unsafe { &*(CFRetained::as_ptr(&image).as_ptr() as *const AnyObject) };
            unsafe { cover.setContents(Some(contents)) };
        } else {
            // HDR/shared frames have no CPU pixels; use a neutral dark cover
            // rather than a harsh black flash.
            cover.setBackgroundColor(Some(
                &NSColor::colorWithSRGBRed_green_blue_alpha(0.12, 0.12, 0.13, 1.0).CGColor(),
            ));
        }
        layer.addSublayer(&cover);
    }

    fn paints_overlay_snapshot(&self) -> bool {
        true
    }

    fn reveal_overlay(&self, window: &Window) {
        if let Some(ns) = ns_window(window)
            && let Some(layer) = content_layer(&ns)
        {
            remove_cover(&layer);
            layer.setOpacity(1.0);
        }
    }

    fn native_handle(&self, window: &Window) -> Option<isize> {
        let handle = window.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view.as_ptr() as isize),
            _ => None,
        }
    }

    fn prepare_floating_window(&self, window: &Window) {
        if let Some(ns) = ns_window(window) {
            // Same reveal gap as the overlay's `apply_overlay_traits`: the
            // Metal surface cannot vend a drawable until the window is
            // ordered in, and AppKit would back the borderless pin with white
            // for those first ticks. Keep the backing transparent so the
            // desktop shows until the first present instead of flashing.
            ns.setAnimationBehavior(NSWindowAnimationBehavior::None);
            ns.setOpaque(false);
            ns.setBackgroundColor(Some(&NSColor::clearColor()));
        }
    }

    fn set_window_opacity(&self, window: &Window, opacity: f32) {
        if let Some(ns) = ns_window(window) {
            ns.setAlphaValue(opacity.clamp(0.1, 1.0) as f64);
        }
    }

    fn set_mouse_passthrough(&self, window: &Window, enabled: bool) {
        if let Some(ns) = ns_window(window) {
            ns.setIgnoresMouseEvents(enabled);
        }
    }

    fn trim_memory(&self) {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut core::ffi::c_void, goal: usize) -> usize;
        }
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }

    fn show_error(&self, title: &str, message: &str) {
        dispatch2::run_on_main(|mtm| {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(title));
            alert.setInformativeText(&NSString::from_str(message));
            alert.setAlertStyle(NSAlertStyle::Critical);
            alert.addButtonWithTitle(&NSString::from_str(iris_i18n::t("OK")));
            alert.runModal();
        });
    }

    fn pin_window_scale(&self) -> f64 {
        crate::display::monitor_at_cursor()
            .map(|monitor| monitor.scale as f64)
            .unwrap_or(1.0)
    }

    fn cursor_position(&self) -> Option<winit::dpi::PhysicalPosition<i32>> {
        let (x, y) = crate::display::cursor_physical()?;
        Some(winit::dpi::PhysicalPosition::new(x, y))
    }

    fn pin_position_from_physical(&self, x: f64, y: f64) -> Option<winit::dpi::Position> {
        let scale = crate::display::scale_at_physical(x, y).unwrap_or(1.0);
        Some(winit::dpi::LogicalPosition::new(x / scale, y / scale).into())
    }

    fn chord_modifiers_down(&self) -> bool {
        dispatch2::run_on_main(|_| {
            let flags = NSEvent::modifierFlags_class();
            flags.intersects(
                NSEventModifierFlags::Control
                    | NSEventModifierFlags::Option
                    | NSEventModifierFlags::Command,
            )
        })
    }

    fn show_pin_menu(
        &self,
        window: &Window,
        position: winit::dpi::PhysicalPosition<i32>,
        items: &[PinMenuAction],
    ) -> PinMenuResult {
        crate::pin_menu::show_pin_menu(window, position, items)
    }
}
