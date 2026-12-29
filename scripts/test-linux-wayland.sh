#!/usr/bin/env bash
# Run inside a private session bus so probes cannot talk to the user's desktop.
set -euo pipefail
binary=$(realpath "${1:-target/debug/irispick}")
work=$(mktemp -d)
cleanup() {
    if [[ -n ${resident_pid:-} ]]; then kill "$resident_pid" 2>/dev/null || true; fi
    if [[ -n ${sway_pid:-} ]]; then kill "$sway_pid" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK NIRI_SOCKET HYPRLAND_INSTANCE_SIGNATURE IRISPICK_CONFIG_DIR
export XDG_RUNTIME_DIR="$work" XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland
export XDG_CONFIG_HOME="$work/config" XDG_CACHE_HOME="$work/cache"
export WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
export IRISPICK_LINUX_CAPTURE=wlr IRISPICK_DISABLE_GLOBAL_SHORTCUTS=1
printf 'xwayland disable\noutput * mode 1280x720\n' > "$work/sway.conf"
sway -c "$work/sway.conf" > "$work/sway.log" 2>&1 &
sway_pid=$!
for _ in {1..100}; do
    sockets=("$work"/wayland-* "$work"/sway-ipc.*.sock)
    if [[ -S ${sockets[0]} && -S ${sockets[-1]} ]]; then
        export WAYLAND_DISPLAY="${sockets[0]##*/}" SWAYSOCK="${sockets[-1]}"
        break
    fi
    sleep 0.1
done
if [[ -z ${SWAYSOCK:-} ]]; then
    cat "$work/sway.log" >&2
    exit 1
fi
timeout 10s swaymsg -t get_outputs
timeout 30s "$binary" --diagnostics-probe | tee "$work/diagnostics"
grep -Fx 'session: Wayland' "$work/diagnostics"
grep -F 'compositor: Sway' "$work/diagnostics"
timeout 60s "$binary" --capture-probe --repeat 3 | tee "$work/capture"
grep -F 'capture 3/3:' "$work/capture"
grep -F 'capture ok: 1280x720 ' "$work/capture"
timeout 90s "$binary" --pin-crop-probe
timeout 90s "$binary" --annotation-probe

# The daemon should serve IPC with no tray or shortcuts portal available.
timeout 60s "$binary" --daemon &
resident_pid=$!
socket="$work/irispick.sock"
for _ in {1..150}; do
    if [[ -S $socket ]] && printf 'diagnostics\n' | timeout 3s nc -N -U "$socket" | grep -F 'IRISPICK_DISABLE_GLOBAL_SHORTCUTS'; then
        break
    fi
    sleep 0.1
done
printf 'diagnostics\n' | timeout 3s nc -N -U "$socket" | grep -F 'IRISPICK_DISABLE_GLOBAL_SHORTCUTS'

# Verify a second invocation creates a pin in the daemon and that the Wayland
# hide/show cycle actually removes and remaps the surface.
wait_for_pin() {
    local expected=$1 count
    for _ in {1..100}; do
        count=$(timeout 3s swaymsg -rt get_tree | python3 -c '
import json, sys
def pins(tree):
    return (tree.get("app_id") == "io.github.irispick.IrisPick.pin") + sum(
        pins(child) for key in ("nodes", "floating_nodes") for child in tree.get(key, [])
    )
print(pins(json.load(sys.stdin)))')
        if [[ $count == "$expected" ]]; then return; fi
        sleep 0.1
    done
    echo "expected $expected pin surfaces, found $count" >&2
    exit 1
}
timeout 10s "$binary" --pin-text 'IrisPick pin test'
wait_for_pin 1
printf 'toggle-pins\n' | timeout 5s nc -N -U "$socket" | grep -Fx ok
wait_for_pin 0
printf 'toggle-pins\n' | timeout 5s nc -N -U "$socket" | grep -Fx ok
wait_for_pin 1
printf 'quit\n' | timeout 5s nc -N -U "$work/irispick.sock"
wait "$resident_pid"
resident_pid=
test ! -e "$work/irispick.sock"
