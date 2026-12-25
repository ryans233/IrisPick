//! macOS login-item registration through `SMAppService.mainApp`.
//!
//! This is the ServiceManagement API Apple recommends for a bundled app
//! (macOS 13+, and this project targets macOS 26). It keeps the registration
//! in System Settings → General → Login Items, so the user can inspect or
//! revoke it there. The framework is linked directly because the project does
//! not otherwise depend on `objc2-service-management`.

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::NSError;

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

const STATUS_NOT_REGISTERED: isize = 0;
const STATUS_ENABLED: isize = 1;
const STATUS_REQUIRES_APPROVAL: isize = 2;
const STATUS_NOT_FOUND: isize = 3;

/// Whether IrisPick is currently enabled as a login item.
pub fn launch_at_login_enabled() -> Result<bool, String> {
    let class = AnyClass::get(c"SMAppService").ok_or_else(|| {
        iris_i18n::t(
            "This macOS version does not support login item registration (macOS 13+ required)",
        )
        .to_string()
    })?;
    let service: *mut AnyObject = unsafe { msg_send![class, mainAppService] };
    if service.is_null() {
        return Err(iris_i18n::t("Cannot access IrisPick login item service").to_string());
    }
    let status: isize = unsafe { msg_send![&*service, status] };
    Ok(status == STATUS_ENABLED)
}

/// Register or remove IrisPick for the current user's next login.
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let class = AnyClass::get(c"SMAppService").ok_or_else(|| {
        iris_i18n::t(
            "This macOS version does not support login item registration (macOS 13+ required)",
        )
        .to_string()
    })?;
    // The Objective-C class method is `+mainAppService`; Swift exposes it as
    // `SMAppService.mainApp`. Sending `mainApp` raises NSInvalidArgumentException,
    // which aborts the process when it unwinds through Rust frames.
    let service: *mut AnyObject = unsafe { msg_send![class, mainAppService] };
    if service.is_null() {
        return Err(iris_i18n::t("Cannot access IrisPick login item service").to_string());
    }
    // `mainApp` returns an autoreleased singleton; this process is its owner
    // for the lifetime of the call, and the status/register methods do not
    // transfer ownership.
    let service = unsafe { &*service };
    let status: isize = unsafe { msg_send![service, status] };

    if enabled {
        match status {
            STATUS_ENABLED => return Ok(()),
            STATUS_REQUIRES_APPROVAL => {
                // Registered earlier but disabled by the user. Re-registering
                // would not grant approval; leave it for System Settings.
                log::warn!(
                    "launch at login: registered but requires approval in System Settings → General → Login Items"
                );
                return Ok(());
            }
            _ => {}
        }
        let result: Result<(), Retained<NSError>> =
            unsafe { msg_send![service, registerAndReturnError: _] };
        if let Err(err) = result {
            return Err(iris_i18n::tf(
                "Failed to register login item: {err}",
                &[("err", &err.localizedDescription().to_string())],
            ));
        }
        let status: isize = unsafe { msg_send![service, status] };
        if status == STATUS_REQUIRES_APPROVAL {
            log::warn!(
                "launch at login: enabled, but macOS requires approval in System Settings → General → Login Items"
            );
        } else {
            log::info!("launch at login: enabled");
        }
        Ok(())
    } else {
        if matches!(status, STATUS_NOT_REGISTERED | STATUS_NOT_FOUND) {
            return Ok(());
        }
        let result: Result<(), Retained<NSError>> =
            unsafe { msg_send![service, unregisterAndReturnError: _] };
        if let Err(err) = result {
            let status: isize = unsafe { msg_send![service, status] };
            if matches!(status, STATUS_NOT_REGISTERED | STATUS_NOT_FOUND) {
                return Ok(());
            }
            return Err(iris_i18n::tf(
                "Failed to unregister login item: {err}",
                &[("err", &err.localizedDescription().to_string())],
            ));
        }
        log::info!("launch at login: disabled");
        Ok(())
    }
}
