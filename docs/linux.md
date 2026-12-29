# Linux / Wayland guide

IrisPick runs natively on Linux Wayland compositors using Vulkan (`wgpu`),
automatic compositor detection, DMA-BUF zero-copy capture, and a user-level
systemd daemon backed by Unix socket IPC.

> **Wayland sessions only.** X11-only sessions are not supported: monitor
> enumeration goes through Wayland (`wl_output`), so on a pure X11 session
> IrisPick sees a synthetic 1920×1080 monitor and only the portal screenshot
> path remains; multi-monitor geometry, cursor placement and global hotkeys do
> not work. Choose the Wayland session of your desktop.

## Window manager support matrix

| Compositor / WM | Screen capture | GPU zero-copy | Active monitor / cursor | Element detection | Pin auto-float & placement |
| --- | --- | --- | --- | --- | --- |
| **Niri** | `ext-image-copy-capture-v1` (fallback `wlr-screencopy`) | Vulkan DMA-BUF | `FocusedOutput` IPC (focused monitor; no global cursor) | Scrolling-layout windows (recent Niri) / floating-only fallback (older Niri) | `MoveWindowToFloating` + `MoveFloatingWindow` |
| **Hyprland** | `wlr-screencopy-unstable-v1` | Vulkan DMA-BUF (v3) | `j/cursorpos` + `j/monitors` | `j/clients` + `j/layers` (Top/Overlay/Bottom) | `windowrulev2` + `movewindowpixel` |
| **Sway** | `ext-image-copy-capture-v1` / `wlr-screencopy` | Vulkan DMA-BUF | `GET_OUTPUTS` IPC (focused monitor; no global cursor) | `GET_TREE` windows + split containers | `for_window` + logical `move position` |
| **KDE Plasma (KWin)** | `org.kde.KWin.ScreenShot2` → `xdg-desktop-portal` | Portal fallback | KWin Scripting `workspace.cursorPos` | KWin Scripting stacking order (current desktop/activity) | KWin Scripting `keepAbove` / `skipTaskbar` / `frameGeometry` |
| **GNOME** | `xdg-desktop-portal` (`ScreenCast` / `Screenshot`; native PipeWire SDR + HDR) | CPU fallback | GNOME Shell extension pointer position | IrisPick GNOME Shell helper extension + AT-SPI controls | GNOME Shell extension window placement |
| **Other Wayland** | `xdg-desktop-portal` (`ScreenCast` / `Screenshot`) | CPU fallback | Primary `wl_output` | Manual selection | Manual compositor window rules |

On GNOME, the first capture prompts through the `ScreenCast` portal (keep
**Remember this selection** checked), and the first overlay asks to allow
inhibiting shortcuts. Approve each once and keep the packaged
`io.github.irispick.IrisPick.desktop` installed; GNOME stores both grants per
app id and reuses them for later screenshots. Every capture path, including
one-shot CLI probes, registers the same app id with the portal so an occasional
probe does not replace the saved ScreenCast grant with an anonymous one.
On GNOME, IrisPick synchronizes its configured global shortcuts into GNOME's
stored `GlobalShortcuts` entries before binding, so changed hotkeys take effect
after restarting IrisPick.

Global hotkeys rely on the `org.freedesktop.portal.GlobalShortcuts` portal,
which GNOME and KDE Plasma provide. Compositors without a working portal
backend receive no global hotkeys; bind the keys in the compositor config as
shown in [Compositor keybinding examples](#compositor-keybinding-examples)
instead (and optionally set `IRISPICK_DISABLE_GLOBAL_SHORTCUTS=1` to skip the
portal). **Settings → System → Diagnostics** probes the portal interface on
the session bus instead of assuming a compositor: it reports whether the
portal is reachable, and whether the packaged `.desktop` entry (required for
the portal app id) is installed. The Unix socket IPC command interface is
always available independently of the portal.

HDR display metadata requires the compositor to advertise
`wp_color_manager_v1`; Niri upstream does not expose that protocol, so the
Diagnostics page reports HDR metadata as unavailable there even on an HDR
display. SDR displays need no action.

GNOME does not expose a window list to ordinary Wayland clients. For window
and accessibility element detection, IrisPick ships an embedded GNOME Shell
extension. **Settings → Advanced → Element Detection** is enabled by default
and is only shown on Linux. On GNOME startup, if the extension is missing or
disabled, IrisPick first asks whether to install and enable it. After
confirmation it writes the extension into the user's extension directory
(`$XDG_DATA_HOME/gnome-shell/extensions/` or
`~/.local/share/gnome-shell/extensions/`) and enables it in
`org.gnome.shell enabled-extensions`, so no administrator prompt is needed and
immutable/atomic distributions (Fedora Silverblue, NixOS, SteamOS) work
without modifying `/usr`. Only when that directory is not writable does
IrisPick fall back to a system-wide install under
`/usr/share/gnome-shell/extensions/` after administrator authentication
(`pkexec`). GNOME Shell only scans extension directories at startup, so log
out and log back in once after the first install. If the user declines the
confirmation or installation fails, element detection is disabled and saved
off; re-enable it in **Settings → Advanced → Element Detection** to trigger the
installation prompt again. The same extension reports the pointer position and
moves new pin windows to their anchor (selection or cursor) instead of GNOME's
default centered placement. On other Wayland compositors the existing window
IPC plus AT-SPI accessibility traversal is used without any install step.
Element detection is window-only by default;
enable **Use AT-SPI controls** in the same settings card (or press `Shift+Tab`
per capture) to refine the top-level window into its visible controls. Windows
that do not expose accessibility trees still return the window rectangle.

Common across supported Wayland compositors:

- **HDR capture**: display metadata is queried via `wp-color-management-v1`. Direct Wayland DMA-BUF capture uses FP16 linear scRGB when the compositor reports `ExtLinear` + sRGB/BT.709 primaries. On GNOME, PQ/BT.2020 displays are captured through the `ScreenCast` portal: IrisPick connects to the PipeWire stream natively, requests `xBGR_210LE` DMA-BUF frames, and decodes PQ/BT.2020 to linear scRGB before tone mapping. HLG or other wide-gamut direct-capture outputs degrade to compositor-tonemapped 8-bit sRGB rather than misinterpreting code values.
- **HDR default curve**: peak and full-frame luminance come from the connector's CTA-861 HDR Static Metadata in EDID (matching Windows DXGI defaults), falling back to 1000 nits when absent.
- **Keyboard shortcut inhibition**: `zwp_keyboard_shortcuts_inhibit_manager_v1` keeps `Esc`, `Tab`, and modifier chords routed to the overlay while active.
- **Persistent clipboard**: `ext-data-control-v1` / `wlr-data-control-unstable-v1` via `wl-clipboard-rs` (with a one-shot helper subprocess when not running as a daemon), falling back to `arboard`.
- **Portal capture**: when capture falls through to `xdg-desktop-portal`
  `ScreenCast` (GNOME and compositors without a native screencopy protocol),
  IrisPick reads PipeWire frames natively for both SDR (`BGRx`/`BGRA`/`RGBx`/
  `RGBA`) and HDR (`xBGR_210LE`), converting directly into packed BGRA8 or
  linear scRGB FP16. GStreamer (`gst-launch-1.0` with the PipeWire plugin:
  `gstreamer1-plugins-good` on Fedora, `gstreamer1.0-pipewire` on
  Debian/Ubuntu, `gst-plugins-good` on Arch) is only a fallback when native
  PipeWire negotiation fails; without it the portal falls back to a one-shot
  `Screenshot` request.
- **System tray**: `org.kde.StatusNotifierItem` + `com.canonical.dbusmenu`,
  shown only when a `StatusNotifierWatcher` host is running (built into KDE
  Plasma and most standalone bars; GNOME needs an AppIndicator extension).
- **Native pin context menu**: pin right-click menus are presented outside the
  pin window — GNOME uses the Shell extension's native `PopupMenu`; KWin /
  wlroots compositors use a `zwlr_layer_shell_v1` overlay. Sessions without
  these fall back to the in-window menu.
- **Resident windows**: Wayland cannot hide a helper window at creation time, so
  the resident daemon creates no persistent hidden/taskbar window. Windows appear
  only for an active overlay, pin, Settings or About view, and the dock does not
  keep a leftover IrisPick entry between captures.
- **Diagnostics page**: open **Settings → System → Diagnostics** (or run `irispick --diagnostics-probe`) to inspect the detected platform, session, compositor, detection source, and every active enhancement or fallback. On Linux, the global-shortcut row probes the `GlobalShortcuts` portal on the session bus and checks the `.desktop` entry separately; the HDR row reports whether your compositor advertises `wp_color_manager_v1` and whether a monitor exposes HDR metadata.

> **Standalone WM environment note:** `irispick.service` starts after `graphical-session.target` when `WAYLAND_DISPLAY` is set. On compositors that do not import session variables automatically, run `dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP NIRI_SOCKET HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK` (and start `graphical-session.target` if needed) during compositor startup. The unit passes `--daemon`, which exits quietly if another instance already holds the lock.

## Installation

### NixOS / Home Manager

Add IrisPick as a flake input and import `homeManagerModules.default`:

```nix
# flake.nix
{
  inputs.irispick.url = "github:ryans233/IrisPick";
}
```

```nix
# home.nix (or inside home-manager.users.<name>)
{
  imports = [ inputs.irispick.homeManagerModules.default ];

  services.irispick = {
    enable = true;
    # Optional overrides:
    # systemdTarget = "graphical-session.target";
    # extraArgs = [ ];
    # environment.IRISPICK_LINUX_CAPTURE = "ext";
  };
}
```

The package bundles the pinned PP-OCRv6 models under
`$out/share/irispick/ocr/ppocrv6-small/`, installs
`io.github.irispick.IrisPick.desktop` and the full-color
`io.github.irispick.IrisPick` hicolor icons, patches ELF `DT_RUNPATH` so no
`LD_LIBRARY_PATH` wrapper is needed, and installs the user systemd unit to
`$out/lib/systemd/user/irispick.service`.

Non-Home-Manager NixOS users can add `inputs.irispick.packages.${system}.default`
to `environment.systemPackages` / `systemd.packages`.

### Arch Linux (AUR / `makepkg`)

A VCS `PKGBUILD` is provided at [`packaging/aur/PKGBUILD`](../packaging/aur/PKGBUILD):

```sh
cd packaging/aur
makepkg -si
systemctl --user enable --now irispick.service
```

`makepkg` fetches sources and Cargo dependencies during `source=()` / `prepare()` (`cargo fetch --locked`), then runs `build()` and `check()` offline (`cargo --frozen`) against the pinned PP-OCRv6 models and `ort-sys` prebuilt ONNX Runtime archive before installing the binary, systemd user unit (`--daemon`), `.desktop` file, full-color hicolor icons (`16x16` through `512x512`), and licenses under `/usr`.

### Local user install from a checkout

To run IrisPick from a source checkout without a system package, install it
into the user's XDG directories:

```sh
scripts/install-linux.sh
systemctl --user daemon-reload
systemctl --user enable --now irispick.service
```

The script builds the release binary and installs it to `~/.local/bin`,
`io.github.irispick.IrisPick.desktop` to `~/.local/share/applications`, the
`io.github.irispick.IrisPick` hicolor icons to
`~/.local/share/icons/hicolor/<size>/apps/`, and the user systemd unit to
`~/.config/systemd/user/irispick.service` (with its `ExecStart` pointing at the
user binary). Set `IRISPICK_PROFILE=debug` for a debug build or
`IRISPICK_SKIP_BUILD=1` to reuse an existing build. The generated unit is
enabled with `systemctl --user`; on distributions without systemd (OpenRC,
runit, s6) start `irispick --daemon` from your session's autostart mechanism
instead.

Install the desktop entry and its icon files together: both use the app id
`io.github.irispick.IrisPick`, and desktop environments fall back to a generic
icon or separate app entry when the matching hicolor icon is missing. After
copying files manually, refresh the desktop and icon caches
(`update-desktop-database`, `gtk-update-icon-cache`).

## Compositor keybinding examples

While the user daemon is running, invoking `irispick` wakes the existing
instance through `$XDG_RUNTIME_DIR/irispick.sock`. You can also send commands
directly: `screenshot`, `pin-clipboard`, `restore-pin`, `toggle-pins`,
`settings`, `about`, `quit`.

### Niri (`~/.config/niri/config.kdl`)

```kdl
binds {
    Alt+Shift+1 { spawn "irispick"; }
    Alt+Shift+2 { spawn "sh" "-c" "printf 'pin-clipboard\n' | nc -U \"$XDG_RUNTIME_DIR/irispick.sock\""; }
    Alt+Shift+3 { spawn "sh" "-c" "printf 'restore-pin\n' | nc -U \"$XDG_RUNTIME_DIR/irispick.sock\""; }
}
```

### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
bind = ALT SHIFT, 1, exec, irispick
bind = ALT SHIFT, 2, exec, sh -c 'printf "pin-clipboard\n" | nc -U "$XDG_RUNTIME_DIR/irispick.sock"'
bind = ALT SHIFT, 3, exec, sh -c 'printf "restore-pin\n" | nc -U "$XDG_RUNTIME_DIR/irispick.sock"'
```

### Sway (`~/.config/sway/config`)

```text
bindsym Mod1+Shift+1 exec irispick
bindsym Mod1+Shift+2 exec sh -c 'printf "pin-clipboard\n" | nc -U "$XDG_RUNTIME_DIR/irispick.sock"'
bindsym Mod1+Shift+3 exec sh -c 'printf "restore-pin\n" | nc -U "$XDG_RUNTIME_DIR/irispick.sock"'
```

### KDE Plasma (KWin)

With the `.desktop` file installed, IrisPick registers with
`org.freedesktop.portal.GlobalShortcuts` automatically and also works with KDE
Custom Shortcuts pointing to `irispick`. For direct `ScreenShot2` capture
without the portal prompt, KWin requires the packaged
`io.github.irispick.IrisPick.desktop` containing
`X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2`.

## Environment variables

| Variable | Values | Effect |
| --- | --- | --- |
| `IRISPICK_LINUX_CAPTURE` | `auto` (default), `ext`, `wlr`, `portal` | Pin a Linux capture backend instead of automatic fallback |
| `IRISPICK_DISABLE_GLOBAL_SHORTCUTS` | any value | Skip binding `org.freedesktop.portal.GlobalShortcuts` |
