//! Linux diagnostics assembly for Settings and `--diagnostics-probe`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use iris_config::{CapabilityItem, CapabilityState, SystemDiagnostics};
use serde_json::Value;

use super::{CompositorKind, detect_compositor, probe_wayland_globals};
use crate::compositor_ipc::{niri_request, niri_socket_path};

// ---------------------------------------------------------------------------
// Diagnostics assembly
// ---------------------------------------------------------------------------

fn desktop_file_installed() -> bool {
    let rel = "applications/io.github.irispick.IrisPick.desktop";
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty())
        && PathBuf::from(data_home).join(rel).is_file()
    {
        return true;
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty())
        && PathBuf::from(home).join(".local/share").join(rel).is_file()
    {
        return true;
    }
    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        for dir in std::env::split_paths(&data_dirs) {
            if dir.join(rel).is_file() {
                return true;
            }
        }
    }
    Path::new("/usr/local/share").join(rel).is_file() || Path::new("/usr/share").join(rel).is_file()
}

/// Query whether the session bus exposes the GlobalShortcuts portal. This
/// checks the portal interface itself rather than assuming a compositor or
/// its desktop entry is enough.
fn global_shortcuts_portal_available() -> bool {
    crate::gnome_extension::block_on_timeout(Duration::from_millis(600), async {
        let conn = zbus::Connection::session().await.ok()?;
        let proxy = zbus::Proxy::new(
            &conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.GlobalShortcuts",
        )
        .await
        .ok()?;
        let version: u32 = proxy.get_property("version").await.ok()?;
        Some(version >= 1)
    })
    .flatten()
    .unwrap_or(false)
}

fn query_niri_version(socket: &Path) -> Option<String> {
    let line = niri_request(socket, "\"Version\"\n")?;
    let val: Value = serde_json::from_str(&line).ok()?;
    val.get("Ok")?
        .get("Version")?
        .as_str()
        .map(ToOwned::to_owned)
}

fn platform_label() -> String {
    let name = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let rest = line.strip_prefix("PRETTY_NAME=")?;
                Some(rest.trim().trim_matches('"').to_string())
            })
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Linux".to_string());
    format!("{name} ({})", std::env::consts::ARCH)
}

/// Collect live platform/session diagnostics for Settings and
/// `--diagnostics-probe`.
pub fn collect_diagnostics() -> SystemDiagnostics {
    let (kind, detection_source) = detect_compositor();
    let session_protocol = if crate::wayland::is_wayland() {
        "Wayland"
    } else if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
        "X11"
    } else {
        "Unknown"
    }
    .to_string();

    let mut compositor = kind.display_name();
    if matches!(kind, CompositorKind::Niri)
        && let Some(sock) = niri_socket_path()
        && let Some(ver) = query_niri_version(&sock)
    {
        compositor = format!("Niri ({ver})");
    }

    let x11 = matches!(kind, CompositorKind::X11(_));
    let mut capabilities = if x11 {
        x11_capabilities()
    } else {
        wayland_capabilities(kind)
    };
    let runtime = crate::service::runtime_report();
    let running = runtime.is_some();
    capabilities.push(if running {
        item("Resident IPC", CapabilityState::Active, "Unix socket")
    } else {
        item(
            "Resident IPC",
            CapabilityState::Unavailable,
            iris_i18n::t("No resident response"),
        )
    });
    merge_runtime(&mut capabilities, runtime.unwrap_or_default());
    if !capabilities
        .iter()
        .any(|c| c.name == iris_i18n::t("Global shortcuts"))
    {
        let detail = if x11 {
            iris_i18n::t("X11 GrabKey registration unverified")
        } else if !global_shortcuts_portal_available() {
            iris_i18n::t("GlobalShortcuts portal unavailable")
        } else if !desktop_file_installed() {
            iris_i18n::t("GlobalShortcuts desktop entry missing")
        } else {
            iris_i18n::t("GlobalShortcuts available, binding unverified")
        };
        capabilities.push(item(
            "Global shortcuts",
            CapabilityState::Unavailable,
            detail,
        ));
    }
    let watcher = crate::gnome_extension::block_on_timeout(Duration::from_millis(350), async {
        let conn = zbus::Connection::session().await.ok()?;
        let bus = zbus::fdo::DBusProxy::new(&conn).await.ok()?;
        bus.name_has_owner("org.kde.StatusNotifierWatcher".try_into().ok()?)
            .await
            .ok()
    })
    .flatten()
    .unwrap_or(false);
    capabilities.push(item(
        "Tray host",
        if watcher {
            CapabilityState::Active
        } else {
            CapabilityState::Unavailable
        },
        "org.kde.StatusNotifierWatcher",
    ));
    capabilities.push(match crate::startup::launch_at_login_enabled() {
        Ok(true) => item(
            "Launch at login",
            CapabilityState::Active,
            iris_i18n::t("Enabled"),
        ),
        Ok(false) => item(
            "Launch at login",
            CapabilityState::Unavailable,
            iris_i18n::t("Disabled"),
        ),
        Err(err) => item("Launch at login", CapabilityState::Unavailable, err),
    });

    SystemDiagnostics {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: platform_label(),
        session: session_protocol,
        compositor,
        detection_source,
        capabilities,
        system_action: None,
    }
}

fn item(name: &'static str, state: CapabilityState, detail: impl Into<String>) -> CapabilityItem {
    CapabilityItem {
        name: iris_i18n::t(name).into(),
        state,
        detail: detail.into(),
    }
}

fn merge_runtime(rows: &mut Vec<CapabilityItem>, observations: Vec<CapabilityItem>) {
    for observed in observations {
        let key = match observed.name.as_str() {
            "Last capture" => "Last capture",
            "GPU zero-copy" => "GPU zero-copy",
            "Global shortcuts" => "Global shortcuts",
            _ => continue,
        };
        rows.retain(|row| row.name != iris_i18n::t(key));
        rows.push(item(key, observed.state, observed.detail));
    }
}

fn x11_capabilities() -> Vec<CapabilityItem> {
    use CapabilityState::{Active, Fallback, Unavailable};
    if crate::x11::monitors().is_empty() {
        return vec![item(
            "Screen capture",
            Unavailable,
            iris_i18n::t("No X11 connection"),
        )];
    }
    vec![
        item("Screen capture", Active, "X11 GetImage · SDR"),
        item("GPU zero-copy", Fallback, iris_i18n::t("CPU upload")),
        item("HDR display metadata", Unavailable, "SDR"),
        item("Active monitor & cursor", Active, "RandR / QueryPointer"),
        item("Element auto-detection", Active, "EWMH / QueryTree"),
        item("Pin auto-float & placement", Active, "X11 / EWMH"),
        item("Persistent clipboard", Active, "arboard (X11)"),
    ]
}

fn display_mode_item(mode: &crate::display::DisplayMode) -> CapabilityItem {
    let (state, label) = match mode.hdr_enabled {
        Some(true) => (CapabilityState::Active, "HDR"),
        Some(false) => (CapabilityState::Active, "SDR"),
        None => (CapabilityState::Unavailable, iris_i18n::t("Unknown")),
    };
    let mut detail = format!("{} · {label}", mode.connector);
    if let Some(white) = mode.reference_white {
        detail.push_str(" · ");
        detail.push_str(&iris_i18n::tf(
            "reference white {white} nits",
            &[("white", &white.to_string())],
        ));
    }
    if let Some(peak) = mode.peak {
        detail.push_str(" · ");
        detail.push_str(&iris_i18n::tf(
            "peak {peak} nits",
            &[("peak", &format!("{peak:.1}"))],
        ));
    }
    item("Display mode", state, detail)
}

fn wayland_capabilities(kind: CompositorKind) -> Vec<CapabilityItem> {
    let globals = probe_wayland_globals();
    let mut capabilities = Vec::new();

    // 1. Screen capture
    let capture_item = if let Some(g) = &globals {
        if g.ext_image_copy_capture {
            CapabilityItem {
                name: iris_i18n::t("Screen capture").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("ext-image-copy-capture-v1").into(),
            }
        } else if g.wlr_screencopy_version > 0 {
            CapabilityItem {
                name: iris_i18n::t("Screen capture").into(),
                state: CapabilityState::Active,
                detail: format!(
                    "{} (v{})",
                    iris_i18n::t("wlr-screencopy-unstable-v1"),
                    g.wlr_screencopy_version
                ),
            }
        } else if matches!(kind, CompositorKind::KWin) {
            CapabilityItem {
                name: iris_i18n::t("Screen capture").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("org.kde.KWin.ScreenShot2 / xdg-desktop-portal").into(),
            }
        } else {
            CapabilityItem {
                name: iris_i18n::t("Screen capture").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("xdg-desktop-portal (ScreenCast / Screenshot)").into(),
            }
        }
    } else {
        CapabilityItem {
            name: iris_i18n::t("Screen capture").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        }
    };
    capabilities.push(capture_item);

    // 2. GPU zero-copy
    let zero_copy_item = match &globals {
        None => CapabilityItem {
            name: iris_i18n::t("GPU zero-copy").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        },
        Some(g)
            if g.linux_dmabuf
                && (g.ext_image_copy_capture || g.wlr_screencopy_version >= 3)
                && cfg!(feature = "wgpu-backend") =>
        {
            CapabilityItem {
                name: iris_i18n::t("GPU zero-copy").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("DMA-BUF advertised, import unverified").into(),
            }
        }
        Some(_) if cfg!(feature = "wgpu-backend") => CapabilityItem {
            name: iris_i18n::t("GPU zero-copy").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("PipeWire DMA-BUF import unverified").into(),
        },
        Some(_) => CapabilityItem {
            name: iris_i18n::t("GPU zero-copy").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("built without wgpu-backend").into(),
        },
    };
    capabilities.push(zero_copy_item);

    // 3. Current output modes and available HDR display metadata
    let modes = globals
        .as_ref()
        .map(|_| crate::display::display_modes())
        .unwrap_or_default();
    if modes.is_empty() {
        capabilities.push(item(
            "Display mode",
            CapabilityState::Unavailable,
            iris_i18n::t("Unknown"),
        ));
    }
    capabilities.extend(modes.iter().map(display_mode_item));
    let hdr_item = match &globals {
        None => CapabilityItem {
            name: iris_i18n::t("HDR display metadata").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        },
        Some(g) if g.wp_color_manager => {
            let hdr_count = modes
                .iter()
                .filter(|mode| mode.has_hdr_metadata)
                .count();
            if hdr_count > 0 {
                CapabilityItem {
                    name: iris_i18n::t("HDR display metadata").into(),
                    state: CapabilityState::Active,
                    detail: iris_i18n::tf(
                        "wp-color-management-v1 · HDR metadata on {hdr} of {total} display(s)",
                        &[
                            ("hdr", &hdr_count.to_string()),
                            ("total", &modes.len().to_string()),
                        ],
                    ),
                }
            } else {
                CapabilityItem {
                    name: iris_i18n::t("HDR display metadata").into(),
                    state: CapabilityState::Unavailable,
                    detail: iris_i18n::t(
                        "wp-color-management-v1 · no usable HDR metadata",
                    )
                    .into(),
                }
            }
        }
        Some(_) => CapabilityItem {
            name: iris_i18n::t("HDR display metadata").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t(
                "compositor does not advertise wp_color_manager_v1 (HDR display metadata unavailable)",
            )
            .into(),
        },
    };
    capabilities.push(hdr_item);

    let gnome = matches!(kind, CompositorKind::Gnome).then(crate::extension_status);
    // 4. Active monitor & cursor
    let monitor_item = match kind {
        CompositorKind::Hyprland => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Hyprland j/cursorpos + xdg-output").into(),
        },
        CompositorKind::KWin => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("KWin Scripting workspace.cursorPos").into(),
        },
        CompositorKind::Niri => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("Niri FocusedOutput IPC (focused monitor only; no global cursor)")
                .into(),
        },
        CompositorKind::Sway => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("Sway GET_OUTPUTS IPC (focused monitor only; no global cursor)")
                .into(),
        },
        CompositorKind::Gnome => match gnome.as_ref().expect("GNOME status") {
            crate::GnomeExtensionStatus::Active => CapabilityItem {
                name: iris_i18n::t("Active monitor & cursor").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("GNOME Shell extension pointer position").into(),
            },
            _ => CapabilityItem {
                name: iris_i18n::t("Active monitor & cursor").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("primary wl_output (GNOME Shell extension inactive)").into(),
            },
        },
        _ => CapabilityItem {
            name: iris_i18n::t("Active monitor & cursor").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("primary wl_output").into(),
        },
    };
    capabilities.push(monitor_item);

    // 5. Element auto-detection
    let element_item = match kind {
        CompositorKind::Niri => {
            let tiled_ok = niri_socket_path()
                .and_then(|sock| niri_request(&sock, "\"Windows\"\n"))
                .and_then(|json| crate::ui_detect::niri_tiled_positions_supported(&json));
            if tiled_ok == Some(false) {
                CapabilityItem {
                    name: iris_i18n::t("Element auto-detection").into(),
                    state: CapabilityState::Fallback,
                    detail: iris_i18n::t("Niri floating windows IPC (tiled view positions unavailable on this Niri release)").into(),
                }
            } else {
                CapabilityItem {
                    name: iris_i18n::t("Element auto-detection").into(),
                    state: CapabilityState::Active,
                    detail: iris_i18n::t("Niri scrolling-layout & floating windows IPC").into(),
                }
            }
        }
        CompositorKind::Hyprland => CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Hyprland j/clients + j/layers IPC").into(),
        },
        CompositorKind::Sway => CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Sway GET_TREE windows + split containers").into(),
        },
        CompositorKind::KWin => CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("KWin Scripting stacking order").into(),
        },
        CompositorKind::Gnome => match gnome.as_ref().expect("GNOME status") {
            crate::GnomeExtensionStatus::Active => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("GNOME Shell extension (optional AT-SPI)").into(),
            },
            crate::GnomeExtensionStatus::Disabled => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("GNOME Shell extension installed but disabled").into(),
            },
            crate::GnomeExtensionStatus::Error(err) => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Unavailable,
                detail: iris_i18n::tf(
                    "GNOME Shell extension error: {err}",
                    &[("err", err)],
                ),
            },
            crate::GnomeExtensionStatus::Missing => CapabilityItem {
                name: iris_i18n::t("Element auto-detection").into(),
                state: CapabilityState::Unavailable,
                detail: iris_i18n::t("GNOME Shell extension not installed; enable it in Settings → Advanced → Element Detection").into(),
            },
        },
        _ => CapabilityItem {
            name: iris_i18n::t("Element auto-detection").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("manual selection only").into(),
        },
    };
    capabilities.push(element_item);

    // 6. Pin auto-float & placement
    let pin_item = match kind {
        CompositorKind::Niri => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Niri MoveWindowToFloating + MoveFloatingWindow").into(),
        },
        CompositorKind::Hyprland => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Hyprland windowrulev2 + movewindowpixel").into(),
        },
        CompositorKind::Sway => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("Sway for_window + move position").into(),
        },
        CompositorKind::KWin => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("KWin keepAbove / skipTaskbar / frameGeometry").into(),
        },
        CompositorKind::Gnome => match gnome.as_ref().expect("GNOME status") {
            crate::GnomeExtensionStatus::Active => CapabilityItem {
                name: iris_i18n::t("Pin auto-float & placement").into(),
                state: CapabilityState::Active,
                detail: iris_i18n::t("GNOME Shell extension window placement").into(),
            },
            _ => CapabilityItem {
                name: iris_i18n::t("Pin auto-float & placement").into(),
                state: CapabilityState::Fallback,
                detail: iris_i18n::t("compositor window rules required").into(),
            },
        },
        _ => CapabilityItem {
            name: iris_i18n::t("Pin auto-float & placement").into(),
            state: CapabilityState::Fallback,
            detail: iris_i18n::t("compositor window rules required").into(),
        },
    };
    capabilities.push(pin_item);

    // 7. Overlay shortcut inhibition
    let inhibit_item = match &globals {
        None => CapabilityItem {
            name: iris_i18n::t("Overlay shortcut inhibition").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("no Wayland connection").into(),
        },
        Some(g) if g.keyboard_shortcuts_inhibit => CapabilityItem {
            name: iris_i18n::t("Overlay shortcut inhibition").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("zwp_keyboard_shortcuts_inhibit_manager_v1").into(),
        },
        Some(_) => CapabilityItem {
            name: iris_i18n::t("Overlay shortcut inhibition").into(),
            state: CapabilityState::Unavailable,
            detail: iris_i18n::t("not advertised by compositor").into(),
        },
    };
    capabilities.push(inhibit_item);

    // 8. Persistent clipboard
    // The clipboard owner needs a fresh connection. A single anonymous
    // WAYLAND_SOCKET is already owned by the event loop.
    let named = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let clip_item = match &globals {
        Some(g) if named && g.ext_data_control => CapabilityItem {
            name: iris_i18n::t("Persistent clipboard").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("ext-data-control-v1 (wl-clipboard-rs)").into(),
        },
        Some(g) if named && g.wlr_data_control => CapabilityItem {
            name: iris_i18n::t("Persistent clipboard").into(),
            state: CapabilityState::Active,
            detail: iris_i18n::t("wlr-data-control-unstable-v1 (wl-clipboard-rs)").into(),
        },
        _ if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) => item(
            "Persistent clipboard",
            CapabilityState::Fallback,
            "arboard (XWayland)",
        ),
        _ => item(
            "Persistent clipboard",
            CapabilityState::Unavailable,
            iris_i18n::t("No data-control protocol or XWayland display"),
        ),
    };
    capabilities.push(clip_item);

    capabilities
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_modes_report_the_connector_and_keep_unknown_distinct_from_sdr() {
        let mut mode = crate::display::DisplayMode {
            connector: "DP-2".into(),
            hdr_enabled: Some(true),
            reference_white: Some(140),
            peak: Some(455.515),
            has_hdr_metadata: true,
        };
        let hdr = display_mode_item(&mode);
        assert_eq!(hdr.state, CapabilityState::Active);
        assert!(hdr.detail.starts_with("DP-2 · HDR"));
        assert!(hdr.detail.contains("140"));
        assert!(hdr.detail.contains("455.5"));
        mode.connector = "HDMI-A-1".into();
        mode.reference_white = None;
        mode.peak = None;
        mode.has_hdr_metadata = false;
        mode.hdr_enabled = Some(false);
        let sdr = display_mode_item(&mode);
        assert_eq!(sdr.state, CapabilityState::Active);
        assert_eq!(sdr.detail, "HDMI-A-1 · SDR");
        mode.hdr_enabled = None;
        let unknown = display_mode_item(&mode);
        assert_eq!(unknown.state, CapabilityState::Unavailable);
        assert!(unknown.detail.contains(iris_i18n::t("Unknown")));
    }

    #[test]
    fn reported_import_replaces_the_protocol_prediction() {
        let mut rows = vec![item(
            "GPU zero-copy",
            CapabilityState::Fallback,
            "unverified",
        )];
        merge_runtime(
            &mut rows,
            vec![CapabilityItem {
                name: "GPU zero-copy".into(),
                state: CapabilityState::Active,
                detail: "verified".into(),
            }],
        );
        assert_eq!(
            rows,
            [item("GPU zero-copy", CapabilityState::Active, "verified")]
        );
    }
}
