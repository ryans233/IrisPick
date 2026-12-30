//! Platform-neutral system diagnostic report.
//!
//! Pure data structures shared by platform backends, the Settings diagnostics
//! page, and CLI probes (`--diagnostics-probe`).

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

/// One capability row shown in Settings and `--diagnostics-probe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityItem {
    pub name: String,
    pub state: CapabilityState,
    pub detail: String,
}

/// An OS action the Diagnostics page can trigger directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SystemAction {
    /// Ask macOS (26 and earlier) for Accessibility access and open the
    /// Privacy & Security → Accessibility pane.
    RequestAccessibility,
    /// Open macOS 27.3+ System & App Protection Override and prompt for the
    /// legacy rule; the user must add IrisPick with + and choose Override
    /// System Protections.
    GrantSystemAppProtectionOverride,
}

/// Snapshot of the detected platform, session, compositor/desktop and active
/// capability paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemDiagnostics {
    /// IrisPick application version, e.g. "1.0.0".
    pub version: String,
    /// Operating system / platform summary, e.g. "macOS 26.4 (aarch64)".
    pub platform: String,
    /// Session / windowing protocol, e.g. "Wayland", "Aqua", "Win32 desktop".
    pub session: String,
    /// Desktop environment / compositor / window manager summary.
    pub compositor: String,
    /// How the values above were detected.
    pub detection_source: String,
    pub capabilities: Vec<CapabilityItem>,
    /// Optional remediation action rendered as a button on the Diagnostics page.
    pub system_action: Option<SystemAction>,
}

impl SystemDiagnostics {
    /// Format a plain-text report suitable for `--diagnostics-probe` and
    /// clipboard copy.
    pub fn format_report(&self) -> String {
        let mut lines = Vec::with_capacity(self.capabilities.len() + 5);
        lines.push(format!("version: {}", self.version));
        lines.push(format!("platform: {}", self.platform));
        lines.push(format!("session: {}", self.session));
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
    fn formats_system_diagnostics_report() {
        let diag = SystemDiagnostics {
            version: "1.2.3".into(),
            platform: "TestOS 1.0 (x86_64)".into(),
            session: "Wayland".into(),
            compositor: "Niri".into(),
            detection_source: "$NIRI_SOCKET".into(),
            system_action: None,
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
        assert!(report.contains("version: 1.2.3"));
        assert!(report.contains("platform: TestOS 1.0 (x86_64)"));
        assert!(report.contains("session: Wayland"));
        assert!(report.contains("compositor: Niri"));
        assert!(report.contains("detection_source: $NIRI_SOCKET"));
        assert!(report.contains("[active] Screen capture: ext-image-copy-capture-v1"));
        assert!(report.contains("[fallback] Global shortcuts: Unix socket IPC"));
    }
}
