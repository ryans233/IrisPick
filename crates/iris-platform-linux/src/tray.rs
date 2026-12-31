//! `org.kde.StatusNotifierItem` + `com.canonical.dbusmenu` system tray icon
//! served over the session D-Bus via `zbus 5`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use futures_util::StreamExt;
use iris_config::{HotkeyAction, HotkeySettings};
use iris_platform::AppEvent;
use zbus::connection::Builder;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const TRAY_TEMPLATE_PNG: &[u8] = include_bytes!("../assets/tray-template@2x.png");
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const WATCHER_SERVICE: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

const MENU_ROOT: i32 = 0;
const MENU_SCREENSHOT: i32 = 1;
const MENU_PIN_CLIPBOARD: i32 = 2;
const MENU_RESTORE_PIN: i32 = 3;
const MENU_TOGGLE_PINS: i32 = 4;
const MENU_SEP_1: i32 = 5;
const MENU_ABOUT: i32 = 6;
const MENU_SETTINGS: i32 = 7;
const MENU_SEP_2: i32 = 8;
const MENU_QUIT: i32 = 9;

type Callback = Arc<dyn Fn(AppEvent) + Send + Sync + 'static>;
type Pixmap = (i32, i32, Vec<u8>);
type ToolTipTuple = (String, Vec<Pixmap>, String, String);
type MenuLayoutNode = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);
type ItemProps = (i32, HashMap<String, OwnedValue>);

/// Commands sent from `PlatformService` to the D-Bus tray task.
pub(crate) enum TrayCommand {
    RefreshLanguage,
}

/// Convert the embedded monochrome template PNG into a network-byte-order
/// ARGB32 pixmap (`[A, R, G, B]`) with a light glyph and subtle dark halo so
/// it stays crisp on both dark and light status bars.
fn build_argb_pixmap() -> Pixmap {
    let Ok(image) = iris_core::pin::decode_image_bytes(TRAY_TEMPLATE_PNG) else {
        return (16, 16, vec![0xFF; 16 * 16 * 4]);
    };
    let w = image.width as usize;
    let h = image.height as usize;
    let mut alpha_map = vec![0u8; w * h];
    for (idx, px) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
        alpha_map[idx] = px[3];
    }
    let mut argb = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let fg_a = alpha_map[y * w + x] as f32 / 255.0;
            let mut neighbor_max = 0u8;
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                        neighbor_max = neighbor_max.max(alpha_map[ny as usize * w + nx as usize]);
                    }
                }
            }
            let halo_a = (neighbor_max as f32 / 255.0) * 0.65;
            let out_a = fg_a + halo_a * (1.0 - fg_a);
            if out_a <= 1e-4 {
                argb.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                // Foreground: #F2F4F8, halo: #181A1F (straight RGB).
                let r = (242.0 * fg_a + 24.0 * halo_a * (1.0 - fg_a)) / out_a;
                let g = (244.0 * fg_a + 26.0 * halo_a * (1.0 - fg_a)) / out_a;
                let b = (248.0 * fg_a + 31.0 * halo_a * (1.0 - fg_a)) / out_a;
                argb.push((out_a * 255.0).round() as u8);
                argb.push(r.round() as u8);
                argb.push(g.round() as u8);
                argb.push(b.round() as u8);
            }
        }
    }
    (image.width as i32, image.height as i32, argb)
}

fn owned_str(s: &str) -> OwnedValue {
    Value::from(s.to_owned())
        .try_to_owned()
        .expect("string OwnedValue")
}

fn owned_bool(b: bool) -> OwnedValue {
    Value::from(b).try_to_owned().expect("bool OwnedValue")
}

fn menu_item_props(id: i32, hotkeys: &HotkeySettings) -> HashMap<String, OwnedValue> {
    let mut props = HashMap::new();
    match id {
        MENU_ROOT => {
            props.insert("children-display".into(), owned_str("submenu"));
        }
        MENU_SEP_1 | MENU_SEP_2 => {
            props.insert("type".into(), owned_str("separator"));
        }
        MENU_SCREENSHOT => {
            let label = iris_i18n::t("Screenshot");
            props.insert("label".into(), owned_str(label));
            props.insert("enabled".into(), owned_bool(true));
            props.insert("visible".into(), owned_bool(true));
        }
        MENU_PIN_CLIPBOARD => {
            let shortcut = hotkeys.pin_clipboard.label();
            let label = if shortcut.is_empty() {
                iris_i18n::t("Pin Clipboard").to_string()
            } else {
                iris_i18n::tf("Pin Clipboard ({shortcut})", &[("shortcut", &shortcut)])
            };
            props.insert("label".into(), owned_str(&label));
            props.insert("enabled".into(), owned_bool(true));
            props.insert("visible".into(), owned_bool(true));
        }
        MENU_RESTORE_PIN => {
            let shortcut = hotkeys.restore_pin.label();
            let label = if shortcut.is_empty() {
                iris_i18n::t("Restore Last Pin").to_string()
            } else {
                iris_i18n::tf("Restore Last Pin ({shortcut})", &[("shortcut", &shortcut)])
            };
            props.insert("label".into(), owned_str(&label));
            props.insert("enabled".into(), owned_bool(true));
            props.insert("visible".into(), owned_bool(true));
        }
        MENU_TOGGLE_PINS => {
            props.insert(
                "label".into(),
                owned_str(iris_i18n::t("Hide/Show All Pins")),
            );
            props.insert("enabled".into(), owned_bool(true));
            props.insert("visible".into(), owned_bool(true));
        }
        MENU_ABOUT => {
            props.insert("label".into(), owned_str(iris_i18n::t("About")));
            props.insert("enabled".into(), owned_bool(true));
            props.insert("visible".into(), owned_bool(true));
        }
        MENU_SETTINGS => {
            props.insert("label".into(), owned_str(iris_i18n::t("Settings…")));
            props.insert("enabled".into(), owned_bool(true));
            props.insert("visible".into(), owned_bool(true));
        }
        MENU_QUIT => {
            props.insert("label".into(), owned_str(iris_i18n::t("Quit")));
            props.insert("enabled".into(), owned_bool(true));
            props.insert("visible".into(), owned_bool(true));
        }
        _ => {}
    }
    props
}

const MENU_ORDER: [i32; 9] = [
    MENU_SCREENSHOT,
    MENU_PIN_CLIPBOARD,
    MENU_RESTORE_PIN,
    MENU_TOGGLE_PINS,
    MENU_SEP_1,
    MENU_ABOUT,
    MENU_SETTINGS,
    MENU_SEP_2,
    MENU_QUIT,
];

fn build_layout(parent_id: i32, recursion_depth: i32, hotkeys: &HotkeySettings) -> MenuLayoutNode {
    if parent_id != MENU_ROOT {
        return (parent_id, menu_item_props(parent_id, hotkeys), Vec::new());
    }
    let children = if recursion_depth == 0 {
        Vec::new()
    } else {
        MENU_ORDER
            .iter()
            .filter_map(|&id| {
                let node: MenuLayoutNode = (id, menu_item_props(id, hotkeys), Vec::new());
                Value::from(node).try_to_owned().ok()
            })
            .collect()
    };
    (MENU_ROOT, menu_item_props(MENU_ROOT, hotkeys), children)
}

fn menu_action(id: i32) -> Option<AppEvent> {
    match id {
        MENU_SCREENSHOT => Some(AppEvent::Screenshot),
        MENU_PIN_CLIPBOARD => Some(AppEvent::TrayPinClipboard),
        MENU_RESTORE_PIN => Some(AppEvent::TrayRestorePin),
        MENU_TOGGLE_PINS => Some(AppEvent::TogglePins),
        MENU_ABOUT => Some(AppEvent::About),
        MENU_SETTINGS => Some(AppEvent::Settings),
        MENU_QUIT => Some(AppEvent::Quit),
        _ => None,
    }
}

struct StatusNotifierItem {
    callback: Callback,
    pixmap: Pixmap,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "irispick"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "IrisPick"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        vec![self.pixmap.clone()]
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn tool_tip(&self) -> ToolTipTuple {
        (
            String::new(),
            Vec::new(),
            "IrisPick".to_string(),
            iris_i18n::t("IrisPick · Screenshot").to_string(),
        )
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str(MENU_PATH).expect("valid menu path")
    }

    fn activate(&self, _x: i32, _y: i32) {
        (self.callback)(AppEvent::Screenshot);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        (self.callback)(AppEvent::TrayPinClipboard);
    }

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_title(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_attention_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_overlay_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

struct DbusMenu {
    callback: Callback,
    hotkeys: HotkeySettings,
    revision: Arc<AtomicU32>,
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, MenuLayoutNode) {
        let rev = self.revision.load(Ordering::Acquire);
        (rev, build_layout(parent_id, recursion_depth, &self.hotkeys))
    }

    fn get_group_properties(&self, ids: Vec<i32>, _property_names: Vec<String>) -> Vec<ItemProps> {
        let list = if ids.is_empty() {
            MENU_ORDER.to_vec()
        } else {
            ids
        };
        list.into_iter()
            .map(|id| (id, menu_item_props(id, &self.hotkeys)))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<OwnedValue> {
        let props = menu_item_props(id, &self.hotkeys);
        props
            .get(name)
            .cloned()
            .ok_or_else(|| zbus::fdo::Error::Failed(format!("unknown property {name}")))
    }

    fn event(&self, id: i32, event_id: &str, _data: OwnedValue, _timestamp: u32) {
        if event_id == "clicked"
            && let Some(action) = menu_action(id)
        {
            (self.callback)(action);
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event_id, _, _) in events {
            if event_id == "clicked"
                && let Some(action) = menu_action(id)
            {
                (self.callback)(action);
            }
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn items_properties_updated(
        emitter: &SignalEmitter<'_>,
        updated_props: Vec<ItemProps>,
        removed_props: Vec<(i32, Vec<String>)>,
    ) -> zbus::Result<()>;
}

async fn register_with_watcher(conn: &zbus::Connection, service_name: &str) {
    let proxy = zbus::Proxy::new(conn, WATCHER_SERVICE, WATCHER_PATH, WATCHER_SERVICE).await;
    match proxy {
        Ok(proxy) => {
            if let Err(err) = proxy
                .call_noreply("RegisterStatusNotifierItem", &(service_name,))
                .await
            {
                log::warn!("RegisterStatusNotifierItem failed: {err}");
            } else {
                log::info!("registered tray item {service_name} with {WATCHER_SERVICE}");
            }
        }
        Err(err) => log::warn!("StatusNotifierWatcher proxy failed: {err}"),
    }
}

pub(crate) async fn run_tray(
    callback: Callback,
    hotkeys: HotkeySettings,
    cmd_rx: async_channel::Receiver<TrayCommand>,
) {
    let pid = if crate::sandbox::flatpak_app_id().is_some() {
        2
    } else {
        std::process::id()
    };
    let service_name = format!("org.kde.StatusNotifierItem-{pid}-1");
    let revision = Arc::new(AtomicU32::new(1));
    let item = StatusNotifierItem {
        callback: callback.clone(),
        pixmap: build_argb_pixmap(),
    };
    let menu = DbusMenu {
        callback,
        hotkeys: hotkeys.clone(),
        revision: revision.clone(),
    };

    let conn = match Builder::session()
        .and_then(|b| b.name(service_name.as_str()))
        .and_then(|b| b.serve_at(ITEM_PATH, item))
        .and_then(|b| b.serve_at(MENU_PATH, menu))
    {
        Ok(builder) => match builder.build().await {
            Ok(conn) => conn,
            Err(err) => {
                log::warn!("StatusNotifierItem D-Bus build failed: {err}");
                return;
            }
        },
        Err(err) => {
            log::warn!("StatusNotifierItem D-Bus setup failed: {err}");
            return;
        }
    };

    // Watch before the first registration so an arriving host cannot be missed.
    let dbus_proxy = zbus::fdo::DBusProxy::new(&conn).await.ok();
    let mut name_changes = match dbus_proxy.as_ref() {
        Some(proxy) => proxy.receive_name_owner_changed().await.ok(),
        None => None,
    };
    register_with_watcher(&conn, &service_name).await;

    loop {
        enum Next {
            Cmd(Option<TrayCommand>),
            WatcherRestart,
        }
        let next = if let Some(stream) = name_changes.as_mut() {
            let cmd_fut = async { Next::Cmd(cmd_rx.recv().await.ok()) };
            let watch_fut = async {
                while let Some(signal) = stream.next().await {
                    if let Ok(args) = signal.args()
                        && args.name().as_str() == WATCHER_SERVICE
                        && args.new_owner().is_some()
                    {
                        return Next::WatcherRestart;
                    }
                }
                futures_util::future::pending().await
            };
            futures_lite::future::or(cmd_fut, watch_fut).await
        } else {
            Next::Cmd(cmd_rx.recv().await.ok())
        };

        match next {
            Next::WatcherRestart => {
                log::info!("{WATCHER_SERVICE} appeared; re-registering tray item");
                register_with_watcher(&conn, &service_name).await;
            }
            Next::Cmd(Some(TrayCommand::RefreshLanguage)) => {
                let rev = revision.fetch_add(1, Ordering::AcqRel) + 1;
                if let Ok(emitter) = SignalEmitter::new(&conn, MENU_PATH) {
                    let _ = DbusMenu::layout_updated(&emitter, rev, MENU_ROOT).await;
                }
                if let Ok(emitter) = SignalEmitter::new(&conn, ITEM_PATH) {
                    let _ = StatusNotifierItem::new_tool_tip(&emitter).await;
                }
                // Keep unused helper reference clear.
                let _ = (HotkeyAction::Screenshot, &hotkeys);
            }
            Next::Cmd(None) => break,
        }
    }
    drop(conn);
}
