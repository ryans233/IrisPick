//! Native Windows system diagnostics: OS/session summary and capability probes.

use iris_config::{CapabilityItem, CapabilityState, SystemDiagnostics};

fn windows_build_number() -> Option<u32> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;

    let mut buf = [0u16; 64];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1).min(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().parse().ok()
}

fn platform_label() -> String {
    let arch = std::env::consts::ARCH;
    match windows_build_number() {
        Some(build) if build >= 22000 => format!("Windows 11 (build {build}, {arch})"),
        Some(build) => format!("Windows 10 (build {build}, {arch})"),
        None => format!("Windows ({arch})"),
    }
}

/// Collect live platform/session capabilities for Settings and
/// `--diagnostics-probe`.
pub fn collect() -> SystemDiagnostics {
    let mut capabilities = Vec::new();

    let wgc = crate::capture::wgc_supported();
    capabilities.push(if wgc {
        CapabilityItem {
            name: iris_i18n::t("Screen capture").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Windows Graphics Capture (WGC)").into(),
        }
    } else {
        CapabilityItem {
            name: iris_i18n::t("Screen capture").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("Windows Graphics Capture is not supported on this system").into(),
        }
    });

    capabilities.push(CapabilityItem {
        name: iris_i18n::t("GPU zero-copy").into(),
        state: CapabilityState::Active,
        detail: if cfg!(feature = "wgpu-backend") {
            iris_i18n::t("DXGI shared NT-handle texture (D3D11 / wgpu import)").into()
        } else {
            iris_i18n::t("DXGI shared NT-handle texture (D3D11)").into()
        },
    });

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
                "DXGI HDR metadata (scRGB FP16) on {hdr} of {total} display(s)",
                &[
                    ("hdr", &hdr_count.to_string()),
                    ("total", &monitors.len().to_string()),
                ],
            )
        } else {
            iris_i18n::t("no HDR display detected").into()
        },
    });

    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Element auto-detection").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("EnumWindows + MSAA IAccessible (UIA refinement optional)").into(),
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Active monitor & cursor").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("GetCursorPos + EnumDisplayMonitors (per-monitor DPI)").into(),
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Global hotkeys").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("RegisterHotKey + low-level keyboard hook").into(),
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("System tray").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("Shell_NotifyIcon notification area").into(),
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Launch at login").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("HKCU Run key").into(),
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Single instance & IPC").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("global named mutex + hidden window messages").into(),
    });
    capabilities.push(CapabilityItem {
        name: iris_i18n::t("Persistent clipboard").into(),
        state: CapabilityState::Active,
        detail: iris_i18n::t("Win32 clipboard (CF_DIBV5 / CF_UNICODETEXT / CF_HDROP)").into(),
    });

    SystemDiagnostics {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: platform_label(),
        session: "Win32 desktop".into(),
        compositor: "DWM (Desktop Window Manager)".into(),
        detection_source: "Win32 / DXGI / Windows.Graphics.Capture".into(),
        capabilities,
        system_action: None,
    }
}
