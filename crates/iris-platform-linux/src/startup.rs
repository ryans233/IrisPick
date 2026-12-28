//! Login startup management: prefers the `irispick.service` user systemd unit
//! when installed, otherwise falls back to XDG autostart
//! (`~/.config/autostart/irispick.desktop`).

use std::path::{Path, PathBuf};
use std::process::Command;

const SERVICE_NAME: &str = "irispick.service";

fn autostart_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(config.join("autostart").join("irispick.desktop"))
}

fn systemd_user_unit_installed() -> bool {
    let rel = format!("systemd/user/{SERVICE_NAME}");
    let mut candidates = Vec::new();
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(config).join(&rel));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(home).join(".config").join(&rel));
    }
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(data_home).join(&rel));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(home).join(".local/share").join(&rel));
    }
    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        for dir in std::env::split_paths(&data_dirs) {
            candidates.push(dir.join(&rel));
        }
    }
    for fixed in [
        "/etc/systemd/user",
        "/run/current-system/sw/lib/systemd/user",
        "/usr/local/lib/systemd/user",
        "/usr/lib/systemd/user",
    ] {
        candidates.push(Path::new(fixed).join(SERVICE_NAME));
    }
    if candidates.iter().any(|p| p.is_file()) {
        return true;
    }
    Command::new("systemctl")
        .args(["--user", "cat", SERVICE_NAME])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn escape_desktop_exec_arg(raw: &str) -> String {
    // Per XDG Desktop Entry Spec: field code '%' must be doubled first, then
    // reserved characters inside double quotes are backslash-escaped.
    let field_safe = raw.replace('%', "%%");
    let mut quoted = String::with_capacity(field_safe.len() + 2);
    quoted.push('"');
    for ch in field_safe.chars() {
        match ch {
            '\\' | '"' | '$' | '`' => {
                quoted.push('\\');
                quoted.push(ch);
            }
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

fn desktop_entry(exec: &Path) -> String {
    let exec_line = escape_desktop_exec_arg(&exec.display().to_string());
    format!(
        "[Desktop Entry]\nType=Application\nName=IrisPick\nIcon=io.github.irispick.IrisPick\nExec={exec_line} --daemon\nTerminal=false\nX-GNOME-Autostart-enabled=true\nX-systemd-skip=true\n"
    )
}

fn set_enabled_at(path: &Path, exec: &Path, enabled: bool) -> Result<(), String> {
    if enabled {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        std::fs::write(path, desktop_entry(exec)).map_err(|err| err.to_string())?;
    } else if path.exists() {
        std::fs::remove_file(path).map_err(|err| err.to_string())?;
    }
    Ok(())
}

pub fn launch_at_login_enabled() -> Result<bool, String> {
    if systemd_user_unit_installed()
        && let Ok(output) = Command::new("systemctl")
            .args(["--user", "is-enabled", SERVICE_NAME])
            .output()
    {
        let state = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !state.is_empty() {
            return Ok(matches!(
                state.as_str(),
                "enabled" | "enabled-runtime" | "static" | "linked" | "linked-runtime"
            ));
        }
    }
    Ok(autostart_path().is_some_and(|path| path.is_file()))
}

pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    if systemd_user_unit_installed() {
        // Remove any duplicate XDG autostart entry so systemd owns startup.
        if let Some(path) = autostart_path()
            && path.exists()
        {
            let _ = std::fs::remove_file(&path);
        }
        let args: &[&str] = if enabled {
            &["--user", "enable", "--now", SERVICE_NAME]
        } else {
            &["--user", "disable", SERVICE_NAME]
        };
        let output = Command::new("systemctl")
            .args(args)
            .output()
            .map_err(|err| format!("run systemctl: {err}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!(
                "systemctl --user {} {SERVICE_NAME} failed: {stderr}",
                if enabled { "enable --now" } else { "disable" }
            ));
        }
        return Ok(());
    }
    let path = autostart_path().ok_or_else(|| "cannot resolve XDG autostart path".to_string())?;
    let exec = std::env::current_exe().map_err(|err| err.to_string())?;
    set_enabled_at(&path, &exec, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_entry_escapes_special_chars_and_skips_systemd() {
        let dir = std::env::temp_dir().join(format!("irispick-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("autostart").join("irispick.desktop");
        let exec = Path::new("/opt/Iris Pick/$app`1`%U/irispick");

        set_enabled_at(&path, exec, true).unwrap();
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("Type=Application"));
        assert!(contents.contains("Icon=io.github.irispick.IrisPick"));
        assert!(contents.contains(r#"Exec="/opt/Iris Pick/\$app\`1\`%%U/irispick" --daemon"#));
        assert!(contents.contains("X-systemd-skip=true"));

        set_enabled_at(&path, exec, false).unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
