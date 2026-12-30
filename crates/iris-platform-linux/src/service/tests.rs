use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use iris_config::{CapabilityItem, CapabilityState, Hotkey, HotkeySettings, Modifier};
use iris_platform::AppEvent;

use crate::tray::TrayCommand;

use super::ipc::{
    decode_command, display_key, ensure_private_ipc_dir, handle_ipc, parse_ipc_command,
    runtime_ipc_paths_from, spawn_ipc_listener, try_instance_lock, wayland_key, wire_command,
};
use super::shortcuts::{
    binding_state, gnome_stored_shortcuts_value, gvariant_quote, hotkey_to_xdg_trigger,
    shortcut_error_is_transient, watch_shortcut_owner,
};
use super::{Callback, PlatformService};

#[test]
fn distinguishes_actual_partial_and_missing_shortcut_grants() {
    assert_eq!(binding_state(0, 0), CapabilityState::Unavailable);
    assert_eq!(binding_state(0, 3), CapabilityState::Unavailable);
    assert_eq!(binding_state(1, 3), CapabilityState::Fallback);
    assert_eq!(binding_state(2, 2), CapabilityState::Active);
}

#[test]
fn shortcut_registration_waits_for_a_replacement_owner() {
    use futures_lite::future::{block_on, pending, poll_once};
    block_on(async {
        let (tx, rx) = async_channel::unbounded();
        let mut registration = std::pin::pin!(watch_shortcut_owner(Box::pin(rx), pending()));
        assert!(poll_once(&mut registration).await.is_none());
        tx.try_send(None).unwrap();
        assert!(poll_once(&mut registration).await.is_none());
        tx.try_send(Some(":1.23")).unwrap();
        assert!(poll_once(&mut registration).await.unwrap().unwrap());

        let replaced = futures_util::stream::iter([Some(":1.24")]);
        assert!(watch_shortcut_owner(replaced, pending()).await.unwrap());
        let disconnected = futures_util::stream::iter([None::<&str>]);
        assert!(!watch_shortcut_owner(disconnected, pending()).await.unwrap());
    });
}

#[test]
fn shortcut_registration_does_not_retry_closed_or_refused_sessions() {
    use futures_lite::future::{block_on, ready};
    block_on(async {
        let owners = || futures_util::stream::pending::<Option<&str>>();
        assert!(!watch_shortcut_owner(owners(), ready(Ok(()))).await.unwrap());
        let refusal = ashpd::PortalError::NotAllowed("declined".into());
        let result = watch_shortcut_owner(owners(), ready(Err(refusal.into()))).await;
        assert!(matches!(
            result,
            Err(ashpd::Error::Portal(ashpd::PortalError::NotAllowed(_)))
        ));
        let replaced = || futures_util::stream::iter([Some(":1.55")]);
        assert!(
            !watch_shortcut_owner(replaced(), ready(Ok(())))
                .await
                .unwrap()
        );
        let denied = ashpd::desktop::ResponseError::Cancelled;
        let result = watch_shortcut_owner(replaced(), ready(Err(denied.into()))).await;
        assert!(!shortcut_error_is_transient(&result.unwrap_err()));
    });
}

#[test]
fn shortcut_retries_are_limited_to_service_and_transport_errors() {
    use ashpd::{Error, PortalError};
    assert!(shortcut_error_is_transient(&Error::NoResponse));
    assert!(shortcut_error_is_transient(&Error::PortalNotFound(
        "org.freedesktop.portal.GlobalShortcuts".try_into().unwrap()
    )));
    assert!(shortcut_error_is_transient(
        &zbus::fdo::Error::ServiceUnknown("starting".into()).into()
    ));
    assert!(shortcut_error_is_transient(
        &PortalError::ZBus(zbus::fdo::Error::NoReply("restarting".into()).into()).into()
    ));
    assert!(!shortcut_error_is_transient(
        &zbus::fdo::Error::AccessDenied("denied".into()).into()
    ));
    assert!(!shortcut_error_is_transient(
        &PortalError::NotAllowed("declined".into()).into()
    ));
    assert!(!shortcut_error_is_transient(
        &PortalError::Cancelled("cancelled".into()).into()
    ));
}

#[test]
fn resolves_runtime_ipc_paths() {
    let runtime = Some(Path::new("/run/user/1000"));
    let desktop = display_key("wl", b"wayland-0");
    assert_eq!(
        wayland_key(Path::new("/run/user/1000/wayland-0"), runtime, true),
        desktop
    );
    let fallback = |dir: &str| wayland_key(Path::new("wayland-0"), Some(Path::new(dir)), false);
    assert_ne!(fallback("/tmp/session-a"), fallback("/tmp/session-b"));
    let (lock, sock, needs_private) = runtime_ipc_paths_from(runtime, 1000, &desktop);
    assert_eq!(
        lock,
        PathBuf::from("/run/user/1000/irispick-wl-wayland-0.lock")
    );
    assert_eq!(
        sock,
        PathBuf::from("/run/user/1000/irispick-wl-wayland-0.sock")
    );
    assert!(!needs_private);
    for remote in [
        display_key("x11", b":0"),
        display_key("wl", b"wayland-1"),
        display_key("fd", b"0"),
    ] {
        let (other_lock, other_sock, _) = runtime_ipc_paths_from(runtime, 1000, &remote);
        assert_ne!(lock, other_lock);
        assert_ne!(sock, other_sock);
    }
    let x11 = display_key("x11", b":0.0");
    let (fallback_lock, fallback_sock, needs_private) = runtime_ipc_paths_from(None, 42, &x11);
    assert!(fallback_lock.ends_with("irispick-42/irispick-x11-:0.0.lock"));
    assert!(fallback_sock.ends_with("irispick-42/irispick-x11-:0.0.sock"));
    assert!(needs_private);
    let unusual = display_key("wl", b"/tmp/session/../name\xff");
    assert!(!unusual.contains('/'));
    assert_eq!(unusual, display_key("wl", b"/tmp/session/../name\xff"));
    assert_ne!(unusual, display_key("wl", b"/tmp/session/../name\xfe"));
    assert!(display_key("wl", &[b'x'; 200]).len() < 48);
}

#[test]
fn full_listen_backlog_does_not_block_a_client() {
    let path = std::env::temp_dir().join(format!("iris-busy-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    rustix::net::listen(&listener, 1).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let target = path.clone();
    let worker = std::thread::spawn(move || {
        let mut pending = Vec::new();
        for _ in 0..8 {
            match crate::connect_unix(&target, Some(Duration::from_millis(100))) {
                Ok(client) => pending.push(client),
                Err(err) => {
                    let _ = tx.send((pending.len(), err.kind()));
                    break;
                }
            }
        }
    });
    let result = rx.recv_timeout(Duration::from_secs(2));
    drop(listener);
    std::fs::remove_file(path).unwrap();
    worker.join().unwrap();
    let (queued, error) = result.unwrap();
    assert!(queued > 0);
    assert_eq!(error, std::io::ErrorKind::WouldBlock);
}

#[test]
fn lock_detects_startup_before_ipc_and_reports_actual_failures() {
    let dir = std::env::temp_dir().join(format!("iris-lock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.lock");
    let owner = try_instance_lock(&path).unwrap().unwrap();
    assert!(try_instance_lock(&path).unwrap().is_none());
    assert!(try_instance_lock(&dir).is_err());
    let stop = Arc::new(AtomicBool::new(false));
    assert!(spawn_ipc_listener(&path, stop, Arc::new(|_| {})).is_err());
    assert!(path.is_file());
    drop(owner);
    assert!(try_instance_lock(&path).unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shutdown_closes_even_a_full_tray_queue() {
    let (tray_tx, tray_rx) = async_channel::bounded(1);
    assert!(tray_tx.try_send(TrayCommand::RefreshLanguage).is_ok());
    let observer = tray_tx.clone();
    drop(PlatformService {
        stop: Arc::new(AtomicBool::new(false)),
        tray_tx,
        shortcut_stop_tx: None,
        ipc_thread: None,
        tray_thread: None,
        shortcut_thread: None,
        socket_path: None,
    });
    assert!(observer.is_closed());
    assert!(tray_rx.try_recv().is_ok());
    assert!(matches!(
        tray_rx.try_recv(),
        Err(async_channel::TryRecvError::Closed)
    ));
}

#[test]
fn ensures_private_ipc_dir_and_rejects_symlink() {
    let uid = unsafe { libc::getuid() };
    let base = std::env::temp_dir().join(format!("irispick-svc-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let real_dir = base.join("private");
    ensure_private_ipc_dir(&real_dir, uid).unwrap();
    let meta = std::fs::symlink_metadata(&real_dir).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o700);

    let link = base.join("link");
    std::os::unix::fs::symlink(&real_dir, &link).unwrap();
    assert!(ensure_private_ipc_dir(&link, uid).is_err());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn ipc_payloads_roundtrip_without_shell_or_utf8_conversion() {
    for event in [
        AppEvent::TrayPinClipboard,
        AppEvent::PinText("图\\示\ntext".repeat(100)),
        AppEvent::PinFiles(vec![PathBuf::from(std::ffi::OsString::from_vec(vec![
            b'/', 255,
        ]))]),
    ] {
        let wire = wire_command(&event).unwrap();
        assert!(!wire.contains('\n'));
        assert_eq!(decode_command(&wire), Some(event));
    }
    assert_eq!(decode_command("pin-files [[97]]"), None);
    assert_eq!(decode_command("pin-text missing"), None);
}

#[test]
fn ipc_accepts_one_framed_action_and_reports_without_activation() {
    let (tx, rx) = std::sync::mpsc::channel();
    let callback: Callback = Arc::new(move |event| tx.send(event).unwrap());
    let send = |line: &str| {
        let (mut client, server) = UnixStream::pair().unwrap();
        writeln!(client, "{line}").unwrap();
        handle_ipc(server, &callback).unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        reply
    };
    let event = AppEvent::PinText("two\nlines".into());
    assert_eq!(send(&wire_command(&event).unwrap()), "ok\n");
    assert_eq!(rx.try_recv().unwrap(), event);
    assert!(send("pin-files [[97]]").starts_with("error:"));
    serde_json::from_str::<Vec<CapabilityItem>>(&send("diagnostics")).unwrap();
    assert!(rx.try_recv().is_err());
}

#[test]
fn parses_ipc_commands() {
    assert_eq!(
        parse_ipc_command("screenshot\n"),
        Some(AppEvent::Screenshot)
    );
    assert_eq!(
        parse_ipc_command("pin-clipboard"),
        Some(AppEvent::PinClipboard)
    );
    assert_eq!(parse_ipc_command("restore_pin"), Some(AppEvent::RestorePin));
    assert_eq!(parse_ipc_command("toggle-pins"), Some(AppEvent::TogglePins));
    assert_eq!(parse_ipc_command("settings"), Some(AppEvent::Settings));
    assert_eq!(parse_ipc_command("about"), Some(AppEvent::About));
    assert_eq!(parse_ipc_command("quit"), Some(AppEvent::Quit));
    assert_eq!(parse_ipc_command("unknown"), None);
}

#[test]
fn converts_hotkey_to_xdg_trigger() {
    let alt_shift_1 = Hotkey {
        modifiers: Modifier {
            alt: true,
            shift: true,
            ..Modifier::NONE
        },
        key: "1".into(),
    };
    assert_eq!(
        hotkey_to_xdg_trigger(&alt_shift_1).as_deref(),
        Some("ALT+SHIFT+1")
    );

    let ctrl_a = Hotkey {
        modifiers: Modifier {
            control: true,
            ..Modifier::NONE
        },
        key: "A".into(),
    };
    assert_eq!(hotkey_to_xdg_trigger(&ctrl_a).as_deref(), Some("CTRL+a"));

    let f1 = Hotkey {
        modifiers: Modifier::NONE,
        key: "F1".into(),
    };
    assert_eq!(hotkey_to_xdg_trigger(&f1).as_deref(), Some("F1"));

    let empty = Hotkey {
        modifiers: Modifier::NONE,
        key: String::new(),
    };
    assert_eq!(hotkey_to_xdg_trigger(&empty), None);
}

#[test]
fn formats_gnome_stored_shortcuts() {
    let hotkeys = HotkeySettings {
        screenshot: Hotkey {
            modifiers: Modifier {
                control: true,
                alt: true,
                ..Modifier::NONE
            },
            key: "A".into(),
        },
        pin_clipboard: Hotkey {
            modifiers: Modifier {
                control: true,
                alt: true,
                ..Modifier::NONE
            },
            key: "Q".into(),
        },
        restore_pin: Hotkey {
            modifiers: Modifier::NONE,
            key: String::new(),
        },
    };
    let value = gnome_stored_shortcuts_value(&hotkeys);
    assert!(value.starts_with("@a(sa{sv}) ["));
    assert!(value.contains(
        "('screenshot', {'shortcuts': <['<Control><Alt>a']>, 'description': <'Screenshot'>})"
    ));
    assert!(value.contains(
        "('pin_clipboard', {'shortcuts': <['<Control><Alt>q']>, 'description': <'Pin Clipboard'>})"
    ));
    assert!(
        value.contains(
            "('restore_pin', {'shortcuts': <@as []>, 'description': <'Restore Last Pin'>})"
        )
    );
    assert_eq!(gvariant_quote("a'b"), "'a\\'b'");
}
