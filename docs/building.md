# Building and packaging

## Requirements

- Rust **1.92+** (the workspace uses edition 2024; `rust-toolchain.toml`
  selects stable).
- Windows 10/11 for the Windows backend; macOS 26+ for the macOS backend.
- Linux builds need `libpipewire-0.3` development headers and `libclang` for the
   `pipewire` crate's bindgen step (`libpipewire-0.3-dev` + `libclang-dev` on
   Debian/Ubuntu, `pipewire-devel` + `clang` on Fedora, `pipewire` + `clang` on
   Arch and Nix).
- Linux element detection uses AT-SPI (`at-spi2-core`, usually installed with
  GNOME/GTK) and, on GNOME, writes the embedded Shell helper extension into the
  user's extension directory (`~/.local/share/gnome-shell/extensions/`, with a
  `pkexec`/polkit fallback for a system-wide install only when that directory
  is not writable). Other Wayland compositors work without the extension.
- Wayland portal capture (`ScreenCast`) uses native PipeWire; `gst-launch-1.0`
  with the GStreamer PipeWire plugin is only a fallback when native negotiation
  fails. Without either, the portal falls back to a one-shot `Screenshot`
  request. See [Linux & Wayland](linux.md) for the dependency list, X11
  limitations and the compositor support matrix.
- The OCR runtime is statically linked through `ort-sys`. Model weights are
  downloaded separately and are not committed to Git.

## Fetch OCR models

The app and most builds compile without models, but OCR and its model-backed
tests need the pinned files:

```sh
python scripts/fetch-ocr-models.py
python scripts/fetch-ocr-models.py --check
```

The script validates byte counts and SHA-256 entries from
`crates/iris-ocr/models.lock.json` and writes to
`target/ocr-models/ppocrv6-small` for development. Packaged builds place the
same files under `ocr/ppocrv6-small/` next to `irispick.exe` or in
`IrisPick.app/Contents/Resources/ocr/ppocrv6-small`.

## Build and test

```sh
cargo build --workspace
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

The OCR service integration test requires fetched models:

```sh
cargo test -p iris-ocr --test service -- --ignored --nocapture
cargo run -p irispick -- --ocr-probe --ocr-file PATH [--ocr-json] \
  [--ocr-model-dir PATH] [--ocr-threads N] [--ocr-repeat N]
```

Shader freshness tests require `fxc` on Windows; see
`crates/iris-d3d11/shaders/README.md`.

## Windows release build

The default workspace/app feature `wgpu-backend` keeps the optional wgpu
backend and its probes. Release packaging builds D3D11-only:

```sh
cargo build --release -p irispick --no-default-features
```

In that configuration `--hdr-probe`, `--zero-copy-probe` and the wgpu half of
`--renderer-diff` / `--annotation-probe` are unavailable; D3D11 remains the
default backend. The release workflow builds this configuration and packages
`irispick.exe` together with `ocr/ppocrv6-small`, `LICENSE`, `CREDIT.md` and
`LICENSE-tabler-icons.txt`.

## macOS bundle and permissions

macOS 26+ requires Screen Recording permission for capture and Accessibility
permission for window/UI element detection. The first capture asks for Screen
Recording; the permission can be enabled or reset in System Settings →
Privacy & Security.

TCC grants are tied to the app's code requirement. `scripts/bundle-macos.sh`
signs with the first valid code-signing identity in the keychain by default so
the requirement stays stable across rebuilds:

```sh
scripts/bundle-macos.sh
open target/IrisPick.app
```

Set `CODESIGN_IDENTITY=-` to force ad-hoc signing, or pass a specific identity
name. The app bundle carries its `Info.plist`, icon, executable, OCR models
(including `PaddleOCR-LICENSE.txt`), `LICENSE`, `CREDIT.md` and
`LICENSE-tabler-icons.txt` under `Contents/Resources/`.

If an older ad-hoc-signed build left a stale grant, reset it once:

```sh
tccutil reset ScreenCapture com.ryans233.irispick
```

Then launch the new app and allow Screen Recording when prompted.

CI uploads an ad-hoc-signed macOS `.dmg` artifact named
`IrisPick-macOS-<arch>-app`; mount it, drag `IrisPick.app` to Applications, and
open it via Finder if Gatekeeper warns. Do not run the raw
`target/debug/irispick` binary for menu-bar integration checks: it lacks the
bundle metadata and resources.

## Windows packaging note

The Windows binary uses the GUI subsystem, so launching it from Explorer does
not open a console. Running from a terminal (`cargo run` or a probe) still
shows logs.

## Linux (NixOS, Arch Linux & local) packaging

- **NixOS / Home Manager**: `flake.nix` provides `packages.<system>.irispick`
  (and `default`), `overlays.default`, and `homeManagerModules.default`
  (`services.irispick`). See [docs/linux.md](linux.md).
- **Arch Linux**: `packaging/aur/PKGBUILD` builds the release binary with
  bundled PP-OCRv6 models, `.desktop` metadata, full-color hicolor icons, and a
  user systemd unit. See [docs/linux.md](linux.md).
- **Local user install**: `scripts/install-linux.sh` builds the release binary
  and installs it with the `.desktop` entry, `io.github.irispick.IrisPick`
  hicolor icons, user systemd unit, and fetched OCR models (when present)
  under `~/.local` / `~/.config`. The icon files must be installed alongside
  the desktop entry so launchers resolve IrisPick's own icon. See
  [docs/linux.md](linux.md#local-user-install-from-a-checkout).
