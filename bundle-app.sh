#!/bin/sh
set -eu

# Canonical macOS bundle entrypoint. The product is Rust/GPUI.
exec "$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)/scripts/bundle-rust-macos.sh" "$@"
