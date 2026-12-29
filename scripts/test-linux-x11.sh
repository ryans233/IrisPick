#!/usr/bin/env bash
# Exercise an EWMH-managed client and the X11 root drawable inside Xvfb.
set -euo pipefail
binary=$(realpath "${1:-target/debug/irispick}")
unset WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK NIRI_SOCKET HYPRLAND_INSTANCE_SIGNATURE
unset IRISPICK_DISABLE_GLOBAL_SHORTCUTS IRISPICK_CONFIG_DIR
work=$(mktemp -d)
export XDG_RUNTIME_DIR="$work" XDG_CONFIG_HOME="$work/config"
export XDG_CURRENT_DESKTOP=Openbox XDG_SESSION_TYPE=x11
cleanup() {
    for pid in "${resident_pid:-}" "${other_pid:-}" "${client_pid:-}" "$wm_pid"; do
        if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || true; fi
    done
    rm -rf "$work"
}
openbox --sm-disable &
wm_pid=$!
trap cleanup EXIT
for _ in {1..100}; do
    if xprop -root _NET_SUPPORTING_WM_CHECK | grep -q '0x'; then break; fi
    sleep 0.1
done
xmessage -title IrisFixture -geometry 400x200+440+260 'IrisPick test window' &
client_pid=$!
for _ in {1..100}; do
    if xprop -root _NET_CLIENT_LIST_STACKING | grep -q '0x'; then break; fi
    sleep 0.1
done
xprop -root _NET_CLIENT_LIST_STACKING | grep -F '0x'
timeout 20s "$binary" --diagnostics-probe | grep -Fx 'session: X11'
timeout 30s "$binary" --capture-probe --repeat 3 | grep -F 'capture ok: 1280x720 format=Bgra8Srgb stride=5120 bytes=3686400'
timeout 20s "$binary" --ui-element-probe --at-x 640 --at-y 360 | grep -iF 'xmessage'

wait_for_status() {
    local socket=$1 expected=$2 report=
    for _ in {1..150}; do
        if [[ -S $socket ]] && report=$(printf 'diagnostics\n' | timeout 3s nc -N -U "$socket") &&
            [[ $report == *"$expected"* ]]; then
            echo "$report"
            return
        fi
        sleep 0.1
    done
    echo "missing $expected in $report" >&2
    exit 1
}

export IRISPICK_HOTKEY_SCREENSHOT=Ctrl+Shift+F8
export IRISPICK_HOTKEY_PIN=Ctrl+Shift+F9 IRISPICK_HOTKEY_RESTORE=Ctrl+Shift+F10
timeout 90s "$binary" --daemon &
resident_pid=$!
wait_for_status "$work/irispick.sock" 'X11 GrabKey 3/3'

# A second instance with a private socket and one conflicting shortcut must
# retain its other two bindings and leave the first instance's grab alone.
mkdir -m700 "$work/other"
XDG_RUNTIME_DIR="$work/other" IRISPICK_HOTKEY_PIN=Ctrl+Shift+F6 IRISPICK_HOTKEY_RESTORE=Ctrl+Shift+F7 \
    timeout 60s "$binary" --daemon &
other_pid=$!
wait_for_status "$work/other/irispick.sock" 'X11 GrabKey 2/3'
xdotool key Caps_Lock Num_Lock ctrl+shift+F8
wait_for_status "$work/irispick.sock" 'X11 GetImage'
timeout 20s xdotool search --sync --onlyvisible --name '^IrisPick Overlay$'
xdotool key Escape
printf 'quit\n' | timeout 5s nc -N -U "$work/other/irispick.sock"
wait "$other_pid"
other_pid=
printf 'quit\n' | timeout 5s nc -N -U "$work/irispick.sock"
wait "$resident_pid"
resident_pid=

# The same bindings must be available again after shutdown.
timeout 30s "$binary" --daemon &
resident_pid=$!
wait_for_status "$work/irispick.sock" 'X11 GrabKey 3/3'
printf 'quit\n' | timeout 5s nc -N -U "$work/irispick.sock"
wait "$resident_pid"
resident_pid=
