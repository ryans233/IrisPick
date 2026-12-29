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
    // A unit file on disk does not imply a running user manager.
    if !Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        return false;
    }
    Command::new("systemctl")
        .args(["--user", "cat", SERVICE_NAME])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn escape_desktop_exec_arg(raw: &str) -> String {
    // Desktop entries unescape the key's value before parsing Exec quotes.
    // A literal backslash therefore needs four backslashes in the file.
    let mut quoted = String::with_capacity(raw.len() + 2);
    quoted.push('"');
    for ch in raw.chars() {
        match ch {
            '%' => quoted.push_str("%%"),
            '\\' => quoted.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                quoted.push_str(r"\\");
                quoted.push(ch);
            }
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

fn desktop_entry(exec: &Path) -> Result<String, String> {
    let path = exec.to_str().ok_or("autostart path is not UTF-8")?;
    if !exec.is_absolute() || path.chars().any(char::is_control) {
        return Err("invalid autostart executable path".to_owned());
    }
    let quoted = escape_desktop_exec_arg(path);
    let exec_line = if path
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"_./ -".contains(&c))
    {
        format!("{quoted} --daemon")
    } else {
        // Some desktops validate argv[0] before expanding %% and the Exec
        // program name cannot contain '='. Keep the script constant and pass
        // the executable path as a positional argument.
        let script = escape_desktop_exec_arg(r#"exec "$1" --daemon"#);
        format!("/bin/sh -c {script} -- {quoted}")
    };
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=IrisPick\nIcon=io.github.irispick.IrisPick\nExec={exec_line}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    ))
}

fn set_enabled_at(path: &Path, exec: &Path, enabled: bool) -> Result<(), String> {
    if enabled {
        let entry = desktop_entry(exec)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        std::fs::write(path, entry).map_err(|err| err.to_string())?;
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
            return Ok(autostart_path().is_some_and(|path| path.is_file())
                || matches!(
                    state.as_str(),
                    "enabled" | "enabled-runtime" | "static" | "linked" | "linked-runtime"
                ));
        }
    }
    Ok(autostart_path().is_some_and(|path| path.is_file()))
}

pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    if systemd_user_unit_installed() {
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
        // Remove a duplicate only after systemd accepted the change.
        if let Some(path) = autostart_path() {
            set_enabled_at(&path, Path::new(""), false)?;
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
    fn fallback_entry_escapes_special_chars_and_allows_systemd_xdg_generator() {
        let dir = std::env::temp_dir().join(format!("irispick-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("autostart").join("irispick.desktop");
        let exec = Path::new(r#"/opt/Iris Pick/$app`1`%U/"test"\a=b/irispick"#);

        set_enabled_at(&path, exec, true).unwrap();
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("Type=Application"));
        assert!(contents.contains("Icon=io.github.irispick.IrisPick"));
        assert!(contents.lines().any(|line| line == r#"Exec=/bin/sh -c "exec \\"\\$1\\" --daemon" -- "/opt/Iris Pick/\\$app\\`1\\`%%U/\\"test\\"\\\\a=b/irispick""#));
        assert!(!contents.contains("X-systemd-skip=true"));
        assert!(
            desktop_entry(Path::new("/opt/Iris Pick/irispick"))
                .unwrap()
                .contains(r#"Exec="/opt/Iris Pick/irispick" --daemon"#)
        );
        assert!(set_enabled_at(&path, Path::new("/opt/app\nExec=other"), true).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);

        set_enabled_at(&path, exec, false).unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
