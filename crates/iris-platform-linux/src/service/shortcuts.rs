//! Global shortcut triggers, portal session handling and GNOME stored bindings.

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use iris_config::{CapabilityState, Hotkey, HotkeyAction, HotkeySettings};
use iris_platform::AppEvent;

use super::{APP_ID, Callback, register_host_portal_app, shortcut_status};

/// Convert an IrisPick [`Hotkey`] to the XDG `GlobalShortcuts` trigger string
/// (`CTRL+ALT+SHIFT+LOGO+<keysym>`).
pub fn hotkey_to_xdg_trigger(hotkey: &Hotkey) -> Option<String> {
    if !hotkey.is_bound() {
        return None;
    }
    let mut parts = Vec::new();
    if hotkey.modifiers.control {
        parts.push("CTRL".to_string());
    }
    if hotkey.modifiers.alt {
        parts.push("ALT".to_string());
    }
    if hotkey.modifiers.shift {
        parts.push("SHIFT".to_string());
    }
    if hotkey.modifiers.command {
        parts.push("LOGO".to_string());
    }
    let key = hotkey.key.trim();
    let keysym = if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
        key.to_ascii_lowercase()
    } else if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() {
        key.to_string()
    } else {
        match key {
            "Esc" | "Escape" => "Escape".into(),
            "Enter" | "Return" => "Return".into(),
            "Space" => "space".into(),
            "Tab" => "Tab".into(),
            "PrintScreen" => "Print".into(),
            "Backspace" => "BackSpace".into(),
            "Delete" => "Delete".into(),
            "ArrowUp" => "Up".into(),
            "ArrowDown" => "Down".into(),
            "ArrowLeft" => "Left".into(),
            "ArrowRight" => "Right".into(),
            other if other.starts_with('F') && other[1..].parse::<u8>().is_ok() => {
                other.to_string()
            }
            _ => return None,
        }
    };
    parts.push(keysym);
    Some(parts.join("+"))
}

pub(super) fn hotkey_to_gnome_accelerator(hotkey: &Hotkey) -> Option<String> {
    let trigger = hotkey_to_xdg_trigger(hotkey)?;
    let mut accelerator = String::new();
    let mut parts = trigger.split('+').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            accelerator.push_str(part);
            break;
        }
        match part {
            "CTRL" => accelerator.push_str("<Control>"),
            "ALT" => accelerator.push_str("<Alt>"),
            "SHIFT" => accelerator.push_str("<Shift>"),
            "LOGO" => accelerator.push_str("<Super>"),
            _ => return None,
        }
    }
    Some(accelerator)
}

pub(super) fn gvariant_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('\'');
    out
}

/// GNOME's GlobalShortcuts provider keeps an app's bound shortcuts in dconf
/// and preserves those stored bindings on later `BindShortcuts` calls, ignoring
/// new `preferred_trigger` values. Write IrisPick's current settings back to
/// that store before binding so hotkey changes take effect after restart.
pub(super) fn gnome_stored_shortcuts_value(hotkeys: &HotkeySettings) -> String {
    let mut entries = Vec::with_capacity(3);
    for (action, binding) in hotkeys.entries() {
        let description = match action {
            HotkeyAction::Screenshot => iris_i18n::t("Screenshot"),
            HotkeyAction::PinClipboard => iris_i18n::t("Pin Clipboard"),
            HotkeyAction::RestorePin => iris_i18n::t("Restore Last Pin"),
        };
        let shortcuts = match hotkey_to_gnome_accelerator(binding) {
            Some(accelerator) => format!("<[{}]>", gvariant_quote(&accelerator)),
            None => "<@as []>".to_string(),
        };
        entries.push(format!(
            "({}, {{'shortcuts': {}, 'description': <{}>}})",
            gvariant_quote(shortcut_id(action)),
            shortcuts,
            gvariant_quote(description),
        ));
    }
    format!("@a(sa{{sv}}) [{}]", entries.join(", "))
}

pub(super) fn sync_gnome_stored_shortcuts(hotkeys: &HotkeySettings) {
    if !crate::gnome_extension::is_gnome_session() {
        return;
    }
    let path = format!("/org/gnome/settings-daemon/global-shortcuts/{APP_ID}/shortcuts");
    let value = gnome_stored_shortcuts_value(hotkeys);
    match std::process::Command::new("dconf")
        .args(["write", &path, &value])
        .status()
    {
        Ok(status) if status.success() => {
            log::info!("synced GNOME global shortcuts for {APP_ID}");
        }
        Ok(status) => log::warn!("dconf write GNOME global shortcuts failed: {status}"),
        Err(err) => log::debug!("dconf unavailable; GNOME shortcut sync skipped: {err}"),
    }
}

pub(super) fn shortcut_id(action: HotkeyAction) -> &'static str {
    match action {
        HotkeyAction::Screenshot => "screenshot",
        HotkeyAction::PinClipboard => "pin_clipboard",
        HotkeyAction::RestorePin => "restore_pin",
    }
}

pub(super) fn action_from_shortcut_id(id: &str) -> Option<AppEvent> {
    match id {
        "screenshot" => Some(AppEvent::Screenshot),
        "pin_clipboard" => Some(AppEvent::PinClipboard),
        "restore_pin" => Some(AppEvent::RestorePin),
        _ => None,
    }
}

pub(super) fn binding_state(count: usize, requested: usize) -> CapabilityState {
    if count == 0 {
        CapabilityState::Unavailable
    } else if count == requested {
        CapabilityState::Active
    } else {
        CapabilityState::Fallback
    }
}

pub(super) fn report_shortcuts(
    shortcuts: &[ashpd::desktop::global_shortcuts::Shortcut],
    ids: &[&str],
) {
    let bound: Vec<_> = ids
        .iter()
        .filter_map(|id| {
            let shortcut = shortcuts
                .iter()
                .find(|sc| sc.id() == *id && !sc.trigger_description().trim().is_empty())?;
            Some(format!("{id}={}", shortcut.trigger_description()))
        })
        .collect();
    let detail = format!(
        "GlobalShortcuts {}/{} · {}",
        bound.len(),
        ids.len(),
        bound.join(", ")
    );
    log::info!("{detail}");
    shortcut_status(binding_state(bound.len(), ids.len()), detail);
}

pub(super) async fn run_global_shortcuts(
    callback: Callback,
    hotkeys: HotkeySettings,
    stop_rx: async_channel::Receiver<()>,
) {
    use ashpd::desktop::global_shortcuts::NewShortcut;
    let mut defs = Vec::new();
    let mut ids = Vec::new();
    for (action, binding) in hotkeys.entries() {
        if !binding.is_bound() {
            continue;
        }
        let desc = match action {
            HotkeyAction::Screenshot => iris_i18n::t("Screenshot"),
            HotkeyAction::PinClipboard => iris_i18n::t("Pin Clipboard"),
            HotkeyAction::RestorePin => iris_i18n::t("Restore Last Pin"),
        };
        let mut sc = NewShortcut::new(shortcut_id(action), desc);
        if let Some(trigger) = hotkey_to_xdg_trigger(binding) {
            sc = sc.preferred_trigger(trigger.as_str());
        }
        defs.push(sc);
        ids.push(shortcut_id(action));
    }
    if defs.is_empty() {
        shortcut_status(
            CapabilityState::Unavailable,
            iris_i18n::t("No shortcuts configured").into(),
        );
        return;
    }
    sync_gnome_stored_shortcuts(&hotkeys);
    let mut retry_delay = Duration::from_secs(1);
    loop {
        waiting_for_shortcuts();
        let stop = async {
            let _ = stop_rx.recv().await;
            Ok(false)
        };
        let run = async {
            register_host_portal_app().await;
            let portal = ashpd::desktop::global_shortcuts::GlobalShortcuts::new().await?;
            // Both CreateSession and BindShortcuts wait for a separate Response
            // signal which the old owner cannot send after a portal restart.
            let owners = portal.receive_owner_changed().await?;
            let mut active = None;
            let result = watch_shortcut_owner(owners, async {
                let session = active.insert(portal.create_session().await?);
                shortcut_session(&portal, session, &callback, &defs, &ids).await
            })
            .await;
            // Resolve permission errors before awaiting cleanup. A restart
            // during Close must not convert an explicit refusal into a retry.
            if result.is_err()
                && let Some(session) = active
            {
                let _ = session.close().await;
            }
            result
        };
        match futures_lite::future::or(stop, run).await {
            Ok(true) => retry_delay = Duration::from_secs(1),
            Ok(false) => {
                shortcut_status(
                    CapabilityState::Unavailable,
                    iris_i18n::t("Shortcut session closed").into(),
                );
                break;
            }
            Err(err) => {
                log::info!("GlobalShortcuts: {err}");
                shortcut_status(
                    CapabilityState::Unavailable,
                    format!("GlobalShortcuts · {err}"),
                );
                if !shortcut_error_is_transient(&err) {
                    break;
                }
                // The portal can start after the login service. Stop promptly
                // at shutdown even while waiting for the next attempt.
                let retry = async {
                    async_io::Timer::after(retry_delay).await;
                    true
                };
                let stopped = async {
                    let _ = stop_rx.recv().await;
                    false
                };
                if !futures_lite::future::or(stopped, retry).await {
                    break;
                }
                retry_delay = (retry_delay * 2).min(Duration::from_secs(60));
            }
        }
    }
}

/// Only retry transport and service discovery failures. A response from a
/// permission dialog, including cancellation, is final.
pub(super) fn shortcut_error_is_transient(err: &ashpd::Error) -> bool {
    use zbus::DBusError;
    let dbus = match err {
        ashpd::Error::PortalNotFound(_) | ashpd::Error::NoResponse | ashpd::Error::IO(_) => {
            return true;
        }
        ashpd::Error::Zbus(e) | ashpd::Error::Portal(ashpd::PortalError::ZBus(e)) => e,
        _ => return false,
    };
    let name = match dbus {
        zbus::Error::InputOutput(_)
        | zbus::Error::Connection(..)
        | zbus::Error::InterfaceNotFound => return true,
        zbus::Error::MethodError(name, ..) => name.as_ref(),
        zbus::Error::FDO(e) => e.name(),
        _ => return false,
    };
    matches!(
        name.as_str(),
        "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.NoReply"
            | "org.freedesktop.DBus.Error.Disconnected"
            | "org.freedesktop.DBus.Error.NoServer"
            | "org.freedesktop.DBus.Error.Timeout"
            | "org.freedesktop.DBus.Error.TimedOut"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownMethod"
    )
}

pub(super) fn waiting_for_shortcuts() {
    shortcut_status(
        CapabilityState::Fallback,
        iris_i18n::t("Waiting for shortcut registration").into(),
    );
}

/// Drop the old request as soon as its owner disappears. Wait for the bus
/// to report a replacement before registering with the new owner.
pub(super) async fn watch_shortcut_owner<O>(
    mut owners: impl futures_util::Stream<Item = Option<O>> + Unpin,
    session: impl Future<Output = Result<(), ashpd::Error>>,
) -> Result<bool, ashpd::Error> {
    // A completed refusal or Closed signal wins even if a replacement
    // owner is already waiting in the D-Bus queue.
    let change = futures_lite::future::or(async { session.await.map(|()| None) }, async {
        Ok(owners.next().await)
    })
    .await?;
    match change {
        None => Ok(false),
        Some(Some(_)) => Ok(true),
        Some(None) => {
            waiting_for_shortcuts();
            while let Some(owner) = owners.next().await {
                if owner.is_some() {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

pub(super) async fn shortcut_session<'a>(
    portal: &ashpd::desktop::global_shortcuts::GlobalShortcuts<'a>,
    session: &ashpd::desktop::Session<'a, ashpd::desktop::global_shortcuts::GlobalShortcuts<'a>>,
    callback: &Callback,
    defs: &[ashpd::desktop::global_shortcuts::NewShortcut],
    ids: &[&str],
) -> Result<(), ashpd::Error> {
    use futures_lite::future::or;

    let path = crate::portal::session_path(session)?;
    let mut closed = crate::portal::session_closed(portal, session).await?;
    let ended = async {
        // A lost stream without a Closed signal is a transport failure.
        closed
            .next()
            .await
            .map(|_| ())
            .ok_or(ashpd::Error::NoResponse)
    };
    let bind_and_listen = async {
        let mut activated = portal.receive_activated().await?;
        let mut changed = portal.receive_shortcuts_changed().await?;
        let bound = portal
            .bind_shortcuts(session, defs, None)
            .await?
            .response()?;
        report_shortcuts(bound.shortcuts(), ids);
        let mut last_fire: [Option<Instant>; 3] = [None, None, None];
        let listen = async {
            while let Some(signal) = activated.next().await {
                if signal.session_handle() != path.as_ref() {
                    continue;
                }
                let id = signal.shortcut_id();
                let Some(slot) = ids.iter().position(|&key| key == id) else {
                    continue;
                };
                let now = Instant::now();
                if last_fire[slot]
                    .is_some_and(|prev| now.duration_since(prev) < Duration::from_millis(200))
                {
                    continue;
                }
                last_fire[slot] = Some(now);
                if let Some(event) = action_from_shortcut_id(id) {
                    callback(event);
                }
            }
        };
        let changes = async {
            while let Some(update) = changed.next().await {
                if update.session_handle() == path.as_ref() {
                    report_shortcuts(update.shortcuts(), ids);
                }
            }
        };
        or(listen, changes).await;
        Err(ashpd::Error::NoResponse)
    };
    or(ended, bind_and_listen).await
}
