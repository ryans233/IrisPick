# Linux development plan

The [Linux guide](linux.md#window-manager-support-matrix) describes current
desktop features. This plan tracks the remaining work on capture accuracy,
desktop integration and package verification. X11 targets SDR. Wayland HDR and
DMA-BUF support depend on the compositor, the driver and the captured format.

## Current implementation

The table links each change to the relevant checks. Run them on the target
system before release. Cross-compilation alone cannot verify a desktop
session or driver.

| Area | Implemented behavior | Regression coverage |
| --- | --- | --- |
| PipeWire | BGRx is offered for both shared memory and DMA-BUF. The reader checks frame flags, valid bytes and stride, uses the mapping offset and synchronizes DMA-BUF reads. | [Formats and chunks](../crates/iris-platform-linux/src/pipewire_capture.rs) and [buffer mapping](../crates/iris-platform-linux/src/capture.rs) |
| ScreenCast | Vulkan imports compatible linear and non-linear single-plane PipeWire DMA-BUFs. The GPU converts HDR and SDR. Import failure can use the original linear frame or a new CPU-readable frame in the same session. | [Modifier discovery](../crates/iris-platform-linux/src/gpu/modifiers.rs), [GPU checks](../crates/iris-platform-linux/src/gpu/tests.rs) and [zero-copy probe](linux.md#diagnostics) |
| Plasma Wayland | KWin's HDR switch is matched by connector. Diagnostics report the captured frame's dynamic range separately. Automatic capture prefers ScreenCast for GPU import and HDR outputs. CPU capture on SDR outputs tries KWin ScreenShot2 first, including Qt RGBX8888. | [Output matching](../crates/iris-platform-linux/src/display/kwin.rs), [HDR metadata](../crates/iris-platform-linux/src/display.rs) and [routing and pixel conversion](../crates/iris-platform-linux/src/capture.rs) |
| Plasma pins | KWin applies and verifies fractional window positions. Pin placement uses the anchor display, and restored pins keep their current origins. | [Mixed output coordinates](../crates/iris-platform-linux/src/display/layout.rs), [D-Bus callbacks and placement](../crates/iris-platform-linux/src/wm.rs) and [pin sampling](../crates/iris-ui/src/pin.rs) |
| Direct Wayland capture | The converter handles all eight transforms. XR24 imports get opaque alpha on the GPU. Unsupported DMA-BUF layouts fall back to shared memory. FP16 scRGB requires known sRGB primaries. | [Labelled pixel patterns](../crates/iris-platform-linux/src/capture.rs), [modifier selection](../crates/iris-platform-linux/src/gpu.rs) and [display metadata](../crates/iris-platform-linux/src/display.rs) |
| Display connections | Registry requests and output discovery have deadlines. An inherited socket is validated before startup and reused by the window and capture paths. | [Silent compositor, hotplug and descriptor tests](../crates/iris-platform-linux/src/wayland.rs) and [headless Sway](../scripts/test-linux-wayland.sh) |
| Window detection | KWin uses visible stacking order. Window regions are clipped per output. AT-SPI uses the full client or buffer origin for window coordinates and the pointer's output for screen coordinates. | [KWin snapshots](../crates/iris-platform-linux/src/wm.rs), [mixed-scale windows](../crates/iris-platform-linux/src/ui_detect.rs) and [control projection](../crates/iris-platform-linux/src/atspi_tree.rs) |
| Session lifecycle | Locks, IPC and diagnostics use the display identity. Startup errors reach the caller. Transient shortcut registration failures retry, explicit refusal stops registration, and tray shutdown can interrupt a blocked operation. | [Resident tests](../crates/iris-platform-linux/src/service.rs) and [two X11 displays](../scripts/test-linux-x11.sh) |
| Settings and login | Only an explicit refusal disables GNOME integration. Automatic preference updates preserve other stored settings. The login unit uses named displays and XDG autostart works without an installed user unit. | [Confirmation tests](../apps/irispick/src/resident.rs), [settings tests](../crates/iris-config/src/settings_file.rs) and [autostart tests](../crates/iris-platform-linux/src/startup.rs) |
| Pins and packaging | X11 maps the popup before grabbing input and sends opacity changes to the compositor. Installer checks cover special paths, desktop launch, offline OCR and native package removal. | [Xvfb](../scripts/test-linux-x11.sh), [Sway](../scripts/test-linux-wayland.sh), [archive](../scripts/test-linux-packages.sh) and [native installation](../scripts/test-linux-install.sh) |

## P1 · Release checks

1. Run the [Ubuntu workflow](../.github/workflows/ci.yml), including the
   independent clipboard test, both headless desktops and the
   [package checks](building.md#linux-packages). Compare the background,
   pinned image and inverted pixels after hiding and restoring the pin.
   Check Escape, an outside click and Close on the X11 popup. Verify that
   a second X11 display receives only its own commands.
2. On GNOME Wayland, test extension approval, refusal, cancellation, missing
   Zenity and a failed install. Compare the saved settings before and after
   each case with a temporary environment override. Check approval of a
   2,049-character text pin. Cancel a screen picker, let another request
   expire and confirm that the next screenshot can proceed.
3. On Plasma Wayland, test KWin direct capture and portal fallback. On GNOME
   and Plasma, restart the shortcut portal and tray host separately. Verify
   one action per keypress, no repeated dialog after denial and clean exit
   with a full command queue. Test startup when the portal appears late.
4. Test the packaged systemd user unit across a real logout and login.
   Repeat with XDG autostart on a desktop without that unit. Disable each
   option and confirm the app stays closed at the next login.

## P2 · Display and hardware matrix

- Run the [desktop checks](linux.md#verify-your-desktop) on composited X11,
  GNOME, Plasma, Sway, Hyprland and Niri. Include a rotated display, an
  output left of the primary, fractional scaling and a window spanning
  1× and 2× outputs. Compare off-centre crops and AT-SPI control selections.
- On GNOME and Plasma Wayland, run `irispick --zero-copy-probe` with static
  SDR and, where supported, PQ/BT.2020 content. Select a different output
  from the pointer display. Check the DRM modifier under **GPU zero-copy**
  after a resident capture. Force an unsupported import and verify CPU
  conversion without a second picker. Check same-frame conversion for
  linear buffers and same-session renegotiation for non-linear buffers.
- Check **Display mode** per connector and **Last capture** per screenshot.
  On an HDR output delivering SDR frames, confirm that the curve button,
  shortcut hints and exposure bindings are inactive. Repeat with an HDR
  frame and verify the live curve. Switch back to SDR in the same session.
- In Plasma, alternate raising two overlapping windows, then minimize the
  front window and change desktops. Check controls in Qt and GTK windows
  with client-drawn and server-drawn title bars at fractional scale.
- For direct Wayland capture, compare PNG and pin pixels using GPU import and
  shared memory. Include XR24 padding values 0 and 255, a BGRx-only source,
  a source sending a corrupt buffer before a valid frame, and an
  implicit-only modifier offer. Check SDR and linear scRGB on
  suitable hardware. Force import failure on a second GPU and verify one
  CPU retry in `--overlay` and the resident app.
- Verify opacity on a composited X11 desktop. Test AUR builds in a clean
  chroot and Nix builds with a fresh profile. Check fonts, Zenity, the app and icon
  licenses and offline OCR after installation.

Record the app revision, desktop, driver, display layout, observed backend
and frame format with every result. Mark untested combinations explicitly.
