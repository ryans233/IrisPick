# Linux verification matrix

The [Linux guide](linux.md) documents supported behavior. This page tracks how
each path is verified: what runs automatically in CI, what needs a real desktop
session or up-to-date GPU driver, and which combinations remain to be checked.
Cross-compilation alone does not verify a desktop session, compositor or
DMA-BUF import.

## Automated coverage

| Area | Implemented behavior | Regression coverage |
| --- | --- | --- |
| PipeWire | BGRx is offered for both shared memory and DMA-BUF. The reader checks frame flags, valid bytes and stride, uses the mapping offset and synchronizes DMA-BUF reads. | [Formats and chunks](../crates/iris-platform-linux/src/pipewire_capture.rs) and [buffer helpers](../crates/iris-platform-linux/src/capture/buffers.rs) |
| ScreenCast | Vulkan imports compatible linear and non-linear single-plane PipeWire DMA-BUFs. The GPU converts HDR and SDR. Import failure can use the original linear frame or a new CPU-readable frame in the same session. | [Modifier discovery](../crates/iris-platform-linux/src/gpu/modifiers.rs), [GPU checks](../crates/iris-platform-linux/src/gpu/tests.rs), [portal capture](../crates/iris-platform-linux/src/capture/portal.rs) and the [zero-copy probe](linux.md#diagnostics) |
| Plasma Wayland | KWin's HDR switch is matched by connector. Diagnostics report the captured frame's dynamic range separately. Automatic capture prefers ScreenCast for GPU import and HDR outputs. CPU capture on SDR outputs tries KWin ScreenShot2 first, including Qt RGBX8888. | [Output matching](../crates/iris-platform-linux/src/display/kwin.rs), [HDR metadata](../crates/iris-platform-linux/src/display.rs) and [routing and pixel conversion](../crates/iris-platform-linux/src/capture/kwin.rs) |
| Plasma pins | KWin applies and verifies fractional window positions. Pin placement uses the anchor display, and restored pins keep their current origins. | [Mixed output coordinates](../crates/iris-platform-linux/src/display/layout.rs), [placement](../crates/iris-platform-linux/src/wm/pins.rs), [scripting bridge](../crates/iris-platform-linux/src/wm/kwin.rs) and [pin sampling](../crates/iris-ui/src/pin.rs) |
| Direct Wayland capture | The converter handles all eight transforms. XR24 imports get opaque alpha on the GPU. Unsupported DMA-BUF layouts fall back to shared memory. FP16 scRGB requires known sRGB primaries. | [Direct protocols](../crates/iris-platform-linux/src/capture/wayland_direct.rs), [pixel conversion](../crates/iris-platform-linux/src/capture/buffers.rs), [modifier selection](../crates/iris-platform-linux/src/gpu.rs) and [display metadata](../crates/iris-platform-linux/src/display.rs) |
| Display connections | Registry requests and output discovery have deadlines. An inherited socket is validated before startup and reused by the window and capture paths. | [Wayland connection tests](../crates/iris-platform-linux/src/wayland.rs) and [headless Sway](../scripts/test-linux-wayland.sh) |
| Window detection | KWin uses visible stacking order. Window regions are clipped per output. AT-SPI uses the full client or buffer origin for window coordinates and the pointer's output for screen coordinates. | [KWin snapshots](../crates/iris-platform-linux/src/wm/kwin.rs), [mixed-scale windows](../crates/iris-platform-linux/src/ui_detect.rs) and [control projection](../crates/iris-platform-linux/src/atspi_tree.rs) |
| Session lifecycle | Locks, IPC and diagnostics use the display identity. Startup errors reach the caller. Transient shortcut registration failures retry, explicit refusal stops registration, and tray shutdown can interrupt a blocked operation. | [Service module](../crates/iris-platform-linux/src/service/mod.rs), [IPC](../crates/iris-platform-linux/src/service/ipc.rs), [shortcuts](../crates/iris-platform-linux/src/service/shortcuts.rs) and [two X11 displays](../scripts/test-linux-x11.sh) |
| Settings and login | Only an explicit refusal disables GNOME integration. Automatic preference updates preserve other stored settings. The login unit uses named displays and XDG autostart works without an installed user unit. | [Element setup flow](../crates/iris-platform-linux/src/element_setup.rs), [resident tests](../apps/irispick/src/resident.rs), [settings tests](../crates/iris-config/src/settings_file.rs) and [autostart tests](../crates/iris-platform-linux/src/startup.rs) |
| Pins and packaging | X11 maps the popup before grabbing input and sends opacity changes to the compositor. Installer checks cover special paths, desktop launch, offline OCR and native package removal. Release artifacts and install containers cover `x86_64` and `aarch64`. | [Xvfb](../scripts/test-linux-x11.sh), [Sway](../scripts/test-linux-wayland.sh), [archive](../scripts/test-linux-packages.sh) and [native installation](../scripts/test-linux-install.sh) |
| Flatpak | Sandboxed startup uses host autostart and user GNOME extension paths, shared app runtime IPC, and the manifest's D-Bus and filesystem permissions. | [Flatpak smoke test](../scripts/test-flatpak.sh) |

The Ubuntu workflow runs formatting, clippy, workspace tests, the
`--no-default-features` check, the ignored X11 clipboard test, OCR model
verification, package smoke tests and native install/remove checks in clean
containers; the release workflow repeats the package checks on `x86_64` and
`aarch64`. A separate Flatpak workflow job builds the manifest and runs the
sandboxed OCR and diagnostics probes. The GPU parity tests in `gpu/tests.rs`
need a Vulkan device with DMA-BUF import and export support and are marked
`#[ignore]`.

## Hardware and desktop checks

Run these on the target system and record the app revision, desktop, driver,
display layout, observed backend and frame format. Mark untested combinations
explicitly.

```sh
# Formatting, build and unit checks available on any Linux checkout
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check -p irispick --no-default-features

# Hardware-dependent GPU import checks (Vulkan with DMA-BUF import/export)
cargo test -p iris-platform-linux --lib -- --ignored

# X11 clipboard ownership after overlay cleanup
unset WAYLAND_DISPLAY WAYLAND_SOCKET
runtime=$(mktemp -d)
XDG_RUNTIME_DIR="$runtime" IRISPICK_DISABLE_GLOBAL_SHORTCUTS=1 \
  dbus-run-session -- xvfb-run -a \
  cargo test --locked -p iris-platform-linux --test x11_clipboard -- --ignored
```

### Desktop session flow

1. Run the Ubuntu workflow and compare the background, pinned image and
   inverted pixels after hiding and restoring a pin. Check Escape, an outside
   click and Close on the X11 popup. Verify that a second X11 display receives
   only its own commands.
2. On GNOME Wayland, test extension approval, refusal, cancellation, missing
   Zenity and a failed install. Compare the saved settings before and after
   each case with a temporary environment override. Check approval of a
   2,049-character text pin. Cancel a screen picker, let another request expire
   and confirm that the next screenshot can proceed. Verify that leaving
   control mode or parking the overlay releases AT-SPI until controls are
   requested again.
3. On Plasma Wayland, test KWin direct capture and portal fallback. On GNOME
   and Plasma, restart the shortcut portal and tray host separately. Verify one
   action per keypress, no repeated dialog after denial and clean exit with a
   full command queue. Test startup when the portal appears late.
4. Test the packaged systemd user unit across a real logout and login. Repeat
   with XDG autostart on a desktop without that unit. Disable each option and
   confirm the app stays closed at the next login.

### Display and hardware matrix

- Run the [desktop checks](linux.md#verify-your-desktop) on composited X11,
  GNOME, Plasma, Sway, Hyprland and Niri. Include a rotated display, an output
  left of the primary, fractional scaling and a window spanning 1× and 2×
  outputs. Compare off-centre crops and AT-SPI control selections.
- On GNOME and Plasma Wayland, run `irispick --zero-copy-probe` with static SDR
  and, where supported, PQ/BT.2020 content. Select a different output from the
  pointer display. Check the DRM modifier under **GPU zero-copy** after a
  resident capture. Force an unsupported import and verify CPU conversion
  without a second picker. Check same-frame conversion for linear buffers and
  same-session renegotiation for non-linear buffers.
- Check **Display mode** per connector and **Last capture** per screenshot. On
  an HDR output delivering SDR frames, confirm that the curve button, shortcut
  hints and exposure bindings are inactive. Repeat with an HDR frame and
  verify the live curve. Switch back to SDR in the same session.
- In Plasma, alternate raising two overlapping windows, then minimize the front
  window and change desktops. Check controls in Qt and GTK windows with
  client-drawn and server-drawn title bars at fractional scale.
- For direct Wayland capture, compare PNG and pin pixels using GPU import and
  shared memory. Include XR24 padding values 0 and 255, a BGRx-only source, a
  source sending a corrupt buffer before a valid frame, and an implicit-only
  modifier offer. Check SDR and linear scRGB on suitable hardware. Force import
  failure on a second GPU and verify one CPU retry in `--overlay` and the
  resident app.
- Verify opacity on a composited X11 desktop. Test AUR builds in a clean chroot,
  Nix builds with a fresh profile, and the Flatpak on real GNOME and Plasma
  sessions. Check fonts, Zenity, the app and icon licenses and offline OCR
  after installation. For Flatpak, check portal ScreenCast and GlobalShortcuts
  approvals, GNOME user-extension install and enable, KWin window detection,
  AT-SPI controls, tray registration, launch-at-login and quick-save paths.
