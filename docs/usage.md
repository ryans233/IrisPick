# Usage

IrisPick runs in the system tray (Windows and Linux) or menu bar (macOS).
It starts without a main window and waits for a hotkey or menu action.
On Linux without a tray icon, use the [resident commands](linux.md#resident-commands).

| Action | Windows | macOS 26+ | Linux |
| --- | --- | --- | --- |
| **Screenshot** | `F1` | `⌥⇧1` | `Alt+Shift+1` or run `irispick` again |
| **Pin Clipboard** | `Ctrl+2` | `⌥⇧2` | `Alt+Shift+2` |
| **Restore Last Pin** | `Ctrl+3` | `⌥⇧3` | `Alt+Shift+3` |
| **Hide/Show All Pins** | tray menu | status menu | tray menu or `toggle-pins` |
| **Settings** | tray menu | status menu | tray menu or `irispick --settings` |
| **About** / **Quit** | tray menu | status menu | tray menu or `irispick --about` / `quit` over IPC |
| Close the overlay | `Esc` | `Esc` | `Esc` |

**About** has a **Check for updates** action that fetches GitHub Releases when
clicked and adds a **New version available** link next to the version number
when a newer release exists. When **Check for updates on startup** is enabled
in settings, a newer release is also announced through the OS notification
after startup. This is the app's only runtime network request: it fetches
release metadata only and sends no local content;
`IRISPICK_CHECK_UPDATES_ON_STARTUP=0` skips the startup check. See
[Settings](settings.md#updates).

The three global hotkeys are editable in **Settings → Hotkeys**. Overlay
shortcuts are separate and apply only while the overlay is focused; see
[Keyboard shortcuts](#keyboard-shortcuts) and [Settings](settings.md).

## The overlay

The overlay covers the captured monitor at 1:1 physical pixels. IrisPick
targets the display under the cursor. Wayland desktops that lack a global
pointer query use the focused display when available, then the first detected
display. The desktop portal may ask you to choose a display. The compositor
controls how the window appears in the task switcher. Press `Esc` to close it.

### Selecting a region

- When no selection exists, element detection starts automatically (see
  [Element detection](#element-detection)). Hovering previews the window or UI
  element under the cursor; clicking confirms it as the selection. While
  nothing is selected, the wheel steps through parent/child levels and
  wheel-up expands from the element to its containers, then the whole window,
  then (on Windows) the virtual desktop.
- You can also drag to define a rectangle. With the Select tool active, drag
  inside an existing selection to move it (clamped to the captured frame),
  drag an edge handle to resize that edge, or drag outside the selection to
  grow/shrink it from the press point against the original opposite edge.
  With an annotation tool active, clicking inside the selection starts that
  annotation instead.
- With a selection active, the mouse wheel in the Select tool expands outward
  or contracts inward by 1 px per step. With no selection, the wheel steps
  parent/child preview granularity during element detection.
- Left-clicking an annotation with its own tool re-selects it for move, resize,
  rotate and style edits. The selection handles stay available while
  annotating, so annotations can extend beyond the crop.

### Copying and saving

| Action | Default |
| --- | --- |
| Copy selection and close | `Ctrl+C` / `⌘C`, `Enter`, or double-click empty canvas inside the selection (annotation tools except Text; OCR and annotation editing keep their own double-click actions) |
| Manual save and close | `Ctrl+S` / `⌘S` |
| Quick save and close | `Ctrl+Shift+S` / `⌘⇧S` |
| Copy, close, or return to tray | `Esc` / right click / `✕` when no selection is active |

Double-clicking drops a stray dot or number placed by the first click and
copies the selection. Manual save opens the system dialog directly with the
configured format and a filename pre-filled from the save template; the Save
button's corner menu (or a pin's Save as submenu) chooses a temporary format
and retargets the suffix first. A supported extension typed in the dialog still
overrides the chosen format for that file. Quick save uses the configured quick
path and format with no dialog. Auto save can keep an independent backup on
copy, pin, save or OCR; see [Settings](settings.md#save-policy).

## Tools and annotations

The toolbar groups related tools. Click a button to activate its last tool;
click the small corner indicator or right-click the button to open the variant
menu. Digit keys cycle through a group's modes, and each mode can also have a
direct shortcut in settings. Tooltips show the current bindings.

| Tool | Behavior |
| --- | --- |
| Select | Move/resize the selection; use the magnifier and color picker. |
| Rectangle / Ellipse / Spotlight | Geometry tools; the digit cycles through all three. Spotlight dims outside the selected shape and supports stroke-only mode. |
| Arrow / Polyline | Seven arrow head styles, curved arrows, inline comment text, optional double-ended arrows; polyline supports smooth curves and fill. |
| Pen / Highlighter | Freehand or rectangle highlight; line or area mode; multiply or translucent blending. |
| Text | Click to type. Bold/italic, outline stroke, background box, font family, size, pointer arrow and auto-wrap. Drag an existing text to move it; click without dragging to edit. |
| Number | Serial-number stamps with five forms and five skins; `Z`/`X` change the next counter and `A` edits the selected label. |
| Mosaic / Blur / Solid | Privacy tools with rectangle or brush modes. Drafts and reshapes render through the same GPU pass as the committed effect. |
| Eraser | Brush or rectangle eraser for annotations and masks. |
| OCR | Recognize text on the selection and enable the selectable text layer; see [OCR and QR](#ocr-and-qr). |

Annotation features:

- Undo/redo with `Ctrl+Z` / `Ctrl+Shift+Z` (`⌘Z` / `⌘⇧Z` on macOS); clear all
  annotations from the toolbar (no shortcut by default).
- Selected annotations can be moved, resized, rotated, restyled or deleted
  (`Delete` / `Backspace`). Brush, mosaic and eraser strokes remain selectable
  after commit. Arrow keys nudge the selected annotation by 2 px; hold
  `Alt`/`Option` for 0.5 px.
- Hold `Alt`/`Option` while dragging an annotation to copy it.
- Mouse wheel adjusts the active tool's width, strength or corner (or resizes
  the selection in the Select tool). `Ctrl` + wheel adjusts annotation or text
  background opacity.
- Text annotations stay editable: click an existing text without dragging to
  open the inline editor. Double-click copy is disabled for the Text tool;
  Text click-to-edit and annotation selection/editing keep their own
  double-click behavior.

## Magnifier and color picker

With no selection, the pixel magnifier is shown automatically. After making a
selection, hold `Alt`/`Option` to show it (the **Alt Color Picker** setting;
when off, the magnifier is limited to the no-selection state). The magnifier
follows the cursor and shows the sampled pixel, coordinates and color values.

| Input | Action |
| --- | --- |
| `W` / `A` / `S` / `D` | Move the sampling point one physical pixel |
| `Shift` | Cycle enabled color formats; default is `rgb`, then `#hex` |
| `C` (Select tool) | Copy the sampled color and close the overlay |
| `C` (annotation tool active) | Apply the sampled color to the active tool |

Enabled formats are chosen in **Settings → Interaction → Screenshot** from
`rgb`, `bgr`, `hex`, `#hex`, `HEX`, `#HEX`, `hsv` and `hsl`; each option
previews the copied text, and enabled formats cycle in the displayed order.
`hex` and `#hex` output lowercase digits, while `HEX` and `#HEX` output
uppercase digits; all four are distinct entries. Magnifier zoom, pixel grid,
crosshair, centre-pixel box, selection outline, coordinate readout, operation
hints (a line in the magnifier card built from the current picker shortcuts),
smooth sampling and guide color are also configurable there.

## HDR and the tone curve

When capture supplies HDR pixels, IrisPick converts them to SDR for the
overlay. All exported and copied images are 8-bit sRGB.
Default curve settings leave SDR content unchanged — desktop white stays
`#FFFFFF`. HDR capture is available on Windows and Macs whose display reports
EDR above 1.0 (verified on Apple Silicon; Intel Macs with HDR displays also
qualify), and on [compatible Wayland desktops](linux.md#capture-and-color).
On Wayland, it requires linear scRGB via direct capture or PQ/BT.2020 via
ScreenCast. X11 uses SDR capture.

For an HDR frame, press `H` (configurable) or click the sliders button to open the live
`HDR → SDR curve` panel. Every slider re-runs the same tone-map pass on the
frozen screenshot behind the panel. SDR frames hide the button and shortcut
hints and disable the curve and exposure shortcuts. Check
[Last capture](linux.md#diagnostics) on Linux to see which format arrived.

| Control | Overlay range | Meaning |
| --- | --- | --- |
| Paper white (nits) | 80–600 | HDR level mapped to SDR white; defaults to the display's SDR white |
| Peak (nits) | 200–4000 | ceiling used by the highlight shoulder |
| Exposure | 0.1–4.0 | linear gain before mapping; `[` / `]` multiply or divide by 1.125 (about 1/8 stop) |
| Highlight knee | 0.3–1.0 | where highlight roll-off starts; `1.0` = no roll-off |
| Shoulder softness | 0.05–2.0 | softness of the highlight roll-off |
| Shadow (toe) | −0.5–1.0 | encoded-domain shadow gamma below 0.25 (positive crushes, negative lifts) |
| Contrast | −1.0–1.0 | S-curve blended toward `smoothstep`; black/white endpoints stay fixed |

The math is shared by both renderers and the CPU reference:
`n = scRGB × (80 / paper_white) × exposure`, then the highlight shoulder, sRGB
encoding, shadow toe, and contrast.

Curve files live in the `tonemap` subdirectory of the
[app-data directory](settings.md#where-settings-live). On Linux the default is
`~/.config/irispick/tonemap`. `app.json` is the default curve created on first launch
and used at the start of every screenshot. `Save` writes `<name>.json`, `Load`
lists `*.json`, and `Reset` restores the app curve. From the overlay, missing
fields in a loaded curve fall back to the current `app.json` + environment
curve; the Settings page instead merges them onto the display defaults.
`app.json` omits `paper_white_nits` and `peak_nits` when they equal the
current display's values so display/HDR-setting changes keep tracking the real
white point; named presets saved from either `Save` button always write both
fields explicitly.

The **Settings → HDR** page exposes the same curve with wider slider ranges
(paper white 80–1000 nits, peak up to 10000 nits, exposure 0.05–8.0), a
built-in preview scene and named presets. `IRISPICK_FORCE_SDR=1` forces the
8-bit SDR capture path on an HDR display.

## OCR and QR

OCR runs locally with PP-OCRv6 small on ONNX Runtime (CPU). OCR itself needs
no account or network connection and nothing is uploaded. Release packages
include the pinned models under `ocr/ppocrv6-small/`. Linux packages use
`<prefix>/share/irispick/ocr/ppocrv6-small/`. Source builds fetch them with
`python scripts/fetch-ocr-models.py`.

### Running OCR

1. Make a selection.
2. Press `O` or click the **OCR** toolbar button. OCR runs on the
   annotation-free selection, renders blue boxes over recognized lines and
   opens the OCR result window.
3. The OCR tool stays active while you select text. Switching to another
   annotation tool removes the OCR boxes and result window while keeping the
   screenshot selection.

### Selecting and copying text

- Drag across blue boxes to select characters; double-click selects a word;
  triple-click selects the current line.
- Right-click inside the boxes or an active selection for **Copy** and
  **Select all**.
- The result popup and the OCR right-click menu provide copy controls for the
  selection and all recognized text.
- With OCR text selected, the first `Esc` clears the text selection. Leaving
  OCR mode via the **OCR** button, `Esc` with no text selection, or clicking
  outside the selection clears the screenshot selection and closes the result
  window.

OCR boxes and highlights are preview-only. They are never drawn into exported
or copied images.

### QR codes

After a selection is made, IrisPick scans it for QR codes on a worker thread.
Decoded codes are marked with blue dots on the preview; click a dot to open the
decoded text in the result popup. The selection is rescanned when it changes
through the drag, resize or click gestures; wheel resizing clears the current
markers until the next rescan.

## Element detection

Element detection turns the overlay into a window/control picker: move the
pointer to preview the element under it, then click to confirm it as the
selection.

- **Windows:** an `EnumWindows` snapshot with DWM visual bounds, MSAA
  `IAccessible` hit-test descent, browser retry logic and compatibility
  fallbacks for child windows and captured menus. Optional UIA refinement is
  available with `IRISPICK_WIN_UIA=1` or **Settings → Advanced → Windows UIA
  refinement**.
- **macOS:** `CGWindowListCopyWindowInfo` plus `AXUIElement` traversal.
  Accessibility permission is required; see [Platform permissions](#platform-permissions).
- **Linux** starts with window-only detection. X11 uses the EWMH window list
  or `QueryTree`. Wayland uses Niri, Hyprland, Sway or KWin interfaces,
  or the optional IrisPick Shell extension on GNOME Wayland. To select
  individual controls, enable **Settings → Advanced → Element Detection →
  Use AT-SPI controls** or press `Shift+Tab` for this capture. See the
  [Linux guide](linux.md#window-and-control-detection) for setup.
- By default detection starts as soon as the overlay opens. `Tab` toggles
  detection when there is no selection; `Shift+Tab` toggles window-only mode
  (no MSAA/child/menu refinement). With a selection active and the Rectangle or
  Ellipse tool selected, `Tab` still switches between rectangle and ellipse.
- Coordinates are physical screen pixels; right and bottom edges are exclusive.

Detection only previews an element until a click confirms it.

## Pins

Pins are borderless windows holding an image or text snippet. They stay on top
where supported. On Linux, the [window manager](linux.md#window-manager-support-matrix)
controls placement and stacking. When the pointer position is unavailable,
cursor-based actions use the monitor centre.

### Creating pins

- **Overlay Pin** (`T` or the **Pin** button): pin the current selection at its
  captured position.
- **Tray/menu Pin Clipboard** or its global hotkey: pin clipboard content,
  trying an image first, then image files, then text. Tray/menu pins are
  centred on the current monitor; hotkey-created pins are centred on the
  cursor.
- **Restore Last Pin**: reopen the last pin closed during this app session at
  the cursor (hotkey) or monitor centre (tray/menu). It is not persisted across
  app restarts.
- `--pin-file PATH`, `--pin-text TEXT` and `--pin-clipboard` start pins from
  the command line. On Linux these options forward requests to the
  [resident app](linux.md#resident-commands) if it is running.

### Pin controls

| Input | Action |
| --- | --- |
| Drag | Move the pin |
| Drag window edge | Resize the pin |
| Mouse wheel | Zoom by 10%; hold `Alt`/`Option` for 1% steps |
| Middle click | Reset zoom to 100% |
| `Ctrl` + wheel | Adjust opacity by 5% |
| `T` | Toggle always-on-top where supported. On Wayland, GNOME with the extension and KWin can confirm the change |
| `L` | Lock/unlock (locked pins ignore close, drag, resize and shortcuts) |
| `P` | Toggle mouse passthrough with its own opacity setting. Click the exit bar or compact **×** button to restore input |
| `R` (image) | Thumbnail mode: right-drag selects the visible region; `Shift` + left-drag moves the thumbnail |
| `F` (text) | Toggle ignore-formatting (monospace plain text) |
| `1`–`8`, `0` (image) | Rotate right, rotate left, flip horizontal, flip vertical, grayscale, invert, brightness +10%, brightness −10%, restore original |
| `Ctrl+C` / `⌘C` (image) | Copy the current image |
| `Ctrl+S` / `⌘S` (image) | Save the current image with a dialog |
| `Ctrl+Shift+C` / `⌘⇧C` or `Shift+C` (text) | Copy all text |
| `Esc` / double-click | Close the pin |

Image pins open at 100% (one image pixel per physical screen pixel); the window
resizes with the image as you zoom. Text pins scale their font with zoom
(clamped to 8–96 points), wrap at the configured text width (`0` = unlimited,
wrapping to the window width), and ask for confirmation before pinning more than
2048 characters (configurable).

Right-click opens a native context menu on Windows, macOS and Linux (GNOME via
the IrisPick Shell extension, Wayland via a compositor layer-shell surface and
X11 via an override-redirect popup); unsupported sessions use an in-window
fallback. The menu includes copy/save image, copy/save the original image,
thumbnail mode, brightness ±10%, restore original image, reset zoom to 100%,
copy all text / ignore formatting, pin on top, lock, mouse passthrough,
opacity ±5% and close.

## Keyboard shortcuts

All overlay shortcuts are editable in **Settings → Hotkeys** and can be cleared.
The table lists defaults; `Ctrl` means `⌘` on macOS. Wheel gestures and
double-click copy stay fixed.

### Tools and actions

| Action | Default |
| --- | --- |
| Select tool | `1` |
| Geometry tools, cycle rectangle → ellipse → spotlight | `2` |
| Direct rectangle / ellipse / spotlight | unbound |
| Arrow tools, cycle arrow → polyline | `3` |
| Direct arrow / polyline | unbound |
| Pen tools, cycle pen → highlighter | `4` |
| Direct pen / highlighter | unbound |
| Text | `5` |
| Number | `6` |
| Privacy tools, cycle mosaic → blur | `7` |
| Direct mosaic / blur | unbound |
| Eraser | `8` |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Shift+Z` |
| Clear all annotations | unbound |
| HDR curve panel (HDR frames only) | `H` |
| OCR | `O` |
| Pin | `T` |
| Copy / Save / Quick save | `Ctrl+C` / `Ctrl+S` / `Ctrl+Shift+S` |
| Cancel / Exit | `Esc` |

### Selection, picker and navigation

| Action | Default |
| --- | --- |
| Pick color (magnifier active) | `C` |
| Cycle color format | `Shift` |
| Magnifier up / down / left / right | `W` / `S` / `A` / `D` |
| Exposure down / up (HDR frames only) | `[` / `]` |
| Toggle element detection | `Tab` |
| Window-only element detection | `Shift+Tab` |
| Move selected annotation | Arrow keys (2 px; `Alt`/`Option` = 0.5 px) |
| Delete selected annotation | `Delete` / `Backspace` |
| Copy | `Enter` or `Ctrl+C` |

Shortcut recording captures physical keys directly, so it covers the full
keyboard: F1–F35, letters, main-row and numpad digits, arrows, navigation keys,
`Delete`/`Backspace`, `Tab`/`Esc`/`Enter`/`Space`, punctuation, media/browser
keys and standalone modifier keys. Left and right Shift, Ctrl, Cmd/Super and
Option/Alt are distinct both as standalone keys and as combo modifiers. Stored
names use physical key names (`ControlLeft`, `ShiftRight`, `NumpadEnter`,
`ArrowUp`); environment/JSON combinations accept `LeftCtrl+Z` or
`RightShift+Tab` and display the side explicitly. Generic legacy bindings
(`Ctrl+Z`, `Shift`) remain side-agnostic and match either side.

Global hotkeys (`HotkeySettings`) use a smaller set supported by the native
hotkey APIs (letters, digits and platform F-keys) with generic modifier
matching.

## Platform permissions

- **macOS 26+:** Screen Recording permission is required for capture;
  Accessibility permission is required for window/UI element detection. Both
  are granted per signed app identity. If a stale grant was left by an older
  ad-hoc-signed build, reset it as described in [Building](building.md#macos-bundle-and-permissions).
- **Windows:** no extra permission is needed for normal capture or element
  detection. `IRISPICK_FORCE_SDR=1` forces the 8-bit capture path; see
  [Settings](settings.md#ocr-and-diagnostic-environment-variables).
- **Linux** uses native X11 capture and hotkeys in an X11 session. On Wayland
  the desktop may ask for screen access and global shortcut approval.
  See [Linux permissions and shortcuts](linux.md#permissions-and-shortcuts).
- If a global hotkey does not respond, another app may already own the
  combination; choose a different one in **Settings → Hotkeys** and restart.
