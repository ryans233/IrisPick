//! Per-user launch-at-login registration.
//!
//! Uses the current user's `Run` key instead of Task Scheduler. A Run entry
//! needs no elevation, is visible in Task Manager's Startup apps (so the user
//! can disable it there), and avoids depending on the Task Scheduler service
//! or creating a scheduled-task security surface. The trade-off is no delayed
//! start or restart-on-failure policy, which this tray app does not need.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW,
    RegSetValueExW,
};
use windows::core::{PCWSTR, w};

/// Whether the current user's `Run` key contains the IrisPick entry.
pub fn launch_at_login_enabled() -> Result<bool, String> {
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            w!("IrisPick"),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            None,
            None,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if status != ERROR_SUCCESS {
        return Err(registry_error(
            iris_i18n::t("Query current-user startup item"),
            status,
        ));
    }
    Ok(true)
}

/// Register or remove IrisPick for the current user's next sign-in.
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|err| {
            iris_i18n::tf(
                "Cannot get IrisPick executable path: {err}",
                &[("err", &err.to_string())],
            )
        })?;
        let command = startup_command(&exe);
        write_run_value(&command)
    } else {
        remove_run_value()
    }
}

fn startup_command(exe: &Path) -> Vec<u16> {
    // Run values are command lines, so a quoted full path is required when
    // the installation directory contains spaces.
    let mut command: Vec<u16> = Vec::new();
    command.push(u16::from(b'"'));
    command.extend(exe.as_os_str().encode_wide());
    command.push(u16::from(b'"'));
    command.push(0);
    command
}

fn write_run_value(command: &[u16]) -> Result<(), String> {
    let mut key = HKEY(std::ptr::null_mut());
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(registry_error(
            iris_i18n::t("Open current-user startup item"),
            status,
        ));
    }
    // REG_SZ stores UTF-16 including the terminating NUL.
    let bytes = unsafe {
        std::slice::from_raw_parts(
            command.as_ptr().cast::<u8>(),
            std::mem::size_of_val(command),
        )
    };
    let status = unsafe { RegSetValueExW(key, w!("IrisPick"), None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if status != ERROR_SUCCESS {
        return Err(registry_error(
            iris_i18n::t("Write current-user startup item"),
            status,
        ));
    }
    log::info!("launch at login: enabled (HKCU Run)");
    Ok(())
}

fn remove_run_value() -> Result<(), String> {
    let mut key = HKEY(std::ptr::null_mut());
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            None,
            KEY_SET_VALUE,
            &mut key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if status != ERROR_SUCCESS {
        return Err(registry_error(
            iris_i18n::t("Open current-user startup item"),
            status,
        ));
    }
    let status = unsafe { RegDeleteValueW(key, w!("IrisPick")) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
        return Err(registry_error(
            iris_i18n::t("Delete current-user startup item"),
            status,
        ));
    }
    log::info!("launch at login: disabled");
    Ok(())
}

fn registry_error(action: &str, status: WIN32_ERROR) -> String {
    iris_i18n::tf(
        "{action} failed (Windows error {code})",
        &[("action", action), ("code", &status.0.to_string())],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_command_quotes_paths_with_spaces() {
        let command = startup_command(Path::new(r"C:\Program Files\IrisPick\irispick.exe"));
        let expected: Vec<u16> = "\"C:\\Program Files\\IrisPick\\irispick.exe\""
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        assert_eq!(command, expected);
    }
}
