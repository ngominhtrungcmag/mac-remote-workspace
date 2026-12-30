#!/usr/bin/env bash
set -euo pipefail

export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
export WAYLAND_DISPLAY=workspace-ci
unset WAYLAND_SOCKET
# The nested X11 backend supplies the input seat GPUI needs on Wayland.
weston --backend=x11-backend.so --use-pixman --shell=desktop-shell.so --socket="$WAYLAND_DISPLAY" &
compositor=$!
cleanup() {
    kill "$compositor" 2>/dev/null || true
    wait "$compositor" || true
    rmdir "$XDG_RUNTIME_DIR"
}
trap cleanup EXIT
for ((attempt = 0; attempt < 50; attempt++)); do
    if [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]; then
        break
    fi
    kill -0 "$compositor"
    sleep 0.1
done
test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
env -u DISPLAY timeout 25s "$1" --smoke-replay
