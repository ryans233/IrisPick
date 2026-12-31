#!/usr/bin/env bash
# Run inside Xvfb and a private session bus. Test the dispatch performed by
# desktop launchers, including the installed Exec path and its quoting.
set -euo pipefail
binary=$1
desktop=$2
unset WAYLAND_DISPLAY WAYLAND_SOCKET IRISPICK_CONFIG_DIR
runtime=$(mktemp -d)
trap 'rm -rf "$runtime"' EXIT
export XDG_RUNTIME_DIR="$runtime" IRISPICK_DISABLE_GLOBAL_SHORTCUTS=1
export XDG_CONFIG_HOME="$runtime/config" XDG_CURRENT_DESKTOP=Openbox XDG_SESSION_TYPE=x11
socket=$("$binary" --ipc-path)
[[ $socket == "$runtime/"* && ! -e $socket ]]
timeout 15s gio launch "$desktop"
python3 - "$socket" <<'PY'
import socket, sys, time
from pathlib import Path

path = Path(sys.argv[1])
def send(line):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(3)
        client.connect(str(path))
        client.sendall(line + b"\n")
        return client.makefile("rb").readline().rstrip()

for _ in range(200):
    try:
        if path.is_socket() and b"IRISPICK_DISABLE_GLOBAL_SHORTCUTS" in send(b"diagnostics"):
            break
    except (ConnectionRefusedError, FileNotFoundError):
        pass
    time.sleep(.1)
else:
    sys.exit("desktop launch did not start the resident app")
if send(b"quit") != b"ok":
    sys.exit("desktop launch did not accept quit")
for _ in range(100):
    if not path.exists():
        break
    time.sleep(.1)
else:
    sys.exit("desktop app did not release its socket")
PY
