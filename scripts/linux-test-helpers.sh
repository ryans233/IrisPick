#!/usr/bin/env bash
# Helpers for the private Xvfb and Sway sessions.
: "${binary:?set binary before loading this file}"
export IRISPICK_LANGUAGE=en-US IRISPICK_PIN_OPACITY=1 LC_ALL=C.UTF-8

pin_red_image() {
    # A 24-bit BMP has BGR bytes and rows padded to four-byte boundaries.
    python3 - "$1" <<'PY'
import struct, sys

w, h = 160, 96
pixels = b"\x00\x00\xff" * w * h
with open(sys.argv[1], "wb") as image:
    image.write(struct.pack("<2sIHHI", b"BM", 54 + len(pixels), 0, 0, 54))
    image.write(struct.pack("<IiiHHIIiiII", 40, w, h, 1, 24, 0, len(pixels), 0, 0, 0, 0))
    image.write(pixels)
PY
    timeout 10s "$binary" --pin-file "$1"
}

wait_for_pixel() {
    local x=$1 y=$2 rgb report deadline=$((SECONDS + 15))
    case $3 in
        blue) rgb=0.0000,0.0000,1.0000 ;;
        red)  rgb=1.0000,0.0000,0.0000 ;;
        cyan) rgb=0.0000,1.0000,1.0000 ;;
        *) return 1 ;;
    esac
    # Wait for presentation. Compare captured linear values before tone mapping.
    while true; do
        report=$(timeout 10s "$binary" --capture-probe --at-x "$x" --at-y "$y" --repeat 1)
        if grep -F "center ($x,$y) linear=($rgb)" <<< "$report"; then return; fi
        if (( SECONDS >= deadline )); then
            echo "expected $3 at ($x,$y), got $report" >&2
            exit 1
        fi
        sleep .2
    done
}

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

send_command() {
    printf '%s\n' "$2" | timeout 5s nc -N -U "$1" | grep -Fx ok
}
