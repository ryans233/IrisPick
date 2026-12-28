//! Platform-neutral desktop environment / window manager diagnostic report.
//!
//! Pure data structures shared by platform backends, the settings UI debug
//! card, and CLI probes (`--wm-probe`).

use serde::{Deserialize, Serialize};

/// Status of one runtime capability or WM-specific enhancement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CapabilityState {
    /// Native or WM-enhanced path is active.
    Active,
    /// Running through a portable fallback path.
    Fallback,
    /// Feature is unavailable on the current session or configuration.
    Unavailable,
}

impl CapabilityState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => iris_i18n::t("Enabled"),
            Self::Fallback => iris_i18n::t("Fallback"),
            Self::Unavailable => iris_i18n::t("Unavailable"),
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Fallback => "fallback",
            Self::Unavailable => "unavailable",
        }
    }
}

/// One capability row shown in Settings and `--wm-probe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityItem {
    pub name: String,
    pub state: CapabilityState,
    pub detail: String,
}

/// Snapshot of the detected desktop session, compositor/WM, and active
/// enhancement paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopDiagnostics {
    pub session_protocol: String,
    pub compositor: String,
    pub detection_source: String,
    pub capabilities: Vec<CapabilityItem>,
}

impl DesktopDiagnostics {
    /// Format a plain-text report suitable for `--wm-probe` and clipboard copy.
    pub fn format_report(&self) -> String {
        let mut lines = Vec::with_capacity(self.capabilities.len() + 3);
        lines.push(format!("session_protocol: {}", self.session_protocol));
        lines.push(format!("compositor: {}", self.compositor));
        lines.push(format!("detection_source: {}", self.detection_source));
        for item in &self.capabilities {
            lines.push(format!(
                "[{}] {}: {}",
                item.state.code(),
                item.name,
                item.detail
            ));
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_desktop_diagnostics_report() {
        let diag = DesktopDiagnostics {
            session_protocol: "Wayland".into(),
            compositor: "Niri".into(),
            detection_source: "$NIRI_SOCKET".into(),
            capabilities: vec![
                CapabilityItem {
                    name: "Screen capture".into(),
                    state: CapabilityState::Active,
                    detail: "ext-image-copy-capture-v1".into(),
                },
                CapabilityItem {
                    name: "Global shortcuts".into(),
                    state: CapabilityState::Fallback,
                    detail: "Unix socket IPC".into(),
                },
            ],
        };
        let report = diag.format_report();
        assert!(report.contains("session_protocol: Wayland"));
        assert!(report.contains("compositor: Niri"));
        assert!(report.contains("detection_source: $NIRI_SOCKET"));
        assert!(report.contains("[active] Screen capture: ext-image-copy-capture-v1"));
        assert!(report.contains("[fallback] Global shortcuts: Unix socket IPC"));
    }
}
