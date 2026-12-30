//! Native macOS system diagnostics: OS/session summary and capability probes.

use iris_config::{CapabilityItem, CapabilityState, SystemAction, SystemDiagnostics};
use objc2_application_services::{
    AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFType};
use objc2_foundation::NSProcessInfo;

/// Ask macOS to prompt for Accessibility access (pre-27.3 flow). On macOS
/// 27.3+ ordinary apps are governed by System & App Protection Override and
/// this legacy prompt can be suppressed; use `open_accessibility_settings_pane`
/// as the reliable path there.
pub fn request_accessibility_permission() -> bool {
    let key: &CFType = unsafe { kAXTrustedCheckOptionPrompt.as_ref() };
    let value = CFBoolean::new(true);
    let value_ref: &CFType = value.as_ref();
    let options = CFDictionary::<CFType, CFType>::from_slices(&[key], &[value_ref]);
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_ref())) }
}

/// macOS 27.3 split the old Accessibility pane: assistive technologies stay
/// under Accessibility (`Privacy_AccessibilityApps`), while other AX apps are
/// granted through System & App Protection Override (`Privacy_Accessibility`).
fn uses_system_app_protection_override() -> bool {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    (version.majorVersion, version.minorVersion) >= (27, 3)
}

/// Open the macOS Privacy & Security pane that grants IrisPick AX control:
/// System & App Protection Override on 27.3+, Accessibility before that.
pub fn open_accessibility_settings_pane() -> bool {
    std::process::Command::new("open")
        .arg(
            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility",
        )
        .status()
        .is_ok_and(|status| status.success())
}

fn platform_label() -> String {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    format!(
        "macOS {}.{}.{} ({})",
        version.majorVersion,
        version.minorVersion,
        version.patchVersion,
        std::env::consts::ARCH
    )
}

/// Collect live platform/session capabilities for Settings and
/// `--diagnostics-probe`.
pub fn collect() -> SystemDiagnostics {
    let mut capabilities = Vec::new();

    if crate::capture::has_permission() {
        capabilities.push(CapabilityItem {
            name: iris_i18n::t("Screen capture").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("ScreenCaptureKit HDR / CoreGraphics SDR").into(),
        });
    } else {
        capabilities.push(CapabilityItem {
            name: iris_i18n::t("Screen capture").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("Screen Recording permission not granted (System Settings → Privacy & Security → Screen Recording)").into(),
        });
    }

    let monitors = crate::display::enumerate_monitors();
    let hdr_count = monitors
        .iter()
        .filter(|monitor| monitor.hdr.is_some())
        .count();
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("HDR display metadata").into(),
        state: if hdr_count > 0 {
            CapabilityState::Active
        } else {
            CapabilityState::Unavailable
        },
        detail: if hdr_count > 0 {
            iris_i18n::tf(
                "EDR extended linear scRGB (FP16) on {hdr} of {total} display(s)",
                &[
                    ("hdr", &hdr_count.to_string()),
                    ("total", &monitors.len().to_string()),
                ],
            )
        } else {
            iris_i18n::t("no HDR (EDR) display detected").into()
        },
    });

    capabilities.push(CapabilityItem {
        name: iris_i18n::t("GPU zero-copy").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("IOSurface → Metal shared texture").into(),
    });

    let accessibility_trusted = unsafe { AXIsProcessTrusted() };
    if accessibility_trusted {
        capabilities.push(CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("CGWindowList + AXUIElement (element framing)").into(),
        });
    } else {
        let pane = if uses_system_app_protection_override() {
            iris_i18n::t("System Settings → Privacy & Security → System & App Protection Override")
        } else {
            iris_i18n::t("System Settings → Privacy & Security → Accessibility")
        };
        capabilities.push(CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::tf(
                "Currently falling back to window-only framing (CGWindowList); follow the guide below to enable element framing in {pane}",
                &[("pane", pane)],
            ),
        });
    }

    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Global hotkeys").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("system-wide hotkeys (global-hotkey)").into(),
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("System tray").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("NSStatusItem menu bar").into(),
    });
    capabilities.push(match crate::startup::launch_at_login_enabled() {
        Ok(_) => CapabilityItem {
            name: iris_i18n::t("Launch at login").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("SMAppService main-app login item").into(),
        },
        Err(err) => CapabilityItem {
            name: iris_i18n::t("Launch at login").into(),
            state: CapabilityState::Unavailable,
            detail: err,
        },
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Single instance & IPC").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("file lock + Unix socket IPC").into(),
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Persistent clipboard").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("NSPasteboard").into(),
    });

    SystemDiagnostics {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: platform_label(),
        session: "Aqua".into(),
        compositor: "Quartz (WindowServer)".into(),
        detection_source: "CoreGraphics / AppKit / ApplicationServices".into(),
        capabilities,
        system_action: (!accessibility_trusted).then_some(
            if uses_system_app_protection_override() {
                SystemAction::GrantSystemAppProtectionOverride
            } else {
                SystemAction::RequestAccessibility
            },
        ),
    }
}
