//! Passive grabs on the X11 root window. A dedicated connection owns only the
//! configured combinations and releases them all when the service stops.

use std::collections::HashMap;
use std::os::fd::AsFd;
use std::sync::Arc;

use iris_config::{CapabilityState, Hotkey, HotkeyAction, HotkeySettings};
use iris_platform::AppEvent;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    ConnectionExt as _, GrabMode, Keycode, Keysym, Mapping, ModMask, Window,
};
use x11rb::rust_connection::RustConnection;
use xkeysym::key;

type Bindings = HashMap<(Keycode, u16), HotkeyAction>;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn keysym(name: &str) -> Option<Keysym> {
    match name.as_bytes() {
        [ch] if ch.is_ascii_alphanumeric() => Some(ch.to_ascii_lowercase().into()),
        _ => name
            .strip_prefix('F')?
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=12).contains(n))
            .map(|n| key::F1 + n - 1),
    }
}

struct Keyboard {
    first: Keycode,
    columns: usize,
    symbols: Vec<Keysym>,
    modifiers: Vec<Keycode>,
}

impl Keyboard {
    fn read(conn: &RustConnection) -> Result<Self> {
        let first = conn.setup().min_keycode;
        let count = conn.setup().max_keycode - first + 1;
        let mapping = conn.get_keyboard_mapping(first, count)?.reply()?;
        let modifiers = conn.get_modifier_mapping()?.reply()?;
        if mapping.keysyms_per_keycode == 0 || modifiers.keycodes.is_empty() {
            return Err("empty X11 keyboard map".into());
        }
        Ok(Self {
            first,
            columns: mapping.keysyms_per_keycode.into(),
            symbols: mapping.keysyms,
            modifiers: modifiers.keycodes,
        })
    }

    fn code(&self, sym: Keysym) -> Option<Keycode> {
        let mut rows = self.symbols.chunks_exact(self.columns);
        let index = rows
            .clone()
            .position(|row| row[0] == sym)
            .or_else(|| rows.position(|row| row.contains(&sym)))?;
        self.first.checked_add(index.try_into().ok()?)
    }

    fn symbols_for(&self, code: Keycode) -> Option<&[Keysym]> {
        let index = usize::from(code.checked_sub(self.first)?);
        let start = index.checked_mul(self.columns)?;
        self.symbols.get(start..start + self.columns)
    }

    fn mask(&self, sym: Keysym) -> Option<u16> {
        let stride = self.modifiers.len() / 8;
        self.modifiers
            .chunks_exact(stride)
            .position(|row| {
                row.iter()
                    .filter(|&&code| code != 0)
                    .any(|&code| self.symbols_for(code).is_some_and(|s| s.contains(&sym)))
            })
            .map(|index| 1u16 << index)
    }

    fn combinations(&self, binding: &Hotkey) -> Option<(Keycode, Vec<u16>)> {
        let code = self.code(keysym(&binding.key)?)?;
        let m = binding.modifiers;
        let mut base = 0;
        if m.control {
            base |= u16::from(ModMask::CONTROL);
        }
        if m.shift {
            base |= u16::from(ModMask::SHIFT);
        }
        if m.alt {
            base |= self.mask(key::Alt_L).or_else(|| self.mask(key::Alt_R))?;
        }
        if m.command {
            base |= self
                .mask(key::Super_L)
                .or_else(|| self.mask(key::Super_R))?;
        }
        let mut variants = vec![base];
        for lock in [key::Caps_Lock, key::Num_Lock, key::Scroll_Lock] {
            if let Some(mask) = self.mask(lock)
                && !variants.contains(&(base | mask))
            {
                for index in 0..variants.len() {
                    variants.push(variants[index] | mask);
                }
            }
        }
        Some((code, variants))
    }
}

fn grab(
    conn: &RustConnection,
    root: Window,
    keyboard: &Keyboard,
    binding: &Hotkey,
    action: HotkeyAction,
    active: &mut Bindings,
) -> Result<()> {
    let (code, masks) = keyboard
        .combinations(binding)
        .ok_or("key absent from X11 map")?;
    if masks.iter().any(|&mask| active.contains_key(&(code, mask))) {
        return Err("duplicate X11 shortcut".into());
    }
    for (index, &mask) in masks.iter().enumerate() {
        let grab = conn.grab_key(
            false,
            root,
            mask.into(),
            code,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )?;
        if let Err(err) = grab.check() {
            // Another client may own just one lock variant. Roll back this
            // action while leaving all previously registered actions intact.
            for &earlier in &masks[..index] {
                conn.ungrab_key(code, root, earlier.into())?;
            }
            conn.flush()?;
            return Err(err.into());
        }
    }
    for mask in masks {
        active.insert((code, mask), action);
    }
    Ok(())
}

fn register(conn: &RustConnection, root: Window, settings: &HotkeySettings) -> Result<Bindings> {
    let keyboard = Keyboard::read(conn)?;
    let mut active = Bindings::new();
    let mut bound = Vec::new();
    let mut failed = Vec::new();
    for (action, binding) in settings.entries() {
        if !binding.is_bound() {
            continue;
        }
        match grab(conn, root, &keyboard, binding, action, &mut active) {
            Ok(()) => bound.push(binding.label()),
            Err(error) => {
                log::warn!("X11 GrabKey {}: {error}", binding.label());
                failed.push(binding.label());
            }
        }
    }
    let state = if bound.is_empty() {
        CapabilityState::Unavailable
    } else if failed.is_empty() {
        CapabilityState::Active
    } else {
        CapabilityState::Fallback
    };
    let count = bound.len() + failed.len();
    let mut detail = format!("X11 GrabKey {}/{}", bound.len(), count);
    if !bound.is_empty() {
        detail.push_str(" · ");
        detail.push_str(&bound.join(", "));
    }
    if !failed.is_empty() {
        detail.push_str(&format!(
            " · {} {}",
            iris_i18n::t("Unavailable"),
            failed.join(", ")
        ));
    }
    crate::service::shortcut_status(state, detail);
    Ok(active)
}

fn bindings_unchanged(keyboard: &Keyboard, settings: &HotkeySettings, active: &Bindings) -> bool {
    for (action, binding) in settings.entries() {
        if !binding.is_bound() {
            continue;
        }
        let actual: Vec<(Keycode, u16)> = active
            .iter()
            .filter_map(|(&key, &bound)| (bound == action).then_some(key))
            .collect();
        if actual.is_empty() {
            continue;
        }
        let Some((code, masks)) = keyboard.combinations(binding) else {
            return false;
        };
        if actual.len() != masks.len() || masks.iter().any(|&mask| !actual.contains(&(code, mask)))
        {
            return false;
        }
    }
    true
}

fn listen(
    callback: &dyn Fn(AppEvent),
    settings: &HotkeySettings,
    stop: async_channel::Receiver<()>,
) -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let socket = async_io::Async::new(conn.stream().as_fd().try_clone_to_owned()?)?;
    let mut active = register(&conn, root, settings)?;
    let mut released = None;
    loop {
        while let Some(event) = conn.poll_for_event()? {
            match event {
                Event::KeyPress(event) => {
                    // Core X11 auto-repeat emits a release/press pair with one timestamp.
                    if released.take() == Some((event.detail, event.time)) {
                        continue;
                    }
                    let mask = u16::from(event.state) & 0xff;
                    if let Some(action) = active.get(&(event.detail, mask)) {
                        callback(match action {
                            HotkeyAction::Screenshot => AppEvent::Screenshot,
                            HotkeyAction::PinClipboard => AppEvent::PinClipboard,
                            HotkeyAction::RestorePin => AppEvent::RestorePin,
                        });
                    }
                }
                Event::KeyRelease(event) => released = Some((event.detail, event.time)),
                Event::MappingNotify(event) if event.request != Mapping::POINTER => {
                    let keyboard = Keyboard::read(&conn)?;
                    if !bindings_unchanged(&keyboard, settings, &active) {
                        for &(code, mask) in active.keys() {
                            conn.ungrab_key(code, root, mask.into())?;
                        }
                        active = register(&conn, root, settings)?;
                    }
                }
                _ => {}
            }
        }
        let ready = futures_lite::future::block_on(futures_lite::future::or(
            async {
                let _ = stop.recv().await;
                Ok(false)
            },
            async { socket.readable().await.map(|()| true) },
        ))?;
        if !ready {
            // Closing the private connection cancels passive and active grabs.
            return Ok(());
        }
    }
}

pub(crate) fn run(
    callback: Arc<dyn Fn(AppEvent) + Send + Sync>,
    hotkeys: HotkeySettings,
    stop: async_channel::Receiver<()>,
) {
    if let Err(error) = listen(callback.as_ref(), &hotkeys, stop) {
        crate::service::shortcut_status(
            CapabilityState::Unavailable,
            format!("X11 GrabKey: {error}"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_keys_match_config_domain() {
        assert_eq!(keysym("A"), Some(key::a));
        assert_eq!(keysym("F1"), Some(key::F1));
        assert_eq!(keysym("F12"), Some(key::F12));
        assert_eq!(keysym("F13"), None);
        assert_eq!(keysym(""), None);
    }

    #[test]
    fn custom_modifier_map_and_shifted_digits_include_lock_combinations() {
        let keyboard = Keyboard {
            first: 8,
            columns: 2,
            symbols: vec![
                key::ampersand,
                key::_1,
                key::Caps_Lock,
                0,
                key::Alt_L,
                0,
                key::Num_Lock,
                0,
                key::Scroll_Lock,
                0,
                key::Super_L,
                0,
            ],
            modifiers: vec![0, 9, 0, 11, 10, 12, 13, 0],
        };
        let hotkey = iris_config::parse_binding("Alt+Shift+1").unwrap();
        let (code, mut masks) = keyboard.combinations(&hotkey).unwrap();
        assert_eq!(code, 8);
        masks.sort_unstable();
        assert_eq!(masks, vec![17, 19, 25, 27, 49, 51, 57, 59]);
        assert_eq!(keyboard.code(key::F12), None);
    }
}
