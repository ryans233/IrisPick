//! Resident Linux service:
//!
//! - A lock and Unix command socket for each graphical display
//! - `org.kde.StatusNotifierItem` + `com.canonical.dbusmenu` tray icon
//! - `org.freedesktop.Notifications` desktop notifications
//! - `org.freedesktop.portal.GlobalShortcuts` listener (degrades cleanly when
//!   unavailable or declined)

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use iris_config::{CapabilityItem, CapabilityState, HotkeySettings};
use iris_platform::{AppEvent, AppService};

use crate::tray::TrayCommand;

mod ipc;
mod shortcuts;

use ipc::{runtime_ipc_paths, spawn_ipc_listener, try_instance_lock};
use shortcuts::run_global_shortcuts;

pub use ipc::{acquire_single_instance, activate_resident, ipc_path, signal_existing_instance};

pub const APP_ID: &str = "io.github.irispick.IrisPick";

const NOTIFICATIONS_SERVICE: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFICATION_TIMEOUT_MS: i32 = 8000;

type Callback = Arc<dyn Fn(AppEvent) + Send + Sync + 'static>;

static INSTANCE_LOCK: OnceLock<(File, PathBuf)> = OnceLock::new();

#[derive(Default)]
struct RuntimeStatus {
    capture: Option<CapabilityItem>,
    import: Option<CapabilityItem>,
    shortcuts: Option<CapabilityItem>,
}
static STATUS: Mutex<RuntimeStatus> = Mutex::new(RuntimeStatus {
    capture: None,
    import: None,
    shortcuts: None,
});

fn status() -> std::sync::MutexGuard<'static, RuntimeStatus> {
    STATUS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn record_capture(name: &str, frame: &iris_core::frame::CapturedFrame) {
    let mut state = status();
    state.capture = Some(CapabilityItem {
        name: "Last capture".into(),
        state: CapabilityState::Active,
        detail: format!(
            "{name} · {} · {}×{} · {:?} ({})",
            frame.monitor.device_name,
            frame.width,
            frame.height,
            frame.format,
            if frame.format.is_hdr() { "HDR" } else { "SDR" }
        ),
    });
    state.import = Some(CapabilityItem {
        name: "GPU zero-copy".into(),
        state: CapabilityState::Fallback,
        detail: iris_i18n::t(if frame.shared.is_some() {
            "Waiting for DMA-BUF import"
        } else {
            "CPU upload"
        })
        .into(),
    });
}

#[cfg(feature = "wgpu-backend")]
pub(crate) fn record_import(modifier: Option<u64>) {
    let (state, detail) = match modifier {
        Some(value) => (
            CapabilityState::Active,
            format!(
                "{} · DRM {value:#018x}",
                iris_i18n::t("Vulkan DMA-BUF import succeeded")
            ),
        ),
        None => (CapabilityState::Fallback, iris_i18n::t("CPU upload").into()),
    };
    status().import = Some(CapabilityItem {
        name: "GPU zero-copy".into(),
        state,
        detail,
    });
}

pub(crate) fn shortcut_status(state: CapabilityState, detail: String) {
    status().shortcuts = Some(CapabilityItem {
        name: "Global shortcuts".into(),
        state,
        detail,
    });
}

fn local_report() -> Vec<CapabilityItem> {
    let state = status();
    [
        state.capture.clone(),
        state.import.clone(),
        state.shortcuts.clone(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The lock is held during renderer and font startup, before IPC can respond.
/// A caller that sees a lock owner will use the normal activation retry loop.
pub fn resident_running() -> Result<bool, String> {
    let (lock, _) = runtime_ipc_paths()?;
    Ok(try_instance_lock(&lock)?.is_none())
}

/// CLI diagnostics run in a different process. Only report observed state
/// from a live daemon, never infer grants from the installed interfaces.
pub(crate) fn runtime_report() -> Option<Vec<CapabilityItem>> {
    let path = ipc_path().ok()?;
    let mut stream = crate::connect_unix(&path, Some(Duration::from_millis(350))).ok()?;
    stream.write_all(b"diagnostics\n").ok()?;
    let mut line = String::new();
    BufReader::new(stream.take(65536))
        .read_line(&mut line)
        .ok()?;
    serde_json::from_str(&line).ok()
}

pub struct PlatformService {
    stop: Arc<AtomicBool>,
    tray_tx: async_channel::Sender<TrayCommand>,
    shortcut_stop_tx: Option<async_channel::Sender<()>>,
    ipc_thread: Option<JoinHandle<()>>,
    tray_thread: Option<JoinHandle<()>>,
    shortcut_thread: Option<JoinHandle<()>>,
    socket_path: Option<PathBuf>,
}

/// Register this process with the right `app_id` so every portal request shares
/// the app's stored permissions and ScreenCast restore token.
pub(crate) async fn register_host_portal_app() {
    if let Ok(app_id) = APP_ID.parse::<ashpd::AppID>()
        && let Err(err) = ashpd::register_host_app(app_id).await
    {
        log::debug!("host portal registry register({APP_ID}) skipped: {err}");
    }
}

impl PlatformService {
    pub fn start(
        on_event: impl Fn(AppEvent) + Send + Sync + 'static,
        hotkeys: HotkeySettings,
    ) -> Result<Self, String> {
        let callback: Callback = Arc::new(on_event);
        let stop = Arc::new(AtomicBool::new(false));
        let (_, socket_path) = INSTANCE_LOCK
            .get()
            .ok_or("cannot serve IPC without a resident lock")?;
        let ipc_thread = spawn_ipc_listener(socket_path, stop.clone(), callback.clone())
            .map_err(|e| format!("start resident IPC listener {}: {e}", socket_path.display()))?;
        crate::clipboard::RESIDENT_ACTIVE.store(true, Ordering::Release);
        let (tray_tx, tray_rx) = async_channel::bounded::<TrayCommand>(8);
        let tray_shutdown = tray_tx.clone();
        let tray_cb = callback.clone();
        let tray_hotkeys = hotkeys.clone();
        let tray_thread = std::thread::Builder::new()
            .name("iris-tray-linux".into())
            .spawn(move || {
                // Allow shutdown to cancel a pending D-Bus operation as well
                // as a wait for the next command.
                futures_lite::future::block_on(futures_lite::future::or(
                    tray_shutdown.closed(),
                    crate::tray::run_tray(tray_cb, tray_hotkeys, tray_rx),
                ));
            })
            .ok();

        let (shortcut_stop_tx, shortcut_thread) =
            if std::env::var_os("IRISPICK_DISABLE_GLOBAL_SHORTCUTS").is_none() {
                let (stop_tx, stop_rx) = async_channel::bounded::<()>(1);
                let sc_cb = callback;
                let sc_hotkeys = hotkeys;
                let thread = std::thread::Builder::new()
                    .name("iris-shortcuts-linux".into())
                    .spawn(move || {
                        if crate::is_x11() {
                            crate::x11_hotkeys::run(sc_cb, sc_hotkeys, stop_rx);
                        } else {
                            futures_lite::future::block_on(run_global_shortcuts(
                                sc_cb, sc_hotkeys, stop_rx,
                            ));
                        }
                    })
                    .ok();
                (Some(stop_tx), thread)
            } else {
                shortcut_status(
                    CapabilityState::Unavailable,
                    "IRISPICK_DISABLE_GLOBAL_SHORTCUTS".into(),
                );
                (None, None)
            };

        Ok(Self {
            stop,
            tray_tx,
            shortcut_stop_tx,
            ipc_thread: Some(ipc_thread),
            tray_thread,
            shortcut_thread,
            socket_path: Some(socket_path.clone()),
        })
    }
}

impl AppService for PlatformService {
    fn native_handle(&self) -> isize {
        0
    }

    fn refresh_language(&self) {
        let _ = self.tray_tx.try_send(TrayCommand::RefreshLanguage);
    }

    fn notify(&self, title: &str, body: &str) {
        let title = title.to_string();
        let body = body.to_string();
        let spawned = std::thread::Builder::new()
            .name("iris-notify-linux".into())
            .spawn(move || {
                futures_lite::future::block_on(send_notification(&title, &body));
            });
        if let Err(err) = spawned {
            log::warn!("notification thread: {err}");
        }
    }
}

async fn send_notification(title: &str, body: &str) {
    let conn = match zbus::Connection::session().await {
        Ok(conn) => conn,
        Err(err) => {
            log::warn!("notification: session bus unavailable: {err}");
            return;
        }
    };
    let proxy = match zbus::Proxy::new(
        &conn,
        NOTIFICATIONS_SERVICE,
        NOTIFICATIONS_PATH,
        NOTIFICATIONS_SERVICE,
    )
    .await
    {
        Ok(proxy) => proxy,
        Err(err) => {
            log::warn!("notification: {NOTIFICATIONS_SERVICE} proxy failed: {err}");
            return;
        }
    };
    let actions: Vec<&str> = Vec::new();
    let hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
    let reply: zbus::Result<u32> = proxy
        .call(
            "Notify",
            &(
                "IrisPick",
                0u32,
                APP_ID,
                title,
                body,
                actions,
                hints,
                NOTIFICATION_TIMEOUT_MS,
            ),
        )
        .await;
    match reply {
        Ok(id) => log::debug!("notification posted: id={id}"),
        Err(err) => log::warn!("notification failed: {err}"),
    }
}

impl Drop for PlatformService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Closing cannot be lost when the refresh queue is full.
        self.tray_tx.close();
        if let Some(tx) = self.shortcut_stop_tx.take() {
            let _ = tx.try_send(());
        }
        crate::clipboard::RESIDENT_ACTIVE.store(false, Ordering::Release);
        crate::clipboard::release_owner();
        if let Some(socket_path) = self.socket_path.take() {
            let _ = std::fs::remove_file(&socket_path);
        }
        if let Some(handle) = self.ipc_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.tray_thread.take() {
            let _ = handle.join();
        }
        // GlobalShortcuts may still be waiting on a user portal dialog; don't hang exit.
        drop(self.shortcut_thread.take());
    }
}

#[cfg(test)]
mod tests;
