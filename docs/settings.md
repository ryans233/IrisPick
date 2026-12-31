# Settings

Settings are plain data structs in `iris-config` / `iris-core`, edited by the
settings window and persisted as versioned JSON. Environment variables are a
startup-time override layer. Settings shows the current effective values
(including environment overrides), and clicking **Apply** persists those
effective values to `settings.json` / `app.json`; environment variables still
override the saved file values on later launches.

## Where settings live

| Item | Windows | macOS | Linux |
| --- | --- | --- | --- |
| App-data directory | `%APPDATA%\IrisPick` | `~/Library/Application Support/IrisPick` | `$XDG_CONFIG_HOME/irispick` (default `~/.config/irispick`) |
| Portable settings | `settings.json` | `settings.json` | `settings.json` |
| App HDR curve | `tonemap\app.json` | `tonemap/app.json` | `tonemap/app.json` |
| HDR presets | `tonemap\*.json` | `tonemap/*.json` | `tonemap/*.json` |

Set `IRISPICK_CONFIG_DIR` to move the whole app-data directory.

`settings.json` is a `SettingsDocument { version: 1, runtime, hotkeys, tone }`
document. Loading happens in this order:

1. built-in defaults;
2. `settings.json`;
3. `IRISPICK_*` environment variables (startup override; shown as the current
   effective values in Settings and persisted on Apply);
4. CLI overrides where present (currently `--win-backend`).

Malformed files, unknown environment names and invalid values are ignored or
logged; the previous/default value stays in effect.

## Settings window

Open **Settings** from the tray/status menu. On Linux without a tray icon,
run [`irispick --settings`](linux.md#resident-commands).
The window groups pages into three sections.

| Section | Pages |
| --- | --- |
| Interaction | **Hotkeys** (global + overlay shortcuts), **Screenshot** (color picker, magnifier, shortcut hint card), **Annotations** (per-tool starting styles), **Pin** (opacity, text width) |
| Output | **Save** (templates, formats, auto save), **HDR** (curve, presets, preview scene) |
| System | **Advanced** (language, launch at login, updates, render backend, keep-warm cache, element detection), **Diagnostics** (capabilities and permissions), **Manage** (JSON document import/export, settings file) |

Behavior:

- Changes are staged until **Apply**. Closing with unapplied changes asks
  whether to keep editing, discard or apply.
- The **Manage** page also has a direct **Save to file** button that writes the
  current form to `settings.json` immediately without **Apply**, without
  updating `app.json` or launch-at-login, and without applying changes to the
  running overlay or pins.
- **Apply** writes `settings.json`, writes the current curve to
  `tonemap/app.json`, updates launch-at-login if changed, and applies the new
  settings to the active overlay and future pins. Render-backend and global-hotkey changes take effect after
  restarting the app.
- On Linux, **Launch at login** uses the installed `irispick.service` when a
  systemd user manager is running. Otherwise it manages the XDG autostart
  entry `$XDG_CONFIG_HOME/autostart/irispick.desktop`.
- Every page except **Manage** and **Diagnostics** has a per-page **Restore
  Defaults** button with one-click undo before Apply.
- Inline validation rejects invalid templates, an empty colour-format
  selection and duplicate shortcuts, and blocks **Apply** until they are fixed.
  `hex`, `#hex`, `HEX` and `#HEX` are distinct color formats.
- **Manage** exports the current fields to JSON text or a file and imports
  them back into the form. Importing loads values but does not apply them;
  review the pages and click **Apply**.

### Updates

The **About** window has a **Check for updates** action that checks GitHub
Releases when clicked. When a newer version exists, a **New version available**
link appears next to the version number and opens the release page on GitHub.
With **Settings → Advanced → Updates → Check for updates on startup** enabled
(the default), the resident app also checks once after startup and reports a
newer release through the OS notification (tray balloon on Windows,
Notification Center on macOS, notification daemon over D-Bus on Linux).
Disabling the setting skips only the startup check; the About window still
checks when you click **Check for updates**.

This release check is the application's only runtime network request. It asks
`api.github.com` for the public latest-release JSON with a standard
`IrisPick/<version>` User-Agent and sends no screenshots, OCR text, clipboard
content or telemetry. Set `IRISPICK_CHECK_UPDATES_ON_STARTUP=0` to skip the
automatic startup request; clicking **Check for updates** in About still
performs a check.

### HDR page

The HDR page exposes the full curve range: paper white 80–1000 nits, peak up
to 10000 nits (at least paper white × 1.005), exposure 0.05–8.0, knee 0.3–1.0,
shoulder softness 0.05–2.0, toe −0.5–1.0 and contrast −1.0–1.0. It also shows
a CPU-reference preview scene and manages named presets in the `tonemap`
directory. `app.json` is the default curve and cannot be deleted.

The [overlay curve panel](usage.md#hdr-and-the-tone-curve) (`H`) edits the
same values with compact ranges on HDR frames. The Settings preview and
presets remain available on SDR desktops.
In the Settings page, loading a named preset merges missing fields onto the
display defaults. Loading a curve from the overlay merges missing fields onto
the current `app.json` + environment curve. Saving `app.json` omits
`paper_white_nits` and `peak_nits` when they equal the current display's
values; saving a named preset always writes both fields explicitly.

## Runtime settings and environment variables

Boolean variables use the same `truthy` rule: `""`, `0`, `false`, `no` and
`off` (case-insensitive) mean false; any other value means true.

| Setting | Env | Default | Notes |
| --- | --- | --- | --- |
| `win_backend` | `IRISPICK_WIN_BACKEND` | `auto` | `auto` / `d3d11` / `wgpu`; CLI `--win-backend` wins; restart required |
| `language` | `IRISPICK_LANGUAGE` | `system` | `system` / `en` / `zh-CN` (locale tags such as `en-US`, `zh-Hans` and aliases like `中文` are accepted) |
| `launch_at_login` | `IRISPICK_LAUNCH_AT_LOGIN` | off | Written to the OS startup integration only when Apply is clicked |
| `check_updates_on_startup` | `IRISPICK_CHECK_UPDATES_ON_STARTUP` | on | Check the latest GitHub release after startup and notify when a newer version exists |
| `color_formats` | `IRISPICK_COLOR_FORMATS` | `rgb,#hex` | Comma list of up to eight of `rgb,bgr,hex,#hex,HEX,#HEX,hsv,hsl`, in cycle order; first slot must be valid; lowercase and uppercase hex forms are separate entries preserved across settings edits |
| `color_picker_on_alt` | `IRISPICK_COLOR_PICKER_ON_ALT` | on | Hold Alt/Option to show the pixel magnifier after a selection exists; with no selection the magnifier is shown automatically. When off, the magnifier is limited to the no-selection state |
| `magnifier_zoom` | `IRISPICK_MAGNIFIER_ZOOM` | `11` | 1–100× |
| `magnifier_grid` | `IRISPICK_MAGNIFIER_GRID` | on | Per-pixel grid |
| `magnifier_crosshair` | `IRISPICK_MAGNIFIER_CROSSHAIR` | on | Crosshair through the sample |
| `magnifier_center_box` | `IRISPICK_MAGNIFIER_CENTER_BOX` | on | Highlight the sampled pixel |
| `magnifier_selection` | `IRISPICK_MAGNIFIER_SELECTION` | on | Selection outline in the magnifier |
| `magnifier_coordinates` | `IRISPICK_MAGNIFIER_COORDINATES` | on | Pointer coordinate readout line |
| `magnifier_guide_color` | `IRISPICK_MAGNIFIER_GUIDE_COLOR` | `#FFFFFF` | `#RRGGBB` |
| `magnifier_smooth` | `IRISPICK_MAGNIFIER_SMOOTH` | off | Linear instead of nearest-neighbour sampling |
| `magnifier_hints` | `IRISPICK_MAGNIFIER_HINTS` | on | Operation hint line in the magnifier card (uses the current picker shortcuts) |
| `show_shortcut_hints` | `IRISPICK_SHOW_SHORTCUT_HINTS` | on | Shortcut help card on each screenshot; the first close asks whether to disable it, and later closes hide it for that shot only |

### Capture and performance

| Setting | Env | Default | Notes |
| --- | --- | --- | --- |
| `park_secs` | `IRISPICK_PARK_SECS` | `30` | Seconds to keep resources warm, 0–3600. Hidden overlays release large textures after 3 s. `0` releases the overlay and capture session immediately; renderer device caches still follow `wgpu_keep_gpu` / `d3d11_keep_gpu`. Linux closes the overlay window immediately and can reuse the GPU device |
| `wgpu_keep_gpu` | `IRISPICK_WGPU_KEEP_GPU` | on | wgpu only: retain device/queue for 5 min after park expiry; off keeps only the adapter for 60 s |
| `d3d11_keep_gpu` | `IRISPICK_D3D11_KEEP_GPU` | on | D3D11 only: retain the render device for 5 min after park expiry |
| `zero_copy` | `IRISPICK_ZERO_COPY` | on | Capture through a shared texture instead of CPU readback when available |
| `win_uia` | `IRISPICK_WIN_UIA` | off | Windows only: refine elements with UIA in addition to MSAA |
| `linux_elements` | `IRISPICK_LINUX_ELEMENTS` | on | Detect windows via X11 or supported Wayland compositor interfaces. GNOME Wayland needs the [IrisPick Shell extension](linux.md#window-and-control-detection) |
| `linux_atspi` | `IRISPICK_LINUX_ATSPI` | off | On Linux, refine window rectangles with AT-SPI controls. `Shift+Tab` toggles this per capture. Window-only detection leaves system accessibility settings unchanged |

`wgpu_keep_gpu` and `d3d11_keep_gpu` are backend-specific; the other backend
ignores them. Idle device cost depends on the driver; disabling them trades a
slower cold open for lower idle memory/VRAM use.

### Pin settings

| Setting | Env | Default | Notes |
| --- | --- | --- | --- |
| `pin_opacity` | `IRISPICK_PIN_OPACITY` | `1.0` | 0.1–1.0 |
| `pin_passthrough_opacity` | `IRISPICK_PIN_PASSTHROUGH_OPACITY` | `0.5` | 0.1–1.0; used while mouse passthrough is active |
| `pin_text_max_width` | `IRISPICK_PIN_TEXT_MAX_WIDTH` | `800` | Wrap width in points; `0` = unlimited (wrap to the window width instead of a configured limit) |
| `pin_long_text_confirm` | `IRISPICK_PIN_LONG_TEXT_CONFIRM` | on | Confirm before pinning text longer than 2048 characters |

### Annotation defaults

Per-tool starting styles live in `RuntimeSettings.tool_defaults` and are edited
on **Settings → Annotations**: colours, stroke widths, highlighter width, font
size/family, opacity, line style, fills, arrow heads, text outline/background,
number form/style, mosaic/blur/smoothing, eraser and spotlight options.
Numeric fields are clamped on JSON import to the annotation settings ranges.
These values have no environment-variable overrides.

## Global hotkeys

Global hotkeys are separate from overlay shortcuts and are registered with the
OS. They accept letters, digits and F1–F12 with generic modifiers.

| Setting | Env | Windows default | macOS default | Linux default |
| --- | --- | --- | --- | --- |
| `hotkey_screenshot` | `IRISPICK_HOTKEY_SCREENSHOT` | `F1` | `Option+Shift+1` | `Alt+Shift+1` |
| `hotkey_pin` | `IRISPICK_HOTKEY_PIN` | `Ctrl+2` | `Option+Shift+2` | `Alt+Shift+2` |
| `hotkey_restore` | `IRISPICK_HOTKEY_RESTORE` | `Ctrl+3` | `Option+Shift+3` | `Alt+Shift+3` |

On Linux, IrisPick registers hotkeys with X11 `GrabKey` or the Wayland
`GlobalShortcuts` portal. IrisPick retries when the portal starts late and
stops after an explicit refusal. If the portal is unavailable, configure
[compositor keybindings](linux.md#compositor-keybinding-examples).

Clicking **Clear** in the settings page unbinds an action. Environment values
must parse as a valid binding; invalid or empty values keep the previous
binding and log a warning. Duplicate bindings among the three actions are
rejected in the settings page. On macOS the Option key is displayed as
`Option`, never `Alt`. If another app owns a global hotkey, choose another
combination and restart.

## Overlay shortcuts

Overlay shortcuts (`RuntimeSettings.shot_shortcuts`) only apply while the
screenshot overlay is focused, take effect immediately after Apply, and can be
cleared. Empty values disable a binding.

Environment overrides use `IRISPICK_SHOT_<NAME>`; an empty value clears the
binding. JSON/env combinations accept generic or side-specific names:

- Generic legacy bindings (`Ctrl+Z`, `Shift`) match either side.
- Side-specific names match exactly one physical key: `LeftCtrl`, `RightShift`,
  `LeftOption`, `RightCmd`, etc.
- Stored key names are physical names such as `ControlLeft`, `ShiftRight`,
  `NumpadEnter`, `ArrowUp`. Recording supports F1–F35, letters, main-row and
  numpad digits, arrows, navigation keys, Delete/Backspace, Tab/Esc/Enter/Space,
  punctuation, media/browser keys and standalone modifiers.

| Action | Env | Default |
| --- | --- | --- |
| Select tool | `IRISPICK_SHOT_SELECT` | `1` |
| Geometry cycle (rectangle → ellipse → spotlight) | `IRISPICK_SHOT_GEOMETRY_CYCLE` | `2` |
| Direct rectangle / ellipse / spotlight | `IRISPICK_SHOT_RECT` / `IRISPICK_SHOT_ELLIPSE` / `IRISPICK_SHOT_SPOTLIGHT` | unbound |
| Arrow cycle (arrow → polyline) | `IRISPICK_SHOT_ARROW_CYCLE` | `3` |
| Direct arrow / polyline | `IRISPICK_SHOT_ARROW` / `IRISPICK_SHOT_POLYLINE` | unbound |
| Pen cycle (pen → highlighter) | `IRISPICK_SHOT_PENCIL_CYCLE` | `4` |
| Direct pen / highlighter | `IRISPICK_SHOT_PEN` / `IRISPICK_SHOT_HIGHLIGHTER` | unbound |
| Text | `IRISPICK_SHOT_TEXT` | `5` |
| Number | `IRISPICK_SHOT_NUMBER` | `6` |
| Privacy cycle (mosaic → blur) | `IRISPICK_SHOT_PRIVACY_CYCLE` | `7` |
| Direct mosaic / blur | `IRISPICK_SHOT_MOSAIC` / `IRISPICK_SHOT_BLUR` | unbound |
| Eraser | `IRISPICK_SHOT_ERASER` | `8` |
| Undo / Redo | `IRISPICK_SHOT_UNDO` / `IRISPICK_SHOT_REDO` | `Ctrl+Z` / `Ctrl+Shift+Z` |
| Clear all annotations | `IRISPICK_SHOT_CLEAR` | unbound |
| HDR curve (HDR frames only) | `IRISPICK_SHOT_HDR` | `H` |
| OCR | `IRISPICK_SHOT_OCR` | `O` |
| Pin | `IRISPICK_SHOT_PIN` | `T` |
| Copy | `IRISPICK_SHOT_COPY` | `Ctrl+C` |
| Save | `IRISPICK_SHOT_SAVE` | `Ctrl+S` |
| Quick save | `IRISPICK_SHOT_QUICK_SAVE` | `Ctrl+Shift+S` |
| Pick color | `IRISPICK_SHOT_PICK_COLOR` | `C` |
| Cycle color format | `IRISPICK_SHOT_COLOR_FORMAT` | `Shift` |
| Magnifier up / down / left / right | `IRISPICK_SHOT_PICKER_UP` / `_DOWN` / `_LEFT` / `_RIGHT` | `W` / `S` / `A` / `D` |
| Exposure down / up (HDR frames only) | `IRISPICK_SHOT_EXPOSURE_DOWN` / `IRISPICK_SHOT_EXPOSURE_UP` | `[` / `]` |
| Toggle element detection | `IRISPICK_SHOT_TOGGLE_ELEMENTS` | `Tab` |
| Window-only element detection | `IRISPICK_SHOT_WINDOW_ONLY` | `Shift+Tab` |
| Cancel / Exit | `IRISPICK_SHOT_CANCEL` | `Esc` |

`Ctrl` means `⌘` on macOS; the effective defaults are built for the current
platform. Duplicate bindings are rejected in the settings page. Wheel gestures
and double-click copy stay fixed. Multi-mode tools cycle when their digit is
pressed again; each individual mode can have an optional direct binding
(unbound by default). Tooltips and the shortcut help card are generated from
the current bindings.

## Save policy

Save policy (`SaveSettings`) is shared by the overlay and pins. Supported
formats are PNG, JPEG, WebP, BMP and GIF. JPEG quality applies only to JPEG;
WebP is lossless, BMP is lossless, GIF is 256-colour quantized, and JPEG drops
alpha.

| Setting | Env | Default | Effect |
| --- | --- | --- | --- |
| `manual_template` | `IRISPICK_SAVE_NAME_TEMPLATE` | `IrisPick_$yyyy-MM-dd_HH-mm-ss$.png` | Default file name in the manual save dialog |
| `quick_path` | `IRISPICK_SAVE_QUICK_PATH` | `%IRISPICK_PICTURES%/IrisPick_$yyyy-MM-dd_HH-mm-ss$.png` | Full path template for quick save; no dialog |
| `format` | `IRISPICK_SAVE_FORMAT` | `png` | Manual save format (overlay dialog and pins): `png` / `jpg` (`jpeg` alias) / `webp` / `bmp` / `gif`; changes retarget literal `manual_template` extensions |
| `quick_format` | `IRISPICK_SAVE_QUICK_FORMAT` | `png` | Quick save format, independent of `format`; changes retarget literal `quick_path` extensions |
| `auto_format` | `IRISPICK_SAVE_AUTO_FORMAT` | `png` | Auto-save format, independent of `format`; changes retarget literal `auto_path` extensions |
| `quality` | `IRISPICK_SAVE_QUALITY` | `100` | 0–100; JPEG only |
| `on_conflict` | `IRISPICK_SAVE_ON_CONFLICT` | `suffix` | `suffix` (`shot_1.png`, aliases `add`/`number`) or `overwrite` (alias `replace`) |
| `after` | `IRISPICK_SAVE_AFTER` | `none` | `none` / `file` / `path`; also accepts `off`, `copy_file`, `copy_path` |
| `auto_save` | `IRISPICK_SAVE_AUTO` | off | Keep an independent backup on selected screenshot actions |
| `auto_path` | `IRISPICK_SAVE_AUTO_PATH` | `%IRISPICK_PICTURES%/AutoSave/IrisPick_$yyyy-MM-dd_HH-mm-ss$.png` | Full path template for backups |
| `auto_triggers` | `IRISPICK_SAVE_AUTO_TRIGGERS` | `all` | `all`, `none`, or comma subset of `copy,pin,save,ocr` |
| `auto_cleanup_days` | `IRISPICK_SAVE_AUTO_CLEANUP_DAYS` | off | `1`–`365`; `0` or unset disables cleanup |

`IRISPICK_SAVE_FORMAT` keeps its legacy global meaning for environment
overrides: it sets all three formats before `IRISPICK_SAVE_QUICK_FORMAT` and
`IRISPICK_SAVE_AUTO_FORMAT` are applied. Settings files from older versions
without the per-path fields load with quick and auto inheriting the old
shared `format`.

### Save methods and triggers

| Method | Trigger | Destination | Notes |
| --- | --- | --- | --- |
| Manual | `Ctrl+S` / `⌘S`, toolbar **Save**, pin `Ctrl+S` / `⌘S` | System dialog | Uses the configured `format` directly; the toolbar Save corner menu (or a pin's Save as submenu) chooses a temporary format and retargets the filename suffix; a typed supported extension overrides the chosen format for that file; cancel writes nothing |
| Quick | `Ctrl+Shift+S` / `⌘⇧S`, toolbar **Quick save** | Configured quick path | Uses the configured `quick_format`; no dialog; conflict policy applies |
| Auto | copy, pin, save or OCR | Configured auto path | Uses the configured `auto_format`; fires at most once per screenshot flow even if several triggers fire; conflict policy applies |
| Copy | `Ctrl+C` / `⌘C`, `Enter`, double-click, toolbar **Copy** | Clipboard | Always PNG with alpha; triggers auto save when `copy` is enabled |

`on_conflict` applies to quick and auto saves; a path chosen in the manual
dialog is written as-is. After a successful manual or quick save (including pin
image saves), `after` optionally copies the saved file or its path; failures
are logged but do not fail the save.

Auto cleanup deletes same-extension files older than the configured days in the
backup directory, non-recursively. It does not check who created them. Use a
dedicated backup directory when enabling it.

### Templates

Templates are used by `manual_template`, `quick_path` and `auto_path`:

- `$...$` is time. Tokens: `yyyy` (or `YYYY`), `yy`, `MM`, `dd`, `HH`, `mm`,
  `ss`. These are local time with DST; append `Utc` per token for UTC
  (`$yyyyUtc-MMUtc-ddUtc_HHUtc-mmUtc-ssUtc$` or `$YYYYUtc$`). Local and UTC
  tokens can be mixed in one name.
- `%...%` is a variable; `$$` and `%%` produce literal `$` and `%`.
- Variables: `%title%`, `%process%`, `%width%`, `%height%`, `%os%`
  (`windows` / `mac` / `linux`), `%uuid%`, `%uuidv7%`, `%timestampS%`, `%timestampMS%`,
  `%COMPUTERNAME%`, `%USERNAME%`, `%MYDOCUMENTS%`, `%MYDESKTOP%`, `%ONEDRIVE%`,
  `%IRISPICK_PICTURES%`.
- Modifiers: `%title#10%` truncates to 10 characters; `%process!%` drops the
  final extension (`Editor.exe` → `Editor`); combine them as `%process!#12%`.
- Illegal file-name characters in title/process become `-`.
- Every template must be non-empty and end with the extension of its own
  format (`.png` / `.jpg` / `.webp` / `.bmp` / `.gif`): `manual_template` uses
  `format`, `quick_path` uses `quick_format`, and `auto_path` uses
  `auto_format`. Changing one format retargets only that template's literal
  extension. The Save page shows template validation errors and rejects
  invalid templates before Apply.
- `%IRISPICK_PICTURES%` uses the OS Pictures location where available: the
  Windows `FOLDERID_Pictures` Known Folder (including OneDrive redirection),
  `$XDG_PICTURES_DIR` or `user-dirs.dirs` on Linux. macOS does not override the
  platform lookup and uses `~/Pictures/IrisPick`.

## OCR and diagnostic environment variables

These are outside `RuntimeSettings` and `settings.json`:

| Variable | Default | Effect |
| --- | --- | --- |
| `IRISPICK_OCR_MODEL_DIR` | auto-discovered | Model directory containing `det.onnx`, `rec.onnx`, `dict.txt`. Discovery checks this variable, packaged locations (`ocr/ppocrv6-small` next to the executable, macOS `Contents/Resources/...`, Linux `<prefix>/share/irispick/ocr/ppocrv6-small` or `$XDG_DATA_HOME/irispick/ocr/ppocrv6-small`), then `target/ocr-models/ppocrv6-small` in the current directory or ancestors |
| `IRISPICK_OCR_THREADS` | half the logical CPUs, capped at 4 | ONNX Runtime intra-op threads, 1–64 |
| `IRISPICK_OCR_IDLE_SECS` | `60` | Drop the loaded OCR engine after this much idle time (clamped to 3600 s) |
| `IRISPICK_FORCE_SDR` | unset | Force the 8-bit SDR capture path on HDR displays |
| `IRISPICK_CONFIG_DIR` | platform app-data directory | Move settings and tonemap storage |
| `IRISPICK_SAVE_PATH` | unset | Overlay manual save writes directly to this path and skips the dialog (diagnostics/automation) |
| `IRISPICK_TONEMAP_PAPER_WHITE`, `_PEAK`, `_EXPOSURE`, `_KNEE`, `_SHOULDER`, `_TOE`, `_CONTRAST` | unset | Override curve values at capture time |
| `IRISPICK_DIFF_DUMP` | unset | Make `--annotation-probe` write `target/annotation-diff-<backend>.png` |
| `IRISPICK_LINUX_CAPTURE` | `auto` | Select the Wayland capture backend (`auto`, `ext`, `wlr`, `portal`). X11 always uses `GetImage` |
| `IRISPICK_DISABLE_GLOBAL_SHORTCUTS` | unset | Any value disables global shortcut registration on both X11 and Wayland |

Use **Settings → System → Diagnostics** to refresh or copy the report.
The [Linux report](linux.md#diagnostics) also queries the resident process
for shortcut bindings and capture results.

The complete CLI probe list is in [Diagnostics](diagnostics.md).
