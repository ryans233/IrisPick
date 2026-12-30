#!/usr/bin/env bash
# Exercise an EWMH-managed client and the X11 root drawable inside Xvfb.
set -euo pipefail
binary=$(realpath "${1:-target/debug/irispick}")
source "$(dirname "$0")/linux-test-helpers.sh"
unset WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK NIRI_SOCKET HYPRLAND_INSTANCE_SIGNATURE
unset IRISPICK_DISABLE_GLOBAL_SHORTCUTS IRISPICK_CONFIG_DIR

# xdotool search exits on BadWindow if a window disappears while it walks the
# tree; retry transient failures until the window is present.
find_visible() {
    local name=$1 deadline=$((SECONDS + ${2:-15})) result
    while (( SECONDS < deadline )); do
        if result=$(xdotool search --onlyvisible --name "$name" 2>/dev/null) &&
            [[ -n $result ]]; then
            printf '%s\n' "$result"
            return
        fi
        sleep .05
    done
    echo "window not visible: $name" >&2
    return 1
}

# Run a second X server under the first resident's runtime directory. A pin
# requested here must reach this display even when both residents are active.
if [[ ${2:-} == --second-display ]]; then
    socket=$("$binary" --ipc-path)
    [[ $socket == "$XDG_RUNTIME_DIR/"* && $socket != "$3" && -S $3 ]]
    IRISPICK_DISABLE_GLOBAL_SHORTCUTS=1 timeout 60s "$binary" --daemon &
    resident_pid=$!
    trap 'kill "$resident_pid" 2>/dev/null || true' EXIT
    wait_for_status "$socket" 'IRISPICK_DISABLE_GLOBAL_SHORTCUTS'
    timeout 10s "$binary" --pin-text 'Second display'
    find_visible '^Text pin$' 15 >/dev/null
    send_command "$socket" quit
    wait "$resident_pid"
    trap - EXIT
    [[ ! -e $socket && -S $3 ]]
    exit 0
fi

work=$(mktemp -d)
export XDG_RUNTIME_DIR="$work" XDG_CONFIG_HOME="$work/config"
f8=$(xmodmap -pke | awk '$4 == "F8" { print $2; exit }')
[[ -n $f8 ]]
# xdotool's ctrl+shift+F8 adds Alt from the XKB VT-switch level. Hold the
# modifiers and send the F8 keycode directly so the event state is exact.
press_ctrl_shift_f8() {
    xdotool keydown Control_L keydown Shift_L key "$f8" keyup Control_L keyup Shift_L
}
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
    if xprop -root _NET_SUPPORTING_WM_CHECK | grep -F '0x' >/dev/null; then break; fi
    sleep 0.1
done
xmessage -title IrisFixture -geometry 400x200+440+260 'IrisPick test window' &
client_pid=$!
for _ in {1..100}; do
    if xprop -root _NET_CLIENT_LIST_STACKING | grep -F '0x' >/dev/null; then break; fi
    sleep 0.1
done
xprop -root _NET_CLIENT_LIST_STACKING | grep -F '0x'
timeout 20s "$binary" --diagnostics-probe | grep -Fx 'session: X11'
timeout 30s "$binary" --capture-probe --repeat 3 | tee "$work/capture"
grep -F 'capture 3/3:' "$work/capture"
grep -F 'capture ok: 1280x720 format=Bgra8Srgb stride=5120 bytes=3686400' "$work/capture"
timeout 20s "$binary" --ui-element-probe --at-x 640 --at-y 360 | grep -iF 'xmessage'
kill "$client_pid"
wait "$client_pid" || true
client_pid=
xsetroot -solid '#0000ff'
wait_for_pixel 640 360 blue

wait_for_unmap() {
    local misses=0 deadline=$((SECONDS + 15))
    while (( SECONDS < deadline )); do
        if xdotool search --onlyvisible --name "$1" >/dev/null 2>&1; then
            misses=0
        else
            misses=$((misses + 1))
            if (( misses >= 2 )); then return; fi
        fi
        sleep .05
    done
    echo "window still visible: $1" >&2
    exit 1
}

socket=$("$binary" --ipc-path)
[[ $socket == "$work/"*.sock ]]
# A lock or bind error must be observable by service managers.
expect_startup_failure() {
    local status=0
    mkdir "$1"
    timeout 20s "$binary" --daemon > "$work/error" 2>&1 || status=$?
    cat "$work/error"
    [[ $status -eq 1 ]]
    grep -F "$2" "$work/error"
    rmdir "$1"
}
expect_startup_failure "${socket%.sock}.lock" 'open resident lock'
expect_startup_failure "$socket" 'start resident IPC listener'

export IRISPICK_HOTKEY_SCREENSHOT=Ctrl+Shift+F8
export IRISPICK_HOTKEY_PIN=Ctrl+Shift+F9 IRISPICK_HOTKEY_RESTORE=Ctrl+Shift+F10
timeout 90s "$binary" --daemon &
resident_pid=$!
wait_for_status "$socket" 'X11 GrabKey 3/3'
timeout 10s "$binary" --daemon
xvfb-run -a -s '-screen 0 1280x720x24' "$0" "$binary" --second-display "$socket"
wait_for_status "$socket" 'X11 GrabKey 3/3'

# A second instance with a private socket and one conflicting shortcut must
# retain its other two bindings and leave the first instance's grab alone.
mkdir -m700 "$work/other"
other_socket=$(XDG_RUNTIME_DIR="$work/other" "$binary" --ipc-path)
[[ $other_socket == "$work/other/"* ]]
XDG_RUNTIME_DIR="$work/other" IRISPICK_HOTKEY_PIN=Ctrl+Shift+F6 IRISPICK_HOTKEY_RESTORE=Ctrl+Shift+F7 \
    timeout 60s "$binary" --daemon &
other_pid=$!
wait_for_status "$other_socket" 'X11 GrabKey 2/3'
xdotool key Caps_Lock Num_Lock
press_ctrl_shift_f8
wait_for_status "$socket" 'X11 GetImage'
find_visible '^IrisPick Overlay$' 20 >/dev/null
xdotool key Escape Caps_Lock Num_Lock
wait_for_unmap '^IrisPick Overlay$'
send_command "$other_socket" quit
wait "$other_pid"
other_pid=
send_command "$socket" quit
wait "$resident_pid"
resident_pid=

# The same bindings must be available again after shutdown.
timeout 120s "$binary" --daemon &
resident_pid=$!
wait_for_status "$socket" 'X11 GrabKey 3/3'
pin_red_image "$work/red.bmp"
pin=$(find_visible '^Pin$' 15)
timeout 5s xdotool windowactivate --sync "$pin"
wait_for_pixel 640 360 red
xdotool key 6
wait_for_pixel 640 360 cyan
send_command "$socket" toggle-pins
wait_for_unmap '^Pin$'
wait_for_pixel 640 360 blue
send_command "$socket" toggle-pins
pin=$(find_visible '^Pin$' 15)
wait_for_pixel 640 360 cyan

# The popup is larger than this pin. Cancel twice, then click its Close row.
menu_title='^IrisPick Pin Menu$'
open_menu() {
    xdotool mousemove --window "$pin" 60 50 click 3
    menu=$(find_visible "$menu_title" 5)
}
open_menu
xdotool key Escape
wait_for_unmap "$menu_title"
open_menu
xdotool mousemove 5 5 click 1
wait_for_unmap "$menu_title"
open_menu
height=$(xdotool getwindowgeometry --shell "$menu" | awk -F= '$1 == "HEIGHT" {print $2}')
xdotool mousemove --window "$menu" 30 "$((height - 18))" click 1
wait_for_unmap "$menu_title"
wait_for_unmap '^Pin$'
wait_for_pixel 640 360 blue
press_ctrl_shift_f8
find_visible '^IrisPick Overlay$' 20 >/dev/null
xdotool key Escape
wait_for_unmap '^IrisPick Overlay$'
send_command "$socket" quit
wait "$resident_pid"
resident_pid=
test ! -e "$socket"
