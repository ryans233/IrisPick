# Building and packaging

## Requirements

- Rust **1.92+** (the workspace uses edition 2024; `rust-toolchain.toml`
  selects stable).
- Windows 10/11 for the Windows backend; macOS 26+ for the macOS backend.
- Linux builds need `libpipewire-0.3` development headers and `libclang` for the
   `pipewire` crate's bindgen step (`libpipewire-0.3-dev` + `libclang-dev` on
   Debian/Ubuntu, `pipewire-devel` + `clang` on Fedora, `pipewire` + `clang` on
   Arch and Nix).
- Install `zenity` for GNOME setup and long-text pin confirmations. The
  native Linux packages declare it as a runtime dependency.
- Linux element detection defaults to windows. Optional control detection
  uses AT-SPI (`at-spi2-core`) and is off by default. X11 reads the EWMH
  stacking order with a QueryTree fallback. Only GNOME Wayland asks to
  install the embedded Shell helper for window detection. After consent the
  helper goes into the user's extension directory
  (`~/.local/share/gnome-shell/extensions/` by default). A `pkexec`/polkit
  fallback offers system-wide installation if that directory is unwritable.
- Wayland portal capture (`ScreenCast`) uses native PipeWire; `gst-launch-1.0`
  with the GStreamer PipeWire plugin is only a fallback when native negotiation
  fails. Without either, the portal falls back to a one-shot `Screenshot`
  request. Native X11 sessions use RandR and GetImage for SDR capture.
  See the [Linux guide](linux.md) for the compositor support matrix.
- The OCR runtime is statically linked through `ort-sys` in default builds.
  Model weights are downloaded separately and are not committed to Git; the
  Nix package sets `ORT_PREFER_DYNAMIC_LINK=1` and links the Nixpkgs
  `onnxruntime` instead.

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
same files under `ocr/ppocrv6-small/` next to `irispick.exe`, in
`IrisPick.app/Contents/Resources/ocr/ppocrv6-small` or under
`<prefix>/share/irispick/ocr/ppocrv6-small` on Linux.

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
name. The app bundle layout puts `Info.plist` at `Contents/Info.plist` and the
executable at `Contents/MacOS/irispick`. Its icon, OCR models
(`Contents/Resources/ocr/ppocrv6-small/`, including
`PaddleOCR-LICENSE.txt`), `LICENSE`, `CREDIT.md` and
`LICENSE-tabler-icons.txt` live under `Contents/Resources/`.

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

Release builds use the Windows GUI subsystem, so launching them from Explorer
does not open a console. Debug builds (`cargo run` or probes) keep the console
and print logs from a terminal; redirect stdout/stderr if you need probe
output from a release binary.

## Linux packages

The Linux release jobs run on Ubuntu 24.04 and Ubuntu 24.04 arm and produce
`x86_64` and `aarch64` `.tar.gz`, `.deb` and `.rpm` packages. Each contains the
default wgpu build, pinned OCR models, license files, desktop entry, icons and
a systemd user unit. The host provides PipeWire, Vulkan drivers, Zenity, fonts
and a Wayland or X11 desktop session. The archive uses the same system
libraries as the native packages. `scripts/package-linux.sh` detects the
executable architecture; the test scripts take an optional second argument
(`x86_64` or `aarch64`) and default to `uname -m`.

For a user install, extract the archive and run `./install-linux.sh` in the
extracted directory. The installer copies resources to the user's XDG paths
and installs `~/.local/bin/irispick`. No Rust toolchain or model download is
needed. On systems using systemd, run `systemctl --user daemon-reload` and
`systemctl --user enable --now irispick.service` to start it at login.

Reproduce the release checks on an x86_64 or aarch64 Ubuntu builder with the
dependencies listed in [scripts/ci-linux-deps.sh](../scripts/ci-linux-deps.sh).
Run as a regular user. The version is read from `Cargo.toml`.

```sh
VERSION="v$(sed -n '/^\[workspace.package\]/,/^\[/p' Cargo.toml | sed -n 's/^version = "\(.*\)"/\1/p')"
cargo build --locked --release -p irispick
python3 scripts/fetch-ocr-models.py
cargo test --locked -p iris-ocr --test service -- --ignored --nocapture
scripts/package-linux.sh "$VERSION"
scripts/test-linux-packages.sh "$VERSION" "$(uname -m)"
scripts/test-linux-install.sh "$VERSION" "$(uname -m)"
```

The packages land in `target/linux-dist/`. Verification extracts all three
formats, installs the archive into a temporary home, validates desktop files and
the installed user unit, and recognizes the test image from outside the source
tree. It checks the exact model path to catch accidental use of the development
cache. The desktop checks use Sway with `swaybg` and `wtype`, and Xvfb
with Openbox. Both compare known pixels before and after editing, hiding
and restoring a pin. Sway additionally checks an inherited Wayland socket.
X11 exercises window detection, lock keys, shortcut conflicts, menu
selection, startup failures and two displays sharing a runtime directory.
The separate Xvfb clipboard test checks ownership after overlay cleanup.

The [installation test](../scripts/test-linux-install.sh) needs Docker
BuildKit. It installs the deb on the Ubuntu builder's release and the rpm
on Fedora 44 using the distribution package managers. The containers
check desktop launch and offline OCR, enable and disable the user unit
globally inside the container, then remove the package. A real graphical
login, portal permissions, mixed-DPI displays and HDR require desktop tests.

The [Linux verification matrix](linux-verification.md) lists automated coverage
and the remaining desktop, hardware and packaging checks.

### Flatpak

The manifest is `packaging/flatpak/io.github.irispick.IrisPick.yml`. It builds
PipeWire and the application against `org.freedesktop.Platform//26.08` with the
`rust-stable` and `llvm22` SDK extensions; the app links against the bundled
PipeWire client and bundles the pinned OCR models. `cargo-sources.json` in the
same directory vendors the workspace crates for offline builds. Regenerate it
after changing `Cargo.lock` with
[`flatpak-cargo-generator.py`](https://github.com/flatpak/flatpak-builder-tools/tree/master/cargo):

```sh
python3 flatpak-cargo-generator.py Cargo.lock \
    -o packaging/flatpak/cargo-sources.json
```

Build and smoke-test the sandboxed app on Ubuntu with `flatpak` and
`flatpak-builder` (the workflow installs the matching runtime and SDK):

```sh
scripts/test-flatpak.sh
```

The script builds and installs the Flatpak, checks the exported desktop entry,
metainfo and OCR files, runs the offline OCR probe and runs the headless
diagnostics probe inside the sandbox. The manifest uses a local `dir` source;
for a Flathub submission replace it with a git source pinned to the release
commit.

### Additional Linux install options

- **NixOS / Home Manager**: `flake.nix` provides `packages.<system>.irispick`
  (and `default`), `overlays.default`, and `homeManagerModules.default`
  (`services.irispick`). See [docs/linux.md](linux.md).
- **Flatpak**: `packaging/flatpak/io.github.irispick.IrisPick.yml` builds the
  sandboxed app with bundled PP-OCRv6 models, `.desktop` metadata, AppStream
  metainfo, full-color hicolor icons, and Flatpak-aware login startup, IPC and
  GNOME extension paths. See [docs/linux.md](linux.md#flatpak).
- **Arch Linux**: `packaging/aur/irispick/PKGBUILD` builds a tagged release
  and `packaging/aur/irispick-git/PKGBUILD` builds the current checkout, both
  with bundled PP-OCRv6 models, `.desktop` metadata, full-color hicolor icons,
  and a user systemd unit. See [docs/linux.md](linux.md).
- **Local user install**: `scripts/install-linux.sh` builds the release binary
  and installs it with the `.desktop` entry, `io.github.irispick.IrisPick`
  hicolor icons, user systemd unit, and fetched OCR models (when present)
  under `~/.local` / `~/.config`. A missing model cache prints a warning.
  Run `python3 scripts/fetch-ocr-models.py` and repeat the install to add OCR.
  The icon files must be installed alongside
  the desktop entry so launchers resolve IrisPick's own icon. See
  [docs/linux.md](linux.md#local-user-install-from-a-checkout).
