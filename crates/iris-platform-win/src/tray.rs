//! Resident platform service: tray icon, popup menu and global hotkeys.
//!
//! Runs a dedicated message-loop thread owning a hidden `WS_POPUP` window.
//! Events are forwarded to the caller's `Fn` (typically an `EventLoopProxy`).

use std::sync::Mutex;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallNextHookEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetSystemMetrics,
    HHOOK, HICON, IDI_APPLICATION, IMAGE_ICON, KBDLLHOOKSTRUCT, LR_DEFAULTCOLOR, LR_SHARED,
    LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, SetWindowsHookExW,
    TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_COMMAND, WM_HOTKEY, WM_KEYDOWN, WM_SYSKEYDOWN, WNDCLASSW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use iris_config::{Hotkey, HotkeyAction, HotkeySettings};

const WM_APP_TRAY: u32 = 0x8000 + 10;
const WM_APP_LANG: u32 = 0x8000 + 11;
const WM_MOUSE_LBUTTONUP: u32 = 0x0202;
const WM_MOUSE_RBUTTONUP: u32 = 0x0205;

const HOTKEY_ID: i32 = 1;
const HOTKEY_ID_PIN: i32 = 2;
const HOTKEY_ID_RESTORE: i32 = 3;
const CMD_SCREENSHOT: usize = 1;
const CMD_ABOUT: usize = 2;
const CMD_QUIT: usize = 3;
const CMD_PIN_CLIPBOARD: usize = 4;
const CMD_RESTORE_PIN: usize = 5;
const CMD_TOGGLE_PINS: usize = 6;
const CMD_SETTINGS: usize = 7;
const APP_ICON_RESOURCE: u16 = 1;
const TRAY_ICON_RESOURCE: u16 = 2;

pub use iris_platform::AppEvent;

type Callback = Box<dyn Fn(AppEvent) + Send + Sync>;

/// Resolved hotkey bindings for this process, shared with the tray thread.
static HOTKEYS: Mutex<Option<HotkeySettings>> = Mutex::new(None);

static CALLBACK: Mutex<Option<Callback>> = Mutex::new(None);
/// Guards against double triggers when both RegisterHotKey and the low-level
/// hook see the same key press. Each hotkey has its own timestamp so one key
/// cannot suppress the others.
static LAST_TRIGGER: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_PIN_TRIGGER: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_RESTORE_TRIGGER: Mutex<Option<Instant>> = Mutex::new(None);
static HOOK: Mutex<isize> = Mutex::new(0);

pub struct PlatformService {
    hwnd: std::sync::Arc<Mutex<isize>>,
    join: Option<JoinHandle<()>>,
    _wake: mpsc::Sender<()>,
}

impl PlatformService {
    pub fn start(
        on_event: impl Fn(AppEvent) + Send + Sync + 'static,
        hotkeys: HotkeySettings,
    ) -> Result<Self, String> {
        *CALLBACK.lock().map_err(|_| "callback poisoned")? = Some(Box::new(on_event));
        *HOTKEYS.lock().map_err(|_| "hotkey settings poisoned")? = Some(hotkeys);

        let hwnd = std::sync::Arc::new(Mutex::new(0isize));
        let shared = hwnd.clone();
        let (wake, wait) = mpsc::channel::<()>();
        let join = std::thread::Builder::new()
            .name("iris-platform".into())
            .spawn(move || {
                let _keep = wait;
                run(shared);
            })
            .map_err(|e| format!("spawn platform thread: {e}"))?;

        Ok(Self {
            hwnd,
            join: Some(join),
            _wake: wake,
        })
    }

    fn hotkey_label(action: HotkeyAction) -> String {
        let settings = HOTKEYS.lock().ok().and_then(|guard| guard.clone());
        settings
            .map(|settings| match action {
                HotkeyAction::Screenshot => settings.screenshot.label(),
                HotkeyAction::PinClipboard => settings.pin_clipboard.label(),
                HotkeyAction::RestorePin => settings.restore_pin.label(),
            })
            .unwrap_or_default()
    }
}

impl iris_platform::AppService for PlatformService {
    fn native_handle(&self) -> isize {
        *self.hwnd.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn refresh_language(&self) {
        let hwnd = *self.hwnd.lock().unwrap_or_else(|e| e.into_inner());
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut core::ffi::c_void)),
                    WM_APP_LANG,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn notify(&self, title: &str, body: &str) {
        let hwnd = *self.hwnd.lock().unwrap_or_else(|e| e.into_inner());
        if hwnd == 0 {
            return;
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(hwnd as *mut core::ffi::c_void),
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        copy_wide(&mut nid.szInfoTitle, title);
        copy_wide(&mut nid.szInfo, body);
        if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) }.as_bool() {
            log::warn!("Shell_NotifyIconW(NIM_MODIFY, NIF_INFO) failed");
        }
    }
}

impl Drop for PlatformService {
    fn drop(&mut self) {
        let hwnd = *self.hwnd.lock().unwrap_or_else(|e| e.into_inner());
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut core::ffi::c_void)),
                    0x0010, // WM_CLOSE
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        if let Ok(mut slot) = CALLBACK.lock() {
            *slot = None;
        }
        if let Ok(mut slot) = HOTKEYS.lock() {
            *slot = None;
        }
    }
}

/// Map a logical core hotkey to a Win32 virtual key.
fn vk_code(hotkey: &Hotkey) -> Option<VIRTUAL_KEY> {
    let key = hotkey.key.as_str();
    if let Some(rest) = key.strip_prefix('F')
        && let Ok(n) = rest.parse::<u16>()
        && (1..=24).contains(&n)
    {
        return Some(VIRTUAL_KEY(0x6F + n));
    }
    if key.len() == 1 {
        let byte = key.as_bytes()[0];
        if byte.is_ascii_digit() || byte.is_ascii_alphabetic() {
            return Some(VIRTUAL_KEY(byte as u16));
        }
    }
    None
}

fn hotkey_mods(hotkey: &Hotkey) -> HOT_KEY_MODIFIERS {
    let mut mods = HOT_KEY_MODIFIERS(0);
    if hotkey.modifiers.control {
        mods |= MOD_CONTROL;
    }
    if hotkey.modifiers.alt {
        mods |= MOD_ALT;
    }
    if hotkey.modifiers.shift {
        mods |= MOD_SHIFT;
    }
    if hotkey.modifiers.command {
        mods |= MOD_WIN;
    }
    mods
}

fn modifiers_held(hotkey: &Hotkey) -> bool {
    let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 } & 0x8000 != 0;
    let alt = unsafe { GetAsyncKeyState(VK_MENU.0 as i32) as u16 } & 0x8000 != 0;
    let shift = unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 } & 0x8000 != 0;
    ctrl == hotkey.modifiers.control
        && alt == hotkey.modifiers.alt
        && shift == hotkey.modifiers.shift
        // The Win key is not observable via GetAsyncKeyState; RegisterHotKey
        // still handles those bindings.
        && !hotkey.modifiers.command
}

fn emit(event: AppEvent) {
    log::debug!("tray: emit {event:?}");
    if let Ok(slot) = CALLBACK.lock()
        && let Some(callback) = slot.as_ref()
    {
        callback(event);
    }
}

/// Hotkey path with de-duplication (RegisterHotKey and the hook may both fire).
fn emit_hotkey(event: AppEvent, last: &Mutex<Option<Instant>>) {
    let now = Instant::now();
    if let Ok(mut timestamp) = last.lock() {
        if timestamp
            .is_some_and(|previous| now.duration_since(previous) < Duration::from_millis(250))
        {
            return;
        }
        *timestamp = Some(now);
    }
    emit(event);
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let message = wparam.0 as u32;
        if message == WM_KEYDOWN || message == WM_SYSKEYDOWN {
            let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let settings = HOTKEYS.lock().ok().and_then(|guard| guard.clone());
            if let Some(settings) = settings {
                for (action, binding, last) in [
                    (
                        HotkeyAction::Screenshot,
                        &settings.screenshot,
                        &LAST_TRIGGER,
                    ),
                    (
                        HotkeyAction::PinClipboard,
                        &settings.pin_clipboard,
                        &LAST_PIN_TRIGGER,
                    ),
                    (
                        HotkeyAction::RestorePin,
                        &settings.restore_pin,
                        &LAST_RESTORE_TRIGGER,
                    ),
                ] {
                    if vk_code(binding).is_some_and(|vk| vk.0 as u32 == info.vkCode)
                        && modifiers_held(binding)
                    {
                        log::debug!("tray: {} via low-level hook", binding.label());
                        let event = match action {
                            HotkeyAction::Screenshot => AppEvent::Screenshot,
                            HotkeyAction::PinClipboard => AppEvent::PinClipboard,
                            HotkeyAction::RestorePin => AppEvent::RestorePin,
                        };
                        emit_hotkey(event, last);
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn run(hwnd_slot: std::sync::Arc<Mutex<isize>>) {
    unsafe {
        let instance: HINSTANCE = match GetModuleHandleW(None) {
            Ok(module) => HINSTANCE(module.0),
            Err(_) => HINSTANCE::default(),
        };

        let class_name = to_wide("IrisPick.Platform");

        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(wndproc),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            log::error!("RegisterClassW failed");
            return;
        }

        let hwnd = match CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            w!("IrisPick"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(e) => {
                log::error!("CreateWindowExW failed: {e}");
                return;
            }
        };
        *hwnd_slot.lock().unwrap_or_else(|e| e.into_inner()) = hwnd.0 as isize;

        let hotkeys = HOTKEYS
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_else(HotkeySettings::for_current_platform);
        let mut registered = [false; 3];
        for (index, (action, binding)) in hotkeys.entries().into_iter().enumerate() {
            let Some(vk) = vk_code(binding) else {
                log::warn!("hotkey {} has no Win32 key code", binding.label());
                continue;
            };
            let id = match action {
                HotkeyAction::Screenshot => HOTKEY_ID,
                HotkeyAction::PinClipboard => HOTKEY_ID_PIN,
                HotkeyAction::RestorePin => HOTKEY_ID_RESTORE,
            };
            registered[index] =
                RegisterHotKey(Some(hwnd), id, hotkey_mods(binding), vk.0 as u32).is_ok();
            if registered[index] {
                log::info!("hotkey: {}", binding.label());
            } else {
                log::warn!(
                    "RegisterHotKey({}) failed; relying on the low-level hook",
                    binding.label()
                );
            }
        }
        // The hook also fires for synthetic input and survives apps that grab
        // a hotkey later; de-duplicated with RegisterHotKey above.
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), None, 0) {
            Ok(hook) => {
                *HOOK.lock().unwrap_or_else(|e| e.into_inner()) = hook.0 as isize;
                log::info!("hotkeys: registered={registered:?}, low-level hook installed");
            }
            Err(e) => log::warn!("SetWindowsHookExW(WH_KEYBOARD_LL) failed: {e}"),
        }

        let icon = load_tray_icon(instance);
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        let tip = to_wide(iris_i18n::t("IrisPick — Screenshot"));
        let len = tip.len().min(nid.szTip.len());
        nid.szTip[..len - 1].copy_from_slice(&tip[..len - 1]);
        if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
            log::warn!("Shell_NotifyIconW(NIM_ADD) failed");
        }

        let mut msg = MSG::default();
        loop {
            let result = GetMessageW(&mut msg, None, 0, 0).0;
            if result == 0 || result == -1 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_PIN);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID_RESTORE);
        if let Ok(mut hook) = HOOK.lock()
            && *hook != 0
        {
            let _ = UnhookWindowsHookEx(HHOOK(*hook as *mut core::ffi::c_void));
            *hook = 0;
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            log::debug!("tray: WM_HOTKEY id={}", wparam.0);
            match wparam.0 as i32 {
                HOTKEY_ID => emit_hotkey(AppEvent::Screenshot, &LAST_TRIGGER),
                HOTKEY_ID_PIN => emit_hotkey(AppEvent::PinClipboard, &LAST_PIN_TRIGGER),
                HOTKEY_ID_RESTORE => emit_hotkey(AppEvent::RestorePin, &LAST_RESTORE_TRIGGER),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let mouse = lparam.0 as u32 & 0xFFFF;
            if mouse == WM_MOUSE_LBUTTONUP {
                emit(AppEvent::Screenshot);
            } else if mouse == WM_MOUSE_RBUTTONUP {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_APP_LANG => {
            update_tray_tip(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                CMD_SCREENSHOT => emit(AppEvent::Screenshot),
                CMD_PIN_CLIPBOARD => emit(AppEvent::TrayPinClipboard),
                CMD_RESTORE_PIN => emit(AppEvent::TrayRestorePin),
                CMD_TOGGLE_PINS => emit(AppEvent::TogglePins),
                CMD_ABOUT => emit(AppEvent::About),
                CMD_SETTINGS => emit(AppEvent::Settings),
                CMD_QUIT => {
                    emit(AppEvent::Quit);
                    unsafe { PostQuitMessage(0) };
                }
                _ => {}
            }
            LRESULT(0)
        }
        0x0010 => {
            // WM_CLOSE
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        0x0002 => {
            // WM_DESTROY
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn show_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let add = |id: usize, text: &str| {
            let wide = to_wide(text);
            let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(wide.as_ptr()));
        };
        add(CMD_SCREENSHOT, iris_i18n::t("Screenshot"));
        let pin_label = iris_i18n::tf(
            "Pin Clipboard ({shortcut})",
            &[(
                "shortcut",
                &PlatformService::hotkey_label(HotkeyAction::PinClipboard),
            )],
        );
        add(CMD_PIN_CLIPBOARD, &pin_label);
        let restore_label = iris_i18n::tf(
            "Restore Last Pin ({shortcut})",
            &[(
                "shortcut",
                &PlatformService::hotkey_label(HotkeyAction::RestorePin),
            )],
        );
        add(CMD_RESTORE_PIN, &restore_label);
        add(CMD_TOGGLE_PINS, iris_i18n::t("Hide/Show All Pins"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add(CMD_ABOUT, iris_i18n::t("About"));
        add(CMD_SETTINGS, iris_i18n::t("Settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add(CMD_QUIT, iris_i18n::t("Quit"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), 0, WPARAM(0), LPARAM(0)); // WM_NULL
    }
}

/// Prefer the dedicated tray .ico embedded by the app build script, falling
/// back to the application icon or the generic system icon.
fn load_tray_icon(instance: HINSTANCE) -> HICON {
    let cx = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let cy = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
    unsafe {
        if let Ok(handle) = LoadImageW(
            Some(instance),
            PCWSTR(TRAY_ICON_RESOURCE as usize as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR | LR_SHARED,
        ) {
            return HICON(handle.0);
        }
        LoadIconW(
            Some(instance),
            PCWSTR(APP_ICON_RESOURCE as usize as *const u16),
        )
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default()
    }
}

fn update_tray_tip(hwnd: HWND) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    let tip = to_wide(iris_i18n::t("IrisPick — Screenshot"));
    let len = tip.len().min(nid.szTip.len());
    nid.szTip[..len - 1].copy_from_slice(&tip[..len - 1]);
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copy a UTF-16 string into a fixed `NOTIFYICONDATAW` buffer, keeping a NUL
/// terminator and truncating on a code-unit boundary if it does not fit.
fn copy_wide(dst: &mut [u16], text: &str) {
    let Some(last) = dst.len().checked_sub(1) else {
        return;
    };
    let mut len = 0;
    for unit in text.encode_utf16().take(last) {
        dst[len] = unit;
        len += 1;
    }
    dst[len] = 0;
}

/// Create the single-instance mutex. Returns `false` for a secondary launch.
pub fn acquire_single_instance() -> bool {
    unsafe {
        let name = to_wide("Global\\IrisPick.SingleInstance");
        match CreateMutexW(None, true, PCWSTR(name.as_ptr())) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    false
                } else {
                    // HANDLE has no Drop; the mutex lives for the process.
                    let _held = handle;
                    true
                }
            }
            Err(e) => {
                log::warn!("CreateMutexW failed: {e}");
                true
            }
        }
    }
}

/// Ask the running instance for a screenshot (secondary launch behaviour).
pub fn signal_existing_instance() -> bool {
    unsafe {
        let class = to_wide("IrisPick.Platform");
        match FindWindowW(PCWSTR(class.as_ptr()), None) {
            Ok(hwnd) if !hwnd.0.is_null() => {
                PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(CMD_SCREENSHOT), LPARAM(0)).is_ok()
            }
            _ => false,
        }
    }
}
