#!/usr/bin/env bash
set -euo pipefail

# GPUI's X11 backend only starts its periodic refresh loop after the window is
# visible and unobscured. A tiny window manager makes that state deterministic
# on headless Xvfb runners and keeps the smoke test independent of compositor
# differences between hosted images.
openbox >/tmp/remote-workspace-openbox.log 2>&1 &
window_manager=$!
cleanup() {
    kill "$window_manager" 2>/dev/null || true
    wait "$window_manager" || true
}
trap cleanup EXIT
sleep 0.2
timeout 25s "$1" --smoke-replay
