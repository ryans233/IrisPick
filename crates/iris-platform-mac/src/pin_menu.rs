//! Native macOS context menu for pin windows.
//!
//! `NSMenu` is presented at global screen coordinates with
//! `popUpMenuPositioningItem_atLocation_inView(_,_,nil)`, so it is never
//! clipped by the pin window. Actions are reported via menu item tags.

use std::cell::Cell;

use iris_platform::{PinMenuAction, PinMenuResult};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::{NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSPoint, NSString};

thread_local! {
    /// Selected item index, written by the `pinMenuAction:` selector and read
    /// after `popUpMenu...` returns (the call blocks until the menu closes).
    static SELECTED: Cell<Option<usize>> = const { Cell::new(None) };
}

struct MenuTargetIvars;

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = MenuTargetIvars]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(pinMenuAction:))]
        fn pin_menu_action(&self, sender: Option<&AnyObject>) {
            let tag = sender
                .and_then(|sender| sender.downcast_ref::<NSMenuItem>())
                .map(|item| item.tag())
                .unwrap_or(-1);
            SELECTED.set(usize::try_from(tag).ok());
        }
    }
);

impl MenuTarget {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(MenuTargetIvars);
        unsafe { msg_send![super(this), init] }
    }
}

fn label(action: PinMenuAction) -> &'static str {
    match action {
        PinMenuAction::CopyImage => iris_i18n::t("Copy image"),
        PinMenuAction::SaveImage => iris_i18n::t("Save image"),
        PinMenuAction::CopyOriginal => iris_i18n::t("Copy original image"),
        PinMenuAction::SaveOriginal => iris_i18n::t("Save original image as"),
        PinMenuAction::Thumbnail => iris_i18n::t("Thumbnail mode"),
        PinMenuAction::Brighten => iris_i18n::t("Brightness +10%"),
        PinMenuAction::Darken => iris_i18n::t("Brightness -10%"),
        PinMenuAction::RestoreImage => iris_i18n::t("Restore original image"),
        PinMenuAction::ResetZoom => iris_i18n::t("Reset zoom to 100%"),
        PinMenuAction::CopyText => iris_i18n::t("Copy all text"),
        PinMenuAction::PlainText => iris_i18n::t("Ignore formatting"),
        PinMenuAction::Topmost => iris_i18n::t("Pin on top"),
        PinMenuAction::Lock => iris_i18n::t("Lock"),
        PinMenuAction::Passthrough => iris_i18n::t("Mouse passthrough"),
        PinMenuAction::OpacityDown => iris_i18n::t("Opacity -5%"),
        PinMenuAction::OpacityUp => iris_i18n::t("Opacity +5%"),
        PinMenuAction::Close => iris_i18n::t("Close"),
    }
}

/// Present a native menu at the current global mouse point.
pub fn show_pin_menu(
    _window: &winit::window::Window,
    position: winit::dpi::PhysicalPosition<i32>,
    items: &[PinMenuAction],
) -> PinMenuResult {
    if items.is_empty() {
        return PinMenuResult::Cancelled;
    }

    let mtm = MainThreadMarker::new()
        .ok_or(PinMenuResult::Unsupported)
        .ok();
    let Some(mtm) = mtm else {
        return PinMenuResult::Unsupported;
    };

    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let target = MenuTarget::new();
    let target_obj = unsafe { &*(&*target as *const MenuTarget as *const AnyObject) };
    let action = objc2::sel!(pinMenuAction:);
    for (index, item) in items.iter().enumerate() {
        let entry = unsafe {
            menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(label(*item)),
                Some(action),
                &NSString::from_str(""),
            )
        };
        entry.setTag(index as isize);
        unsafe { entry.setTarget(Some(target_obj)) };
    }

    SELECTED.set(None);
    // Use AppKit's global mouse point directly. The trait's physical position
    // is not a coherent global space across mixed-DPI displays.
    let point = crate::display::appkit_mouse_point()
        .unwrap_or_else(|| NSPoint::new(position.x as f64, -position.y as f64));
    // Apple's NSMenu.h: with `view = nil` the location is interpreted in
    // screen coordinates. Passing the pin's view here would make the same
    // global point be read in view-local coordinates (offset by the pin's
    // origin), which displaced the menu.
    let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, point, None);
    match SELECTED.get() {
        Some(index) if index < items.len() => PinMenuResult::Selected(items[index]),
        _ => PinMenuResult::Cancelled,
    }
}
