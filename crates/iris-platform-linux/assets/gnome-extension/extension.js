// SPDX-License-Identifier: MIT
// IrisPick GNOME Shell helper: exposes the current window list over D-Bus
// for compositor-accurate window geometry and stacking order.

import Gio from 'gi://Gio';
import Meta from 'gi://Meta';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const BUS_NAME = 'io.github.irispick.IrisPick.GnomeWindowList';
const OBJECT_PATH = '/io/github/irispick/IrisPick/GnomeWindowList';
const INTERFACE_XML = `
<node>
  <interface name="io.github.irispick.IrisPick.GnomeWindowList">
    <method name="ListWindows">
      <arg type="s" direction="out" name="windows"/>
    </method>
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
        this._dbus = Gio.DBusExportedObject.wrapJSObject(INTERFACE_XML, {
            ListWindows: () => JSON.stringify({windows: listWindows()}),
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

    disable() {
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
