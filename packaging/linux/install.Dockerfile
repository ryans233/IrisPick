# syntax=docker/dockerfile:1
ARG BASE=ubuntu:24.04
FROM ${BASE}
ARG FORMAT=deb
COPY irispick.${FORMAT} synthetic_ui.png /tmp/

# Install the application before the desktop test tools so that the extra
# dependencies cannot mask a missing library. Load packaged OCR data offline.
RUN if [ "$FORMAT" = deb ]; then \
        apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends /tmp/irispick.deb; \
    else \
        dnf install -y --setopt=install_weak_deps=False /tmp/irispick.rpm; \
    fi
RUN --network=none set -eu; \
    command -v zenity; \
    timeout 90s irispick --ocr-probe --ocr-file /tmp/synthetic_ui.png > /tmp/probe; \
    grep -Fx 'model_dir: /usr/share/irispick/ocr/ppocrv6-small' /tmp/probe; \
    grep -E '^  [0-9.]+ +chars=.*IrisPick' /tmp/probe; \
    grep -E '^  [0-9.]+ +chars=.*今天天气很好' /tmp/probe

RUN if [ "$FORMAT" = deb ]; then \
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            systemd dbus-daemon libglib2.0-bin xvfb python3; \
    else \
        dnf install -y --setopt=install_weak_deps=False \
            /usr/bin/systemctl /usr/bin/dbus-run-session /usr/bin/gio /usr/bin/Xvfb python3; \
    fi

# Check the login symlink without requiring a service manager as container PID 1.
RUN --network=none set -eu; \
    systemctl --global enable irispick.service; \
    test -L /etc/systemd/user/graphical-session.target.wants/irispick.service; \
    systemctl --global disable irispick.service; \
    test ! -L /etc/systemd/user/graphical-session.target.wants/irispick.service

COPY test-linux-desktop.sh /tmp/
RUN --network=none dbus-run-session -- bash -ec '\
    Xvfb -displayfd 1 -nolisten tcp -screen 0 1280x720x24 > /tmp/display & \
    trap "kill $!" EXIT; \
    for i in {1..100}; do if test -s /tmp/display; then break; fi; sleep .1; done; \
    test -s /tmp/display; \
    export DISPLAY=:$(cat /tmp/display); \
    bash /tmp/test-linux-desktop.sh /usr/bin/irispick /usr/share/applications/io.github.irispick.IrisPick.desktop'

RUN --network=none set -eu; \
    if [ "$FORMAT" = deb ]; then \
        apt-get -y purge irispick; \
    else \
        dnf -y --cacheonly remove irispick; \
    fi; \
    test ! -e /usr/bin/irispick; \
    test ! -e /usr/share/irispick/ocr/ppocrv6-small/det.onnx; \
    test ! -e /usr/share/applications/io.github.irispick.IrisPick.desktop; \
    test ! -e /usr/lib/systemd/user/irispick.service
