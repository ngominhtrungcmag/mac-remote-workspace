# Desktop bootstrap (Task 00)

This is a Tauri 2 / React 19 shell, not the MVP. No product IPC commands, inventory, terminal, or SFTP UI are implemented.

Run these commands from the repository root. Use the Node version in `.node-version`, pnpm selected by `packageManager`, and Rust from `rust-toolchain.toml`. macOS requires Xcode command-line tools.

```sh
pnpm install --frozen-lockfile
pnpm typecheck
pnpm lint
pnpm test
pnpm build
pnpm dev
```

`pnpm typecheck` includes the reconstructed IPC contract; `pnpm test` includes the SQL/traceability checks and renderer smoke test. Dependency lifecycle scripts are disabled; the lockfile must satisfy the strict 24-hour release-age policy.

```sh
cargo fmt --manifest-path apps/desktop/src-tauri/Cargo.toml -- --check
scripts/with-fixed-openssl.sh cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --locked --all-targets -- -D warnings
scripts/with-fixed-openssl.sh cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --locked
pnpm build:desktop
```

`pnpm dev` and root `pnpm tauri ...` use the pinned OpenSSL setup automatically. Rust commands that compile crates use `scripts/with-fixed-openssl.sh`; `cargo fmt` does not build crates. `build:desktop` creates a local `.app` at `target/openssl-cargo-<rust-target>/<rust-target>/release/bundle/macos/Mac Remote Workspace.app`. It does not sign with Developer ID or notarize.

The separate feasibility harness is exercised with:

```sh
tests/integration/ssh-sftp/run-local.sh
scripts/with-fixed-openssl.sh cargo run --manifest-path tests/feasibility/Cargo.toml --locked --bin keychain_probe
```

The fixture starts an unprivileged loopback OpenSSH service using temporary keys/data, then cleans up. It runs as the current account without chroot and must only run trusted fixture code. It requires a user-owned macOS `TMPDIR` and never uses production credentials. The Keychain probe accesses only its unique canary item, deletes it, and prints no canary value. OS permission prompts must remain under user control.

The schema and IPC annexes are reconstructed requirements baselines, not production migrations or implemented handlers. See `docs/adr/` for decisions and open feasibility limits. Signing/notarization, Intel/oldest-macOS support, and clean-machine Gatekeeper checks require separate evidence before beta acceptance.
