#!/bin/sh
set -eu

# Compatibility entrypoint for the native build. The product is Rust/GPUI.
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cargo build --locked --workspace --release --manifest-path "$root/Cargo.toml"
