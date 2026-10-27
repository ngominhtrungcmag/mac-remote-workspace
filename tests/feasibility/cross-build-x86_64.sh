#!/bin/sh
set -eu

repo_root="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
unset OPENSSL_NO_VENDOR

cargo test \
    --manifest-path "$repo_root/tests/feasibility/Cargo.toml" \
    --locked \
    --target x86_64-apple-darwin \
    --no-run \
    --features vendored-openssl

cargo check \
    --manifest-path "$repo_root/apps/desktop/src-tauri/Cargo.toml" \
    --locked \
    --target x86_64-apple-darwin \
    --features vendored-openssl
