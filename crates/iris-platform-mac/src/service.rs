//! Resident macOS service: status bar item, menu, global hotkeys, single
//! instance signalling.

use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use iris_config::{Hotkey, HotkeyAction, HotkeySettings};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusBarButton,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSError, NSObject, NSObjectProtocol, NSString};

const TRAY_TEMPLATE_PNG: &[u8] = include_bytes!("../assets/tray-template@2x.png");

/// Stable accessibility identity for the status item. Menu bar utilities key
/// their layout on the button's AX identifier; without it they fall back to
/// the icon description or a generic title, which changes with the image
/// source.
const TRAY_AX_IDENTIFIER: &str = "com.ryans233.irispick.statusItem";
const TRAY_AX_LABEL: &str = "IrisPick";

/// Tray callback shared with the hotkey and instance-listener threads.
type Callback = Arc<dyn Fn(AppEvent) + Send + Sync + 'static>;

pub use iris_platform::AppEvent;

/// Map a logical core hotkey to a global-hotkey `Code`.
fn hotkey_code(hotkey: &Hotkey) -> Option<Code> {
    let key = hotkey.key.as_str();
    if key.len() == 1 {
        let ch = key.as_bytes()[0];
        if ch.is_ascii_digit() {
            return Some(match ch {
                b'0' => Code::Digit0,
                b'1' => Code::Digit1,
                b'2' => Code::Digit2,
                b'3' => Code::Digit3,
                b'4' => Code::Digit4,
                b'5' => Code::Digit5,
                b'6' => Code::Digit6,
                b'7' => Code::Digit7,
                b'8' => Code::Digit8,
                _ => Code::Digit9,
            });
        }
        if ch.is_ascii_alphabetic() {
            return Some(match ch {
                b'A' => Code::KeyA,
                b'B' => Code::KeyB,
                b'C' => Code::KeyC,
                b'D' => Code::KeyD,
                b'E' => Code::KeyE,
                b'F' => Code::KeyF,
                b'G' => Code::KeyG,
                b'H' => Code::KeyH,
                b'I' => Code::KeyI,
                b'J' => Code::KeyJ,
                b'K' => Code::KeyK,
                b'L' => Code::KeyL,
                b'M' => Code::KeyM,
                b'N' => Code::KeyN,
                b'O' => Code::KeyO,
                b'P' => Code::KeyP,
                b'Q' => Code::KeyQ,
                b'R' => Code::KeyR,
                b'S' => Code::KeyS,
                b'T' => Code::KeyT,
                b'U' => Code::KeyU,
                b'V' => Code::KeyV,
                b'W' => Code::KeyW,
                b'X' => Code::KeyX,
                b'Y' => Code::KeyY,
                _ => Code::KeyZ,
            });
        }
    }
    match key {
        "F1" => Some(Code::F1),
        "F2" => Some(Code::F2),
        _ => None,
    }
}

fn hotkey_modifiers(hotkey: &Hotkey) -> Option<Modifiers> {
    let mut mods = Modifiers::empty();
    if hotkey.modifiers.control {
        mods |= Modifiers::CONTROL;
    }
    if hotkey.modifiers.alt {
        mods |= Modifiers::ALT;
    }
    if hotkey.modifiers.shift {
        mods |= Modifiers::SHIFT;
    }
    if hotkey.modifiers.command {
        mods |= Modifiers::META;
    }
    (!mods.is_empty()).then_some(mods)
}

struct MenuTargetIvars {
    callback: Callback,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = MenuTargetIvars]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(screenshot:))]
        fn screenshot(&self, _sender: Option<&AnyObject>) {
            (self.ivars().callback)(AppEvent::Screenshot);
        }

        #[unsafe(method(pinClipboard:))]
        fn pin_clipboard(&self, _sender: Option<&AnyObject>) {
            (self.ivars().callback)(AppEvent::TrayPinClipboard);
        }

        #[unsafe(method(restorePin:))]
        fn restore_pin(&self, _sender: Option<&AnyObject>) {
            (self.ivars().callback)(AppEvent::TrayRestorePin);
        }

        #[unsafe(method(togglePins:))]
        fn toggle_pins(&self, _sender: Option<&AnyObject>) {
            (self.ivars().callback)(AppEvent::TogglePins);
        }

        #[unsafe(method(about:))]
        fn about(&self, _sender: Option<&AnyObject>) {
            (self.ivars().callback)(AppEvent::About);
        }

        #[unsafe(method(settings:))]
        fn settings(&self, _sender: Option<&AnyObject>) {
            (self.ivars().callback)(AppEvent::Settings);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            (self.ivars().callback)(AppEvent::Quit);
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}
);

impl MenuTarget {
    fn new(callback: Callback) -> Retained<Self> {
        let this = Self::alloc().set_ivars(MenuTargetIvars { callback });
        unsafe { msg_send![super(this), init] }
    }
}

fn localized_menu(mtm: MainThreadMarker, target: &Retained<MenuTarget>) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    add_item(&menu, target, iris_i18n::t("Screenshot"), "screenshot:");
    add_item(
        &menu,
        target,
        iris_i18n::t("Pin Clipboard"),
        "pinClipboard:",
    );
    add_item(
        &menu,
        target,
        iris_i18n::t("Restore Last Pin"),
        "restorePin:",
    );
    add_item(
        &menu,
        target,
        iris_i18n::t("Hide/Show All Pins"),
        "togglePins:",
    );
    add_item(&menu, target, iris_i18n::t("About"), "about:");
    add_item(&menu, target, iris_i18n::t("Settings…"), "settings:");
    add_item(&menu, target, iris_i18n::t("Quit"), "quit:");
    menu
}

pub struct PlatformService {
    status_item: Retained<NSStatusItem>,
    menu: RefCell<Retained<NSMenu>>,
    _target: Retained<MenuTarget>,
    _hotkey_manager: GlobalHotKeyManager,

    _hotkey_thread: JoinHandle<()>,
    _listener: Option<JoinHandle<()>>,
}

impl PlatformService {
    /// Must be called on the main thread, after [`acquire_single_instance`].
    pub fn start(
        on_event: impl Fn(AppEvent) + Send + Sync + 'static,
        hotkeys: HotkeySettings,
    ) -> Result<Self, String> {
        let callback: Callback = Arc::new(on_event);
        let mtm = MainThreadMarker::new().ok_or_else(|| {
            iris_i18n::t("PlatformService::start must run on the main thread").to_string()
        })?;

        let target = MenuTarget::new(callback.clone());
        let menu = localized_menu(mtm, &target);

        let status = NSStatusBar::systemStatusBar();
        let status_item = status.statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = status_item.button(mtm) {
            set_button_identity(&button);
            set_button_image(&button);
            log::info!("status item button ready");
        } else {
            log::warn!("NSStatusItem has no button");
        }
        status_item.setMenu(Some(&menu));
        status_item.setVisible(true);
        log::info!("status item visible={}", status_item.isVisible());

        let manager =
            GlobalHotKeyManager::new().map_err(|e| format!("GlobalHotKeyManager: {e}"))?;
        let mut registrations = Vec::new();
        for (action, binding) in hotkeys.entries() {
            let Some(code) = hotkey_code(binding) else {
                log::warn!("hotkey {} has no macOS key code", binding.label());
                continue;
            };
            let Some(mods) = hotkey_modifiers(binding) else {
                log::warn!("hotkey {} needs at least one modifier", binding.label());
                continue;
            };
            let hotkey = HotKey::new(Some(mods), code);
            match manager.register(hotkey) {
                Ok(()) => {
                    log::info!("global hotkey: {}", binding.label());
                    registrations.push((hotkey, action));
                }
                Err(err) => log::warn!("global hotkey {} unavailable: {err}", binding.label()),
            }
        }

        let hotkey_thread = spawn_hotkey_listener(registrations, callback.clone());
        let listener = spawn_instance_listener(callback);

        Ok(Self {
            status_item,
            menu: RefCell::new(menu),
            _target: target,
            _hotkey_manager: manager,
            _hotkey_thread: hotkey_thread,
            _listener: listener,
        })
    }
}

impl iris_platform::AppService for PlatformService {
    fn native_handle(&self) -> isize {
        0
    }

    fn refresh_language(&self) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let menu = localized_menu(mtm, &self._target);
        self.status_item.setMenu(Some(&menu));
        *self.menu.borrow_mut() = menu;
        if let Some(button) = self.status_item.button(mtm) {
            button.setToolTip(Some(&NSString::from_str(iris_i18n::t(
                "IrisPick · Screenshot",
            ))));
        }
    }

    fn notify(&self, title: &str, body: &str) {
        use block2::RcBlock;
        use objc2_user_notifications::{
            UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationContent,
            UNNotificationRequest, UNUserNotificationCenter,
        };

        let title = title.to_string();
        let body = body.to_string();
        dispatch2::run_on_main(move |_| {
            let center = UNUserNotificationCenter::currentNotificationCenter();
            let deliver_center = center.clone();
            let handler = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
                if !granted.as_bool() {
                    log::warn!("notification permission not granted");
                    return;
                }
                let content = UNMutableNotificationContent::new();
                content.setTitle(&NSString::from_str(&title));
                content.setBody(&NSString::from_str(&body));
                let content: Retained<UNNotificationContent> = content.into_super();
                let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                    &NSString::from_str("irispick-update"),
                    &content,
                    None,
                );
                deliver_center.addNotificationRequest_withCompletionHandler(&request, None);
            });
            center.requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert,
                &handler,
            );
        });
    }
}

impl Drop for PlatformService {
    fn drop(&mut self) {
        if MainThreadMarker::new().is_some() {
            NSStatusBar::systemStatusBar().removeStatusItem(&self.status_item);
        }
    }
}

fn add_item(menu: &NSMenu, target: &Retained<MenuTarget>, title: &str, selector: &str) {
    let action = match selector {
        "screenshot:" => sel!(screenshot:),
        "pinClipboard:" => sel!(pinClipboard:),
        "restorePin:" => sel!(restorePin:),
        "togglePins:" => sel!(togglePins:),
        "about:" => sel!(about:),
        "settings:" => sel!(settings:),
        "quit:" => sel!(quit:),
        _ => return,
    };
    let item: Retained<NSMenuItem> = unsafe {
        menu.addItemWithTitle_action_keyEquivalent(
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(""),
        )
    };
    let target_obj = unsafe { &*(Retained::as_ptr(target) as *const AnyObject) };
    unsafe { item.setTarget(Some(target_obj)) };
}

fn set_button_identity(button: &NSStatusBarButton) {
    let identifier = NSString::from_str(TRAY_AX_IDENTIFIER);
    let label = NSString::from_str(TRAY_AX_LABEL);
    button.setAccessibilityIdentifier(Some(&identifier));
    button.setAccessibilityLabel(Some(&label));
}

fn set_button_image(button: &NSStatusBarButton) {
    let data = unsafe {
        NSData::dataWithBytes_length(
            TRAY_TEMPLATE_PNG.as_ptr().cast(),
            TRAY_TEMPLATE_PNG.len() as _,
        )
    };
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        image.setTemplate(true);
        image.setSize(objc2_foundation::NSSize::new(18.0, 18.0));
        button.setImage(Some(&image));
        log::info!("status item image: custom template");
    } else if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("camera.viewfinder"),
        Some(&NSString::from_str("IrisPick")),
    ) {
        image.setTemplate(true);
        image.setSize(objc2_foundation::NSSize::new(18.0, 18.0));
        button.setImage(Some(&image));
        log::warn!("status item template unavailable; using system symbol");
    } else {
        // Never leave a zero-width status item if the image is unavailable.
        button.setTitle(&NSString::from_str("◎"));
        log::warn!("status item image unavailable; using text fallback");
    }
    button.setToolTip(Some(&NSString::from_str(iris_i18n::t(
        "IrisPick · Screenshot",
    ))));
}

fn spawn_hotkey_listener(
    registrations: Vec<(HotKey, HotkeyAction)>,
    callback: Callback,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("iris-hotkey".into())
        .spawn(move || {
            let receiver = GlobalHotKeyEvent::receiver();
            while let Ok(event) = receiver.recv() {
                if event.state != HotKeyState::Pressed {
                    continue;
                }
                if let Some((_, action)) = registrations
                    .iter()
                    .find(|(hotkey, _)| hotkey.id() == event.id)
                {
                    let app_event = match action {
                        HotkeyAction::Screenshot => AppEvent::Screenshot,
                        HotkeyAction::PinClipboard => AppEvent::PinClipboard,
                        HotkeyAction::RestorePin => AppEvent::RestorePin,
                    };
                    callback(app_event);
                }
            }
        })
        .expect("spawn hotkey thread")
}

fn spawn_instance_listener(callback: Callback) -> Option<JoinHandle<()>> {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).ok()?;
    std::thread::Builder::new()
        .name("iris-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 64];
                if stream.read(&mut buf).is_ok() {
                    let text = String::from_utf8_lossy(&buf);
                    if text.contains("screenshot") {
                        callback(AppEvent::Screenshot);
                    } else if text.contains("about") {
                        callback(AppEvent::About);
                    } else if text.contains("quit") {
                        callback(AppEvent::Quit);
                    }
                }
            }
        })
        .ok()
}

fn socket_path() -> PathBuf {
    std::env::temp_dir().join(format!("irispick-{}.sock", unsafe { libc::getuid() }))
}

fn lock_path() -> Option<PathBuf> {
    let dir = std::env::var_os("IRISPICK_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join("Library/Application Support/IrisPick"))
        })?;
    Some(dir.join("instance.lock"))
}

static INSTANCE_LOCK: OnceLock<File> = OnceLock::new();

/// Returns true when this process is the resident instance.
pub fn acquire_single_instance() -> bool {
    let Some(path) = lock_path() else {
        return true;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(file) = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
    else {
        return true;
    };
    let ok = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if ok {
        let _ = INSTANCE_LOCK.set(file);
    }
    ok
}

/// Ask the resident instance for a screenshot. Retries while the resident
/// instance is still creating its listener socket.
pub fn signal_existing_instance() -> bool {
    let path = socket_path();
    for _ in 0..30 {
        if let Ok(mut stream) = UnixStream::connect(&path)
            && stream.write_all(b"screenshot\n").is_ok()
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    log::warn!("could not reach the resident IrisPick instance");
    false
}

/// Terminate the app on request; kept for symmetry with the Windows tray.
pub fn quit() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).terminate(None);
    }
}
