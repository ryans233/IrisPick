# Linux guide

IrisPick uses Wayland when `WAYLAND_DISPLAY` or `WAYLAND_SOCKET` is nonempty. A
Wayland desktop can also set `DISPLAY` for XWayland apps. In a pure X11 session
with only `DISPLAY` set, IrisPick uses native X11 capture, window detection and
global hotkeys. Both sessions use the wgpu renderer and need a working Vulkan
driver.

A launcher can pass one connected Unix file descriptor in `WAYLAND_SOCKET`.
It takes precedence over named displays. IrisPick shares that connection
between its windows and capture code. Clipboard helpers and external dialogs
need a display they can open independently. Use a named display for normal
desktop startup.

Start `irispick --daemon`, then run `irispick` or press `Alt+Shift+1` to
take a screenshot. A first launch of plain `irispick` starts the resident
app and waits for an action. To pin a selection with `T`, use the resident
app. The standalone `irispick --overlay` probe lets you copy or save a
single screenshot but cannot create a pin.

## Window manager support matrix

Check **Settings → System → Diagnostics** for the session and compositor.
Use the X11 row for any X11 desktop, including Plasma and GNOME. Once a
screenshot is available, every session offers manual selection, annotation,
color picking, local OCR with installed models, QR recognition, saving and
pin editing.

### Capture paths

These are typical routes in automatic mode. The compositor advertises the
available protocols. The driver and the negotiated frame decide whether HDR
and GPU import work.

| Session | Usual path | HDR capture | Vulkan zero-copy |
| --- | --- | --- | --- |
| GNOME Wayland | ScreenCast / PipeWire, then Screenshot | Tagged 10-bit PQ on compatible outputs. Capture works without the Shell extension | Compatible PipeWire DMA-BUF |
| KDE Plasma Wayland | ScreenCast for GPU capture or HDR displays. ScreenShot2 first for CPU capture on SDR displays | KWin 6.8.4 supplied SDR in testing even with HDR enabled. Compatible tagged PQ streams are accepted | Compatible PipeWire DMA-BUF, including non-linear layouts |
| Niri / Sway | ext-image-copy-capture, wlr-screencopy or portal | Direct FP16 scRGB when offered, or compatible PQ via the portal | ext, wlr v3 or PipeWire DMA-BUF |
| Hyprland | Usually wlr-screencopy, also ext or portal when available | Same format requirements as Niri and Sway | ext, wlr v3 or PipeWire DMA-BUF |
| Other Wayland | Available direct protocols, then portal | Depends on protocol and frame format | Compatible direct or PipeWire DMA-BUF |
| X11 | X server GetImage | SDR only | CPU upload |

### Selection and pins

The last column describes whether `T` on an **existing pin** can switch
always-on-top on and off. Floating and showing a window on all workspaces
are separate actions.

| Session | Target display and pointer | Automatic selection | Placement | Toggle always-on-top |
| --- | --- | --- | --- | --- |
| GNOME Wayland with IrisPick extension | Display under pointer, global coordinates | Shell window list | Extension positions each pin | Yes |
| GNOME Wayland without extension | First output or portal choice | Manual only | Desktop decides | No |
| KDE Plasma Wayland | KWin script reads pointer coordinates | Frontmost window on current desktop and activity | KWin sets position and size, saves moved positions before hide | Yes |
| Hyprland | Global pointer via `j/cursorpos` | Active workspace windows and layers | Float, pin and move to coordinates | No |
| Niri | Focused output only | Scrolling and floating windows, floating only on older releases | Float and move to output and local position | No |
| Sway | Focused output only | Windows and split containers | Float, sticky and move to logical position | No |
| Other Wayland | First output or portal choice | Manual only | Compositor rules | No |
| X11 | RandR and pointer query | EWMH stacking order, then QueryTree | Window manager handles position requests | Window manager decides |

On Wayland, IrisPick maps each output's logical rectangle to physical pixels
for capture, element selection and pin placement. On systems with mixed scales,
the coordinates printed by the compositor can differ from the physical
coordinates in IrisPick. A compositor without a global pointer query uses the
focused output when available. Cursor-based pin actions then use the monitor
centre. For a window spanning outputs, select the portion on the current
display. Controls are positioned relative to the full client area even when
its origin is on a different display. X11 servers without RandR 1.5 use the root screen as one display.

### Desktop integration

| Feature | Wayland | X11 |
| --- | --- | --- |
| Global shortcuts | GlobalShortcuts portal and approval, or [compositor bindings](#compositor-keybinding-examples) | Register with X server, conflicts are per binding |
| Overlay shortcut inhibition | Requires the compositor's keyboard shortcuts inhibitor and may request separate approval | Wayland inhibitor inapplicable |
| Persistent clipboard | ext or wlr data-control on a named display, then XWayland if available | X selection ownership |
| Pin menu | GNOME Shell with extension, otherwise layer shell when available | X11 popup |
| Mouse passthrough and opacity | Input regions and rendered opacity | Shape input regions and compositor opacity support |
| Tray and login | StatusNotifierItem host, systemd user service or XDG autostart | Same requirements |

When a separate menu is unavailable, the pin draws its own menu. Resident
commands use a Unix socket and work without a tray host. A desktop that lacks
both data-control and XWayland can still save files.

## Capture and color

Automatic Wayland capture tries the direct protocols first, then uses the
desktop portal or KWin. Direct capture applies the output transform before
selection and discards XRGB padding so the captured pixels are opaque.
It can import a compatible DMA-BUF into Vulkan. If direct import fails,
IrisPick retries once with CPU pixels.

The ScreenCast portal may ask you to select a display. If offered, check
**Remember this selection** to allow reuse. Keep the packaged
`io.github.irispick.IrisPick.desktop` installed so the portal can identify the
app. Each capture opens a short-lived session and closes it after obtaining the
frame. A saved grant can be reused on the corresponding output. A layout change
or an expired grant may require a new selection. Canceling or denying access
ends the request without opening a second permission dialog.

On GNOME and Plasma Wayland, ScreenCast can use GPU zero-copy even when
diagnostics label portal capture as a fallback. With `zero_copy` enabled,
IrisPick negotiates single-plane PipeWire DMA-BUFs with an explicit linear
or non-linear DRM modifier. Vulkan imports compatible buffers and converts
the pixels on the GPU. If a linear import fails, the CPU can read the same
frame. For a non-linear buffer, IrisPick requests one new CPU-readable frame
from the same authorized stream. Moving content can change between frames.

If native PipeWire negotiation fails, IrisPick can use `gst-launch-1.0` with
the PipeWire plugin. After a technical ScreenCast failure, automatic capture
on Plasma can try `ScreenShot2` if it has not already done so. The Screenshot
portal is the last fallback. These paths and X11 use CPU pixels. A desktop
image is cropped only when its geometry matches the selected display.

Wayland HDR needs output metadata from `wp_color_manager_v1` and a compatible
frame. Two paths retain HDR highlights.

- Direct capture requires an extended-linear output with recognized sRGB
  primaries and an FP16 scRGB DMA-BUF. Disabling zero-copy or falling back to
  shared memory for a transform gives an SDR frame on this path.
- Native PipeWire accepts 10-bit `xBGR_210LE` DMA-BUFs tagged with both PQ
  and BT.2020. CPU capture can also read a linear buffer in this format.
  An untagged 8-bit stream supplies SDR, including on an HDR output.

`IRISPICK_FORCE_SDR=1` requests SDR explicitly. Only HDR frames show the
[overlay curve](usage.md#hdr-and-the-tone-curve) and accept its shortcuts.
Images copied or saved from the overlay use 8-bit sRGB.

## Permissions and shortcuts

- The default global shortcuts are `Alt+Shift+1` for capture, `Alt+Shift+2` for
  **Pin Clipboard** and `Alt+Shift+3` for **Restore Last Pin**. Apply changes
  in **Settings → Hotkeys** and restart IrisPick.
- On X11, IrisPick registers keys directly with the X server. If another app
  owns one combination, choose another for that action. Other available
  shortcuts continue to work.
- On Wayland, global shortcuts require the `GlobalShortcuts` portal. Approve
  the request if prompted. GNOME can keep previous bindings, so IrisPick
  synchronizes its own saved shortcuts before binding. If the portal is
  temporarily unavailable at login, IrisPick retries automatically. Cancelling
  or denying permission stops registration until restart. You can also use
  [compositor keybindings](#compositor-keybinding-examples).
  The desktop may separately ask to let the overlay inhibit shortcuts while
  active.
- The tray icon requires a StatusNotifierItem host. GNOME users can install an
  AppIndicator extension or use the [resident commands](#resident-commands).

### Window and control detection

**Settings → Advanced → Element Detection** starts in window-only mode.
Enable **Use AT-SPI controls** or press `Shift+Tab` during a capture to look
inside windows. The window rectangle remains available when the accessibility
bus or the target app's controls are unavailable. Window-only mode does not
enable system accessibility. With no selection, `Tab` toggles detection and
`Shift+Tab` switches between window-only and control detection.

On Plasma, KWin's built-in scripting interface provides the window order,
pointer and geometry. No additional binary plugin is required.

Control detection needs a matching process on the accessibility bus. On
Linux desktops with at-spi2-core 2.61 or newer, a temporary event subscription
can activate toolkit accessibility without a screen reader. If AT-SPI is
inactive, IrisPick subscribes on the first control query. Other applications
in the same desktop session may also start exposing their controls. IrisPick
releases its connection when you confirm a selection, turn off detection,
switch to window-only mode or leave the overlay. It leaves desktop settings
and existing accessibility clients alone.

Some applications check accessibility only at startup. For Qt applications,
try launching the target application with `QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1`.
Chrome may need AT-SPI active before it starts and the
`--force-renderer-accessibility` launch flag to expose web content. IrisPick
does not change how other applications start.

On GNOME Wayland, the optional IrisPick Shell extension supplies window
geometry, pointer position, pin placement, stacking and a native pin menu.
Screenshots and manual selection work without it. If the extension needs
installation or an update, IrisPick asks before installing it in
`$XDG_DATA_HOME/gnome-shell/extensions/` (default
`~/.local/share/gnome-shell/extensions/`). If this directory is unwritable,
a system installation under `/usr/share/gnome-shell/extensions/` requires
administrator authentication through `pkexec`. The global GNOME switch for
user extensions remains unchanged. Log out and back in when prompted to load
the extension. Choosing **No** disables **Element Detection**. Enable it
again in Settings to retry. Dismissing the prompt or encountering a setup
error leaves the preference unchanged. GNOME on X11 uses the X11 window list.

Install `zenity` for confirmation dialogs when running an archive or a local
build. By default, a text pin longer than 2,048 characters needs explicit
approval; **Settings → Pin → Confirm long text** can disable that prompt.

## Pins and clipboard

A pin created from a selection targets the selection's original position.
The global **Pin Clipboard** and **Restore Last Pin** shortcuts target the
pointer, falling back to the active monitor centre. Tray actions and
`--pin-clipboard` target the monitor centre. Actual positions depend on the
[desktop's placement support](#selection-and-pins).

- On an existing pin, `T` requests a stacking change. On Wayland, GNOME with the current extension
  and KWin can confirm it. Other compositors can float a pin without offering
  a per-window stacking toggle. IrisPick reports an unavailable action when
  the desktop cannot confirm it. On X11, the window manager decides whether
  to honor the request. Pin opacity uses `_NET_WM_WINDOW_OPACITY` and needs
  an X11 compositor that honors the property.
- Use **Hide/Show All Pins** or the `toggle-pins` command. Wayland recreates
  the windows on restore and retains the edited content, size and opacity.
  On Plasma, IrisPick saves the current position of each visible pin before
  hiding it. On other desktops, restored positions depend on the compositor
  and original placement.
- Press `P` for mouse passthrough. Click the exit bar or the compact **×**
  button to restore input, or press `P` again while focused. The right-click
  menu uses the GNOME extension, Wayland layer shell or an X11 popup when
  available. Other desktops show it inside the pin.
- Wayland clipboard access uses `ext-data-control-v1` or
  `wlr-data-control-unstable-v1`. Without those protocols, IrisPick can use
  XWayland's clipboard bridge. Pure X11 uses the X server. Images, text and
  file lists need one of these paths. If neither is available, save an image
  to a file. In one-shot mode a helper process keeps the copied selection
  available until another app replaces it.

## Diagnostics

Open **Settings → System → Diagnostics** or run `irispick --diagnostics-probe`.
The report shows the session, compositor, tray host, launch-at-login state,
clipboard path and OCR files. When the resident app responds, it also reports
the actual shortcut bindings and, after a capture, the last successful backend,
output, pixel dimensions and frame format.

After taking a screenshot, check **Last capture** for the backend and
**GPU zero-copy** for the result. An active Vulkan DMA-BUF import confirms
that capture avoided a CPU upload. The DRM value is zero for linear buffers
and nonzero for non-linear layouts. To compare the imported texture with a
separate CPU capture, run `irispick --zero-copy-probe` on a static desktop.
Choose the same display for both captures if prompted. The probe reports an
error if the first capture falls back to CPU pixels or the two captures
use different displays, sizes or formats. Motion between captures can cause
pixel differences.

| Field | How to read it |
| --- | --- |
| Display mode | Current HDR, SDR or unknown state for each Wayland connector. Reference white and peak luminance appear when known. |
| HDR display metadata | Availability of the display information needed for HDR capture. KWin can report the HDR switch separately. |
| Last capture | `Bgra8Srgb (SDR)` uses the delivered colors. `Rgba16FloatScRgb (HDR)` enables the live curve. |
| GPU zero-copy | Successful Vulkan import confirms the actual transfer path, independent of HDR. A pending import is unconfirmed. |

**Manual test observations.** The following are desktop observations, not
automated or CI coverage. GNOME Wayland supplied HDR frames over PipeWire.
On Fedora 45 with KWin 6.8.4, the display reported HDR while ScreenCast
offered only 8-bit BGRx and BGRA. Non-linear DMA-BUF import worked for those
SDR frames. On a virtual KWin SDR output, GPU and CPU captures of a static
image matched pixel for pixel. Qt 6, GTK 3 and GTK 4 control tests covered
100%, 125% and 150% scaling, with up to one pixel of rounding at an edge.
Other combinations in the matrix describe implemented paths and prerequisites.

The CPU and GPU probes can negotiate different formats. Direct FP16 capture
can succeed on the GPU while the CPU comparison only receives SDR. In this
case the probe reports incompatible frames. Check **Last capture** and
**GPU zero-copy** after a normal resident screenshot.

## Installation

### Release packages

Download `IrisPick-v<version>-linux-x86_64` or
`IrisPick-v<version>-linux-aarch64` from
[GitHub Releases](https://github.com/ryans233/IrisPick/releases/latest).
Use the `.deb` or `.rpm` for your architecture and distribution, or extract
the `.tar.gz` and run `./install-linux.sh` from its top-level directory for a
user installation. All three include the OCR models. The archive requires the
same runtime libraries as the native packages; see the dependency lists in
[packaging/linux/irispick.spec](../packaging/linux/irispick.spec) and
[packaging/aur/irispick/PKGBUILD](../packaging/aur/irispick/PKGBUILD). See
[Building](building.md#linux-packages) for packaging and release-check details.
For a user installation, include `~/.local/bin` in your shell's `PATH`.

### Flatpak

The repository includes a Flatpak manifest at
`packaging/flatpak/io.github.irispick.IrisPick.yml`. It is not yet published
on Flathub; build and install it locally with `flatpak-builder`:

```sh
flatpak remote-add --user --if-not-exists flathub \
    https://flathub.org/repo/flathub.flatpakrepo
flatpak install --user -y flathub \
    org.freedesktop.Platform//26.08 org.freedesktop.Sdk//26.08 \
    org.freedesktop.Sdk.Extension.rust-stable//26.08 \
    org.freedesktop.Sdk.Extension.llvm22//26.08
flatpak-builder --user --install --force-clean build-flatpak \
    packaging/flatpak/io.github.irispick.IrisPick.yml
flatpak run io.github.irispick.IrisPick
```

The sandbox keeps its settings under
`~/.var/app/io.github.irispick.IrisPick/` and saves quick screenshots to
`$XDG_PICTURES_DIR/IrisPick` (falling back to `~/Pictures/IrisPick`). Launch
at login writes `~/.config/autostart/irispick.desktop`; the manifest grants
access to the autostart and user GNOME extension directories. Inside Flatpak
the GNOME extension is installed only for the current user (the `pkexec`
fallback is unavailable), and KWin/AT-SPI/tray integration depends on the
D-Bus names allowed by the manifest. Update notifications use the session's
`org.freedesktop.Notifications` service, which the manifest allows. The tray
name is fixed to `org.kde.StatusNotifierItem-2-1`; another Flatpak tray app
using the same sandbox PID can conflict with it, while resident commands and
IPC keep working. Desktop, portal, tray and GNOME-extension checks still
follow the [verification matrix](linux-verification.md).

### Start at login

On a desktop with systemd user services, run

```sh
systemctl --user daemon-reload
systemctl --user enable --now irispick.service
```

The service starts after `graphical-session.target` when the user service
manager knows about `WAYLAND_DISPLAY` or `DISPLAY`. The unit clears
`WAYLAND_SOCKET` because importing a number does not pass the connected
descriptor to the service.
Standalone window managers may need to import the session environment on
startup. For example, on Sway use
`dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP SWAYSOCK`.
Include `DISPLAY` and `XAUTHORITY` if your X11 setup uses them. Other compositors
may need `NIRI_SOCKET` or `HYPRLAND_INSTANCE_SIGNATURE`.

Without a running systemd user manager or installed unit, **Launch at login**
writes an XDG autostart entry. If a previous entry contains
`X-systemd-skip=true`, toggle the setting off and on to regenerate it.
The daemon exits successfully when another instance owns the same display.
An inaccessible lock or an IPC listener failure produces a nonzero exit code.

### NixOS / Home Manager

Add IrisPick as a flake input and import `homeManagerModules.default`.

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

Build the stable package from a release tag tarball:

```sh
cd packaging/aur/irispick
makepkg -si
systemctl --user enable --now irispick.service
```

Or build the [VCS package](../packaging/aur/irispick-git/PKGBUILD), which
clones the upstream Git repository:

```sh
cd packaging/aur/irispick-git
makepkg -si
systemctl --user enable --now irispick.service
```

`makepkg` fetches sources, Cargo dependencies, the pinned OCR models and the
prebuilt ONNX Runtime archive. It runs the build and tests offline, then
installs the app, user service, desktop entry, icons and licenses under `/usr`.
The stable `PKGBUILD` points at the `v${pkgver}` tag; update `pkgver` and its
source checksum together for each release.

### Local user install from a checkout

To install into the user's XDG directories, run these commands from the
repository root.

```sh
python3 scripts/fetch-ocr-models.py
scripts/install-linux.sh
```

The script builds the release binary, installs it to `~/.local/bin` and
warns if the OCR models are missing. It installs the desktop entry, icons,
licenses and cached models under `$XDG_DATA_HOME` (default `~/.local/share`).
The user service in `$XDG_CONFIG_HOME/systemd/user` (default
`~/.config/systemd/user`) points to the installed binary. Follow
[Start at login](#start-at-login) to enable it. Set `IRISPICK_PROFILE=debug`
for a debug build or `IRISPICK_SKIP_BUILD=1` to reuse an existing build.

## Resident commands

With the resident app running, use these commands from a terminal or another
application. The pin options also start IrisPick when needed and place pins
at the monitor centre.

```sh
irispick
irispick --settings
irispick --about
irispick --pin-clipboard
irispick --pin-text 'Review this selection'
irispick --pin-file ./first.png --pin-file ./second.png
```

The resident lock and socket are specific to the display. Run
`irispick --ipc-path` in the same session to print its socket path. The path
can be queried before startup. With an inherited `WAYLAND_SOCKET`, only a
launcher holding that same connection can identify the instance by descriptor.
Scripts that use the old shared `irispick.sock` path need to switch to
`--ipc-path`. Stop older resident processes before upgrading.

The socket uses a private `XDG_RUNTIME_DIR` or a private `irispick-<uid>`
directory under the temporary directory. File paths are resolved against the
calling shell's working directory. Settings and About reuse the running
instance or open a standalone window.
A Unix socket client such as OpenBSD netcat can also send actions directly.

```sh
printf 'settings\n' | nc -N -U "$(irispick --ipc-path)"
```

Send one UTF-8 line per connection, up to 4 MiB including the newline.
The reply `ok` means the daemon accepted the action. Loading an image or
taking a screenshot can still fail later.

| Command | Action |
| --- | --- |
| `screenshot` | Start a capture |
| `diagnostics` | Return observed resident capabilities as a JSON array |
| `pin-clipboard`, `tray-pin-clipboard` | Pin at the cursor or monitor centre, respectively |
| `restore-pin`, `toggle-pins` | Restore the last closed pin or hide/show all pins |
| `settings`, `about`, `quit` | Open a window or stop the daemon |
| `pin-text "Line 1\nLine 2"` | Pin the text encoded as a JSON string |
| `pin-files [[47,116,109,112,47,97,46,112,110,103]]` | Pin `/tmp/a.png`. The JSON array holds one byte array per absolute Unix path, including non-UTF-8 filenames |

Use `--pin-file` for normal shell commands. It encodes paths automatically.

## Compositor keybinding examples

Start the daemon at login before using these bindings. Set
`IRISPICK_DISABLE_GLOBAL_SHORTCUTS=1` in its environment if the window manager
already owns these combinations.

### Niri (`~/.config/niri/config.kdl`)

```kdl
binds {
    Alt+Shift+1 { spawn "irispick"; }
    Alt+Shift+2 { spawn "sh" "-c" "printf 'pin-clipboard\n' | nc -N -U \"$(irispick --ipc-path)\""; }
    Alt+Shift+3 { spawn "sh" "-c" "printf 'restore-pin\n' | nc -N -U \"$(irispick --ipc-path)\""; }
}
```

### Hyprland (`~/.config/hypr/hyprland.conf`)

```ini
bind = ALT SHIFT, 1, exec, irispick
bind = ALT SHIFT, 2, exec, sh -c 'printf "pin-clipboard\n" | nc -N -U "$(irispick --ipc-path)"'
bind = ALT SHIFT, 3, exec, sh -c 'printf "restore-pin\n" | nc -N -U "$(irispick --ipc-path)"'
```

### Sway (`~/.config/sway/config`)

```text
bindsym Mod1+Shift+1 exec irispick
bindsym Mod1+Shift+2 exec sh -c 'printf "pin-clipboard\n" | nc -N -U "$(irispick --ipc-path)"'
bindsym Mod1+Shift+3 exec sh -c 'printf "restore-pin\n" | nc -N -U "$(irispick --ipc-path)"'
```

### KDE Plasma (KWin)

With the `.desktop` file installed, IrisPick registers with
`org.freedesktop.portal.GlobalShortcuts` automatically and also works with KDE
Custom Shortcuts pointing to `irispick`. Automatic capture prefers ScreenCast
for zero-copy and for displays with HDR enabled. The first request can open
Plasma's screen picker. The two KWin capture interfaces can produce different
SDR colors on HDR displays, so CPU and GPU capture both prefer ScreenCast
there, including with `IRISPICK_FORCE_SDR=1`. For CPU capture on an SDR
display, IrisPick tries `ScreenShot2` first. This direct path requires the packaged
`io.github.irispick.IrisPick.desktop` containing
`X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2`.

On a named Wayland display, IrisPick matches KWin's HDR switch to each
connector and reads its reference white and peak luminance from Wayland
color management. This also detects HDR when KWin describes the output
with a Gamma 2.2 transfer function and BT.2020 primaries. In this case
IrisPick offers 10-bit PQ and 8-bit SDR in one ScreenCast negotiation.
Only a DMA-BUF stream explicitly tagged as PQ and BT.2020 uses HDR tone
mapping. To test the CPU SDR path on an HDR display, run
`IRISPICK_FORCE_SDR=1 irispick --capture-probe`.

Pinning a selection returns the image to its original location. The global
**Pin Clipboard** shortcut centers the image on the pointer. The tray action
centers it on the active display. At 100% image zoom, the border absorbs
window size rounding on fractionally scaled displays.

## Environment variables

| Variable | Values | Effect |
| --- | --- | --- |
| `IRISPICK_LINUX_CAPTURE` | `auto` (default), `ext`, `wlr`, `portal` | Select a Wayland capture backend. X11 always uses GetImage |
| `IRISPICK_DISABLE_GLOBAL_SHORTCUTS` | any value | Skip both X11 key registration and Wayland portal shortcuts |

## Verify your desktop

1. Start the service. Run `irispick` twice, closing each overlay with `Esc`.
   On a portal desktop, cancel once and confirm the next capture can proceed.
2. With two monitors, test each output, including a scaled or rotated one if
   available. Select a known window near an edge, compare the saved crop with
   the preview and pin the selection. Repeat after changing the layout.
3. Pin two images. Move one, change its zoom, then hide and show both.
   Confirm that the second pin keeps its content. On KWin and GNOME with the
   extension, toggle `T` on one pin and check that the other stays in place.
   Enable passthrough and click the exit control after focusing another app.
4. Run `irispick --overlay`, copy an image and paste after the overlay exits.
   Repeat with OCR text and a saved image file. In the file manager, copy a PNG
   and run `irispick --pin-clipboard` to check file-list support.
5. On X11, try the three default shortcuts with Caps Lock and Num Lock on.
   On Wayland without the shortcuts portal, test the compositor bindings.
   See [Building](building.md#linux-packages) for automated Linux checks and
   the [Linux verification matrix](linux-verification.md) for hardware checks.
6. On a checkout with a Vulkan GPU supporting DMA-BUF import/export, run
   `cargo test -p iris-platform-linux --lib -- --ignored` to exercise the GPU
   conversion parity tests.
