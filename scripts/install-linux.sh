#!/bin/sh
# Install a release archive or a local build into the current user's XDG directories.
set -eu
cd "$(dirname "$0")"
desktop_id="io.github.irispick.IrisPick"
case "$HOME" in
    /*) ;;
    *) echo "HOME must be an absolute path" >&2; exit 1 ;;
esac
case "$HOME" in
    *[[:cntrl:]]*) echo "HOME cannot contain control characters" >&2; exit 1 ;;
esac
if ! command -v zenity >/dev/null 2>&1; then
    echo "Install zenity with your distribution's package manager for confirmation dialogs." >&2
fi

if [ -d usr ]; then
    binary=usr/bin/irispick
    desktop="usr/share/applications/$desktop_id.desktop"
    icons=usr/share/icons/hicolor
    service=usr/lib/systemd/user/irispick.service
    licenses=usr/share/licenses/irispick
    models=usr/share/irispick/ocr/ppocrv6-small
    for file in det.onnx rec.onnx dict.txt PaddleOCR-LICENSE.txt; do
        if [ ! -s "$models/$file" ]; then
            echo "incomplete IrisPick archive, missing $models/$file" >&2
            exit 1
        fi
    done
else
    cd ..
    profile="${IRISPICK_PROFILE:-release}"
    case "$profile" in
        release) cargo_args="--release" ;;
        debug) cargo_args="" ;;
        *)
            echo "IRISPICK_PROFILE must be release or debug" >&2
            exit 1
            ;;
    esac
    if [ -z "${IRISPICK_SKIP_BUILD:-}" ]; then
        # shellcheck disable=SC2086
        cargo build $cargo_args --target-dir target -p irispick
    fi
    binary="target/$profile/irispick"
    desktop="crates/iris-platform-linux/assets/$desktop_id.desktop"
    icons=crates/iris-platform-linux/assets/icons/hicolor
    service=crates/iris-platform-linux/assets/irispick.service
    licenses=.
    models=target/ocr-models/ppocrv6-small
fi

if [ ! -x "$binary" ]; then
    echo "missing executable $binary" >&2
    exit 1
fi

bin_dir="$HOME/.local/bin"
data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
config_home="${XDG_CONFIG_HOME:-$HOME/.config}"
desktop_path="$data_home/applications/$desktop_id.desktop"
unit_path="$config_home/systemd/user/irispick.service"
install -d "$bin_dir" "$data_home/applications" "$config_home/systemd/user"
install -m755 "$binary" "$bin_dir/irispick"
# GLib checks the executable before expanding %% and systemd rejects quoted
# punctuation in the program name. In those cases, keep the command constant
# and expand the quoted HOME only in the launched shell.
case "$bin_dir" in
    *[!a-zA-Z0-9_./\ -]*)
        {
            IFS= read -r desktop_exec
            IFS= read -r unit_exec
        } <<'EXEC'
Exec=/bin/sh -c "exec \\"\\$HOME/.local/bin/irispick\\""
ExecStart=:/bin/sh -c "exec \"$HOME/.local/bin/irispick\" \"$1\"" irispick --daemon
EXEC
        ;;
    *)
        desktop_exec="Exec=\"$bin_dir/irispick\""
        unit_exec="ExecStart=\"$bin_dir/irispick\" --daemon"
        ;;
esac
while IFS= read -r line; do
    case "$line" in
        Exec=irispick) printf '%s\n' "$desktop_exec" ;;
        *) printf '%s\n' "$line" ;;
    esac
done < "$desktop" > "$desktop_path"
while IFS= read -r line; do
    case "$line" in
        ExecStart=*) printf '%s\n' "$unit_exec" ;;
        *) printf '%s\n' "$line" ;;
    esac
done < "$service" > "$unit_path"
chmod 644 "$desktop_path" "$unit_path"
for size in 16 24 32 48 64 128 256 512; do
    apps="${size}x${size}/apps"
    install -d "$data_home/icons/hicolor/$apps"
    install -m644 "$icons/$apps/$desktop_id.png" "$data_home/icons/hicolor/$apps/"
done

license_dir="$data_home/licenses/irispick"
install -d "$license_dir"
install -m644 "$licenses/LICENSE" "$licenses/CREDIT.md" "$license_dir/"
if [ "$licenses" = . ]; then
    install -m644 crates/iris-fonts/assets/LICENSE-tabler-icons.txt "$license_dir/"
else
    install -m644 "$licenses/LICENSE-tabler-icons.txt" "$license_dir/"
fi

if [ -s "$models/det.onnx" ] && [ -s "$models/rec.onnx" ] && [ -s "$models/dict.txt" ]; then
    ocr_dir="$data_home/irispick/ocr/ppocrv6-small"
    install -d "$ocr_dir"
    install -m644 "$models/det.onnx" "$models/rec.onnx" "$models/dict.txt" "$ocr_dir/"
    if [ -f "$models/PaddleOCR-LICENSE.txt" ]; then
        install -m644 "$models/PaddleOCR-LICENSE.txt" "$ocr_dir/"
    else
        install -m644 crates/iris-ocr/assets/PaddleOCR-LICENSE.txt "$ocr_dir/"
    fi
    echo "installed OCR models under $ocr_dir"
else
    echo "OCR models skipped. Run python3 scripts/fetch-ocr-models.py and rerun scripts/install-linux.sh to install them." >&2
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data_home/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$data_home/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "installed $bin_dir/irispick"
echo "installed $desktop_path"
echo "installed icons under $data_home/icons/hicolor"
echo "run: systemctl --user daemon-reload && systemctl --user enable --now irispick.service"
echo "without systemd, launch $bin_dir/irispick --daemon at session start"
