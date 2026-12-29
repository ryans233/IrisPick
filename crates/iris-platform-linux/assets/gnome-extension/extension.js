// SPDX-License-Identifier: MIT
// IrisPick GNOME Shell helper: exposes the current window list over D-Bus
// for compositor-accurate window geometry and stacking order.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const BUS_NAME = 'io.github.irispick.IrisPick.GnomeWindowList';
const OBJECT_PATH = '/io/github/irispick/IrisPick/GnomeWindowList';
const INTERFACE_XML = `
<node>
  <interface name="io.github.irispick.IrisPick.GnomeWindowList">
    <method name="ListWindows">
      <arg type="s" direction="out" name="windows"/>
    </method>
    <method name="ShowMenu">
      <arg type="s" direction="in" name="items"/>
    </method>
    <method name="CloseMenu"/>
    <method name="CursorPosition">
      <arg type="s" direction="out" name="position"/>
    </method>
    <method name="ListPins">
      <arg type="s" direction="out" name="windows"/>
    </method>
    <method name="MovePin">
      <arg type="t" direction="in" name="id"/>
      <arg type="i" direction="in" name="x"/>
      <arg type="i" direction="in" name="y"/>
      <arg type="b" direction="out" name="moved"/>
    </method>
    <method name="SetPinTopmost">
      <arg type="t" direction="in" name="id"/>
      <arg type="b" direction="in" name="enabled"/>
      <arg type="b" direction="out" name="applied"/>
    </method>
    <signal name="MenuClosed">
      <arg type="s" direction="out" name="result"/>
    </signal>
  </interface>
</node>`;

function frameRect(window) {
    const rect = window.get_frame_rect();
    let client = rect;
    try {
        const content = window.get_client_content_rect();
        if (content && content.width > 0 && content.height > 0)
            client = content;
    } catch (_error) {
        // Some window types do not implement a client content rect.
    }
    return {
        x: rect.x,
        y: rect.y,
        w: rect.width,
        h: rect.height,
        cx: client.x,
        cy: client.y,
        cw: client.width,
        ch: client.height,
    };
}

function windowClass(window) {
    for (const getter of ['get_wm_class', 'get_gtk_application_id', 'get_sandboxed_app_id']) {
        try {
            if (typeof window[getter] === 'function') {
                const value = window[getter]();
                if (value)
                    return String(value);
            }
        } catch (_error) {
            // Older GNOME versions may not expose every optional getter.
        }
    }
    return '';
}

function pinWindows() {
    const result = [];
    for (const window of global.display.list_all_windows()) {
        if (!window)
            continue;
        const lower = String(windowClass(window)).toLowerCase();
        if (!lower.startsWith('io.github.irispick.irispick.pin'))
            continue;
        let id = 0;
        try {
            id = Number(window.get_stable_sequence() || 0);
        } catch (_error) {
            id = 0;
        }
        if (!id)
            continue;
        let pid = 0;
        try {
            pid = Number(window.get_pid() || 0);
        } catch (_error) {
            pid = 0;
        }
        result.push({id, pid, title: String(window.get_title() || '')});
    }
    return result;
}

function findPin(id) {
    const target = Number(id);
    for (const window of global.display.list_all_windows()) {
        if (!window)
            continue;
        let seq = 0;
        try {
            seq = Number(window.get_stable_sequence() || 0);
        } catch (_error) {
            seq = 0;
        }
        if (seq !== target)
            continue;
        const lower = String(windowClass(window)).toLowerCase();
        if (!lower.startsWith('io.github.irispick.irispick.pin'))
            return null;
        return window;
    }
    return null;
}

function movePin(id, x, y) {
    const window = findPin(id);
    if (!window)
        return false;
    window.move_frame(true, Math.round(Number(x)), Math.round(Number(y)));
    return true;
}

function setPinTopmost(id, enabled) {
    const window = findPin(id);
    if (!window || typeof window.is_above !== 'function')
        return false;
    try {
        if (enabled)
            window.make_above();
        else
            window.unmake_above();
        return window.is_above() === enabled;
    } catch (_error) {
        return false;
    }
}

function listWindows() {
    const display = global.display;
    const activeWorkspace = global.workspace_manager.get_active_workspace();
    let windows = display.list_all_windows();
    if (typeof display.sort_windows_by_stacking === 'function') {
        const sorted = display.sort_windows_by_stacking(windows);
        if (sorted && sorted.length !== undefined)
            windows = Array.from(sorted).reverse();
    }
    const result = [];
    for (let index = 0; index < windows.length; index++) {
        const window = windows[index];
        if (!window)
            continue;
        if (window.minimized)
            continue;
        if (typeof window.is_hidden === 'function' && window.is_hidden())
            continue;
        const skip = typeof window.is_skip_taskbar === 'function'
            ? window.is_skip_taskbar()
            : window.skip_taskbar;
        if (skip)
            continue;
        const type = window.get_window_type();
        if (type === Meta.WindowType.DESKTOP ||
            type === Meta.WindowType.DOCK ||
            type === Meta.WindowType.SPLASHSCREEN)
            continue;
        if (!window.located_on_workspace(activeWorkspace) &&
            !window.is_on_all_workspaces())
            continue;
        const className = String(windowClass(window));
        const title = String(window.get_title() || '');
        const lower = className.toLowerCase();
        if (lower.startsWith('io.github.irispick.irispick') ||
            title === 'IrisPick Overlay')
            continue;
        const rect = frameRect(window);
        if (rect.w <= 1 || rect.h <= 1)
            continue;
        let id = index + 1;
        let pid = 0;
        try {
            id = Number(window.get_stable_sequence() || id);
        } catch (_error) {
            // Keep the stacking index when the sequence is unavailable.
        }
        try {
            pid = Number(window.get_pid() || 0);
        } catch (_error) {
            // PID is optional; the Rust side falls back to class matching.
        }
        const monitor = window.get_monitor();
        let scale = 1;
        try {
            scale = Number(display.get_monitor_scale(monitor) || 1);
        } catch (_error) {
            scale = 1;
        }
        result.push({
            id,
            pid,
            class: className,
            title,
            scale,
            ...rect,
        });
    }
    return result;
}

export default class IrisPickWindowListExtension extends Extension {
    enable() {
        this._busOwner = 0;
        this._activeMenu = null;
        this._menuManager = new PopupMenu.PopupMenuManager(this);
        this._dbus = Gio.DBusExportedObject.wrapJSObject(INTERFACE_XML, {
            ListWindows: () => JSON.stringify({windows: listWindows()}),
            ShowMenu: itemsJson => this._showMenu(itemsJson),
            CloseMenu: () => this._closeMenu(''),
            CursorPosition: () => {
                const [px, py] = global.get_pointer();
                return JSON.stringify({x: px, y: py});
            },
            ListPins: () => JSON.stringify({windows: pinWindows()}),
            MovePin: (id, x, y) => movePin(id, x, y),
            SetPinTopmost: (id, enabled) => setPinTopmost(id, enabled),
        });
        this._dbus.export(Gio.DBus.session, OBJECT_PATH);
        this._busOwner = Gio.bus_own_name(
            Gio.BusType.SESSION,
            BUS_NAME,
            Gio.BusNameOwnerFlags.NONE,
            null,
            null,
            null
        );
    }

    _closeMenu(value) {
        if (this._activeMenu)
            this._activeMenu.finish(value);
    }

    _showMenu(itemsJson) {
        let labels;
        try {
            labels = JSON.parse(itemsJson);
        } catch (_error) {
            return;
        }
        if (!Array.isArray(labels) || labels.length === 0)
            return;

        this._closeMenu('');

        const menu = new PopupMenu.PopupMenu(Main.layoutManager.dummyCursor, 0, St.Side.TOP);
        menu.actor.add_style_class_name('irispick-pin-menu');
        Main.layoutManager.uiGroup.add_child(menu.actor);
        menu.actor.hide();
        // Shell handles outside clicks and Escape while the menu is open.
        this._menuManager.addMenu(menu);

        const entry = {
            done: false,
            finish: value => {
                if (entry.done)
                    return;
                entry.done = true;
                if (this._activeMenu === entry)
                    this._activeMenu = null;
                menu.close({animate: false});
                // Shell still updates the pressed item after activation returns.
                GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
                    menu.destroy();
                    return GLib.SOURCE_REMOVE;
                });
                this._dbus?.emit_signal('MenuClosed', new GLib.Variant('(s)', [value]));
            },
        };
        menu.connect('open-state-changed', (_menu, open) => {
            if (!open)
                entry.finish('');
        });
        labels.forEach((label, index) => {
            const item = new PopupMenu.PopupMenuItem(String(label));
            item.connect('activate', () => entry.finish(String(index)));
            menu.addMenuItem(item);
        });

        const [px, py] = global.get_pointer();
        Main.layoutManager.setDummyCursorGeometry(px, py, 0, 0);
        this._activeMenu = entry;
        menu.open({animate: false});
        menu.actor.navigate_focus(null, St.DirectionType.TAB_FORWARD, false);
    }

    disable() {
        if (this._activeMenu)
            this._activeMenu.finish('');
        this._menuManager = null;
        if (this._busOwner) {
            Gio.bus_unown_name(this._busOwner);
            this._busOwner = 0;
        }
        if (this._dbus) {
            this._dbus.unexport();
            this._dbus = null;
        }
    }
}
