#!/usr/bin/env bash
# Run inside a private session bus so probes cannot talk to the user's desktop.
set -euo pipefail
binary=$(realpath "${1:-target/debug/irispick}")
source "$(dirname "$0")/linux-test-helpers.sh"
work=$(mktemp -d)
cleanup() {
    if [[ -n ${resident_pid:-} ]]; then kill "$resident_pid" 2>/dev/null || true; fi
    if [[ -n ${background_pid:-} ]]; then kill "$background_pid" 2>/dev/null || true; fi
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
swaybg -c '#0000ff' &
background_pid=$!
wait_for_pixel 640 360 blue
timeout 30s "$binary" --diagnostics-probe | tee "$work/diagnostics"
grep -Fx 'session: Wayland' "$work/diagnostics"
grep -F 'compositor: Sway' "$work/diagnostics"
timeout 60s "$binary" --capture-probe --repeat 3 | tee "$work/capture"
grep -F 'capture 3/3:' "$work/capture"
grep -F 'capture ok: 1280x720 ' "$work/capture"

# An inherited Wayland connection is consumed once. Subsequent captures in
# the same process must keep using it, even with an X11 display in the env.
python3 - "$binary" <<'PY'
import os, socket, subprocess, sys, time
from pathlib import Path

env = os.environ.copy()
path = os.path.join(env["XDG_RUNTIME_DIR"], env.pop("WAYLAND_DISPLAY"))
for display in (None, ":12345"):
    if display:
        env["DISPLAY"] = display
    with socket.socket(socket.AF_UNIX) as connection:
        connection.connect(path)
        fd = connection.fileno()
        env["WAYLAND_SOCKET"] = str(fd)
        output = subprocess.check_output(
            [sys.argv[1], "--capture-probe", "--repeat", "3"],
            pass_fds=(fd,), env=env, timeout=45, text=True,
        )
        print(output)
        if "capture 3/3:" not in output or "center (640,360) linear=(0.0000,0.0000,1.0000)" not in output:
            sys.exit("inherited Wayland socket failed to capture the Sway background")

# winit takes ownership of the inherited connection in resident mode. Check
# that the socket remains identifiable after that handoff.
with socket.socket(socket.AF_UNIX) as connection:
    connection.connect(path)
    fd = connection.fileno()
    env.update(WAYLAND_SOCKET=str(fd), RUST_LOG="irispick=debug")
    def invoke(flag):
        return subprocess.check_output([sys.argv[1], flag], env=env, pass_fds=(fd,), timeout=10, text=True).strip()
    ipc = Path(invoke("--ipc-path"))
    env["WAYLAND_DISPLAY"] = "nonexistent-wayland-display"
    if ipc.parent != Path(env["XDG_RUNTIME_DIR"]) or ipc != Path(invoke("--ipc-path")):
        sys.exit("inherited Wayland socket lost precedence")
    with subprocess.Popen([sys.argv[1], "--daemon"], env=env, pass_fds=(fd,)) as resident:
        try:
            for _ in range(200):
                if ipc.is_socket() or resident.poll() is not None:
                    break
                time.sleep(.1)
            if not ipc.is_socket():
                sys.exit("daemon did not start on the inherited connection")
            invoke("--daemon")
            reply = subprocess.check_output(["nc", "-N", "-U", str(ipc)], input=b"quit\n", timeout=5)
            if reply.strip() != b"ok" or resident.wait(timeout=10) != 0 or ipc.exists():
                sys.exit("inherited Wayland socket daemon did not exit cleanly")
        finally:
            if resident.poll() is None:
                resident.kill()
PY
timeout 90s "$binary" --pin-crop-probe
timeout 90s "$binary" --annotation-probe

# The daemon should serve IPC with no tray or shortcuts portal available.
socket=$("$binary" --ipc-path)
[[ $socket == "$work/"* ]]
timeout 120s "$binary" --daemon &
resident_pid=$!
wait_for_status "$socket" 'IRISPICK_DISABLE_GLOBAL_SHORTCUTS'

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
send_command "$socket" toggle-pins
wait_for_pin 0
send_command "$socket" toggle-pins
wait_for_pin 1
timeout 5s swaymsg '[app_id="io.github.irispick.IrisPick.pin"] kill'
wait_for_pin 0

# Verify the working image across surface recreation, including its edit.
pin_red_image "$work/red.bmp"
wait_for_pin 1
timeout 5s swaymsg '[app_id="io.github.irispick.IrisPick.pin"] focus'
wait_for_pixel 640 360 red
timeout 5s wtype -s 150 -k 6
wait_for_pixel 640 360 cyan
send_command "$socket" toggle-pins
wait_for_pin 0
wait_for_pixel 640 360 blue
send_command "$socket" toggle-pins
wait_for_pin 1
wait_for_pixel 640 360 cyan
send_command "$socket" quit
wait "$resident_pid"
resident_pid=
test ! -e "$socket"
