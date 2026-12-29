//! Display metadata for the macOS backend.
//!
//! Coordinates follow winit: the virtual desktop origin is the main display's
//! top-left, and each display's `CGDisplayBounds` origin (points) is scaled by
//! its own backing scale factor. Capture sizes are the display mode's physical
//! pixel width/height, not `SCDisplay.width` (which is in points).

use iris_core::frame::{HdrCaptureEncoding, HdrDisplayInfo, MonitorInfo};
use iris_core::geometry::RectI;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSDeviceDescriptionKey, NSScreen};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode,
    CGDisplayPixelsWide, CGGetDisplaysWithPoint, CGGetOnlineDisplayList,
};
use objc2_foundation::{NSDictionary, NSNumber, ns_string};

/// How many nits one unit of the captured FP16 signal represents on macOS.
///
/// Apple expresses EDR values relative to SDR white (1.0). We use the 100-nit
/// reference white used by Apple's HDR reference modes, so a display with
/// `maxEDR = 16` reports a 1600-nit peak.
pub const EDR_REFERENCE_WHITE_NITS: f32 = 100.0;

fn width(mode: &objc2_core_graphics::CGDisplayMode) -> usize {
    CGDisplayMode::pixel_width(Some(mode))
}

fn height(mode: &objc2_core_graphics::CGDisplayMode) -> usize {
    CGDisplayMode::pixel_height(Some(mode))
}

/// Enumerate displays. Call from the main thread when possible; AppKit is
/// queried through `dispatch2::run_on_main`.
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let ids = online_display_ids();
    let screens = screen_info();
    ids.iter()
        .enumerate()
        .map(|(index, &id)| describe(id, index as u32, &screens))
        .collect()
}

fn online_display_ids() -> Vec<CGDirectDisplayID> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    let err = unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != objc2_core_graphics::CGError::Success {
        log::warn!("CGGetOnlineDisplayList failed: {err:?}");
        return Vec::new();
    }
    ids[..count as usize].to_vec()
}

/// Display under the mouse in CoreGraphics' global point space.
///
/// Describes only that display, like the Windows backend: the enumerate path
/// would also copy every other display's mode on the hotkey path.
pub fn monitor_at_cursor() -> Option<MonitorInfo> {
    let point = cursor_point()?;
    let mut ids = [0u32; 8];
    let mut count = 0u32;
    let err =
        unsafe { CGGetDisplaysWithPoint(point, ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != objc2_core_graphics::CGError::Success || count == 0 {
        return None;
    }
    let id = ids[0];
    let screens = screen_info();
    // Keep `MonitorInfo::id` equal to the enumerate index for this display.
    let index = online_display_ids()
        .iter()
        .position(|&online| online == id)
        .unwrap_or(0) as u32;
    Some(describe(id, index, &screens))
}

/// Mouse location in AppKit global points (bottom-left origin), for native
/// menus that take screen coordinates directly.
pub fn appkit_mouse_point() -> Option<objc2_foundation::NSPoint> {
    use objc2_app_kit::NSEvent;
    dispatch2::run_on_main(|_mtm| {
        let p = NSEvent::mouseLocation();
        Some(objc2_foundation::NSPoint::new(p.x, p.y))
    })
}

fn cursor_point() -> Option<CGPoint> {
    use objc2_app_kit::NSEvent;
    use objc2_core_graphics::CGMainDisplayID;
    dispatch2::run_on_main(|_mtm| {
        let p = NSEvent::mouseLocation();
        // Match winit's flip_window_screen_coordinates: screen coordinates are
        // relative to CGMainDisplayID, which can differ from AppKit's
        // `mainScreen` when the user changes the primary display.
        let main_height = CGDisplayBounds(CGMainDisplayID()).size.height;
        Some(CGPoint::new(p.x, main_height - p.y))
    })
}

/// Cursor position as winit logical coordinates (global CG points, top-left
/// origin). Use this for window placement on mixed-DPI virtual desktops;
/// physical pixels have no coherent global meaning there.
pub fn cursor_logical() -> Option<(f64, f64)> {
    let point = cursor_point()?;
    Some((point.x, point.y))
}

/// Mouse location in winit physical pixels (probe support).
pub fn cursor_physical() -> Option<(i32, i32)> {
    let point = cursor_point()?;
    let scale = monitor_at_cursor()
        .map(|monitor| monitor.scale as f64)
        .unwrap_or(1.0);
    Some((
        (point.x * scale).round() as i32,
        (point.y * scale).round() as i32,
    ))
}

/// Backing scale of the display containing (or nearest to) a point given in
/// global physical pixels, used to convert pin window anchors into logical
/// points on mixed-DPI desktops.
pub fn scale_at_physical(x: f64, y: f64) -> Option<f64> {
    let px = x.round() as i32;
    let py = y.round() as i32;
    display_scales()
        .into_iter()
        .min_by_key(|(bounds, _)| {
            let right = (bounds.right() - 1).max(bounds.x);
            let bottom = (bounds.bottom() - 1).max(bounds.y);
            let dx = (px.clamp(bounds.x, right) - px) as i64;
            let dy = (py.clamp(bounds.y, bottom) - py) as i64;
            dx * dx + dy * dy
        })
        .map(|(_, scale)| scale as f64)
}

/// Display bounds and backing scale without AppKit/main-thread hops. Safe to
/// call from the element detector's worker thread.
pub fn display_scales() -> Vec<(RectI, f32)> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    if unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) }
        != objc2_core_graphics::CGError::Success
    {
        return Vec::new();
    }
    ids[..count as usize]
        .iter()
        .filter_map(|&id| {
            let bounds = CGDisplayBounds(id);
            let points_w = bounds.size.width;
            if points_w <= 0.0 {
                return None;
            }
            let pixels_w = CGDisplayCopyDisplayMode(id)
                .map(|mode| CGDisplayMode::pixel_width(Some(&mode)))
                .filter(|w| *w > 0)
                .unwrap_or_else(|| CGDisplayPixelsWide(id)) as f64;
            let scale = (pixels_w / points_w) as f32;
            if !scale.is_finite() || scale <= 0.0 {
                return None;
            }
            Some((
                RectI::new(
                    (bounds.origin.x * scale as f64).round() as i32,
                    (bounds.origin.y * scale as f64).round() as i32,
                    pixels_w as i32,
                    (bounds.size.height * scale as f64).round() as i32,
                ),
                scale,
            ))
        })
        .collect()
}

#[derive(Clone)]
struct ScreenInfo {
    id: CGDirectDisplayID,
    name: String,
    scale: f32,
    edr: f32,
}

fn screen_info() -> Vec<ScreenInfo> {
    dispatch2::run_on_main(|mtm| {
        let screens = NSScreen::screens(mtm);
        let mut out = Vec::with_capacity(screens.count());
        for i in 0..screens.count() {
            let screen = screens.objectAtIndex(i);
            let Some(display_id) = screen_display_id(&screen) else {
                continue;
            };
            let name = screen.localizedName().to_string();
            let scale = screen.backingScaleFactor() as f32;
            let edr = screen
                .maximumPotentialExtendedDynamicRangeColorComponentValue()
                .max(screen.maximumReferenceExtendedDynamicRangeColorComponentValue())
                as f32;
            out.push(ScreenInfo {
                id: display_id,
                name,
                scale,
                edr,
            });
        }
        out
    })
}

fn screen_display_id(screen: &NSScreen) -> Option<CGDirectDisplayID> {
    let key: &NSDeviceDescriptionKey = ns_string!("NSScreenNumber");
    let description = screen.deviceDescription();
    let value: Retained<AnyObject> = object_for_key(&description, key)?;
    let number = value.downcast_ref::<NSNumber>()?;
    Some(number.unsignedIntValue())
}

fn object_for_key(
    description: &NSDictionary<NSDeviceDescriptionKey, AnyObject>,
    key: &NSDeviceDescriptionKey,
) -> Option<Retained<AnyObject>> {
    description.objectForKey(key)
}

fn describe(id: CGDirectDisplayID, index: u32, screens: &[ScreenInfo]) -> MonitorInfo {
    let bounds = CGDisplayBounds(id);
    let mode = CGDisplayCopyDisplayMode(id);
    let pixel_width = mode
        .as_ref()
        .map(|mode| width(mode))
        .filter(|w| *w > 0)
        .unwrap_or_else(|| objc2_core_graphics::CGDisplayPixelsWide(id));
    let pixel_height = mode
        .as_ref()
        .map(|mode| height(mode))
        .filter(|h| *h > 0)
        .unwrap_or_else(|| objc2_core_graphics::CGDisplayPixelsHigh(id));

    let screen = screens.iter().find(|screen| screen.id == id);
    let scale = screen
        .map(|screen| screen.scale)
        .filter(|scale| *scale > 0.0)
        .unwrap_or(if bounds.size.width > 0.0 {
            pixel_width as f32 / bounds.size.width as f32
        } else {
            1.0
        });

    // Match winit: physical position = CG point origin * backing scale.
    let x = (bounds.origin.x * scale as f64).round() as i32;
    let y = (bounds.origin.y * scale as f64).round() as i32;
    let bounds_phys = RectI::new(x, y, pixel_width as i32, pixel_height as i32);

    let hdr = screen
        .map(|screen| screen.edr)
        .filter(|edr| edr.is_finite() && *edr > 1.0)
        .map(|edr| HdrDisplayInfo {
            max_nits: EDR_REFERENCE_WHITE_NITS * edr,
            max_full_frame_nits: EDR_REFERENCE_WHITE_NITS * edr,
            min_nits: 0.0,
            sdr_white_nits: EDR_REFERENCE_WHITE_NITS,
            unit_nits: EDR_REFERENCE_WHITE_NITS,
            capture_encoding: HdrCaptureEncoding::LinearSrgb,
        });

    MonitorInfo {
        id: index,
        device_name: screen
            .map(|screen| screen.name.clone())
            .unwrap_or_else(|| format!("Display {id}")),
        bounds_phys,
        work_phys: bounds_phys,
        scale,
        hdr,
        native_handle: id as isize,
        adapter_luid: 0,
    }
}
