# x86_64 SSH/SFTP harness cross-build

This is a compile-only check for the existing SSH/SFTP feasibility harness. It does not run the produced binaries or establish Intel hardware compatibility.

## Reproduce

On macOS with Xcode command-line tools and the Rust target installed, run from the repository root:

```sh
tests/feasibility/cross-build-x86_64.sh
```

The script also works when invoked by its absolute path from another working directory.

The script runs:

```sh
cargo test --manifest-path tests/feasibility/Cargo.toml --locked \
  --target x86_64-apple-darwin --no-run --features vendored-openssl
```

If the target is absent, install it into the active Rust toolchain with `rustup target add x86_64-apple-darwin`. Cross-building also needs a target-capable C compiler, Perl, and Make; Xcode supplies the compiler and macOS SDK used in the recorded run.

## Why the feature is opt-in

The original x86_64 `--no-run` build stopped in `openssl-sys`: `pkg-config` had no x86_64 OpenSSL SDK/sysroot. The feasibility crate now exposes `vendored-openssl`, which forwards to `ssh2` 0.9.6's `vendored-openssl` feature; that feature enables the vendored OpenSSL path in `libssh2-sys` and `openssl-sys`. Cargo's feature unification carries the dependency feature through the graph ([Cargo feature reference](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification), [ssh2 0.9.6 crate documentation](https://docs.rs/crate/ssh2/0.9.6)).

The default feature set remains unchanged. Only this explicit cross-build command uses vendored OpenSSL, so the normal arm64 harness continues to use its existing OpenSSL discovery path. The script unsets `OPENSSL_NO_VENDOR` in its own process because that variable can override the vendored feature.

## Locked native dependency and consequences

`tests/feasibility/Cargo.lock` pins `ssh2` 0.9.6, `libssh2-sys` 0.3.3, `openssl-sys` 0.9.117, `openssl-src` 300.6.1+3.6.3, `rusqlite` 0.40.1, and `libsqlite3-sys` 0.38.1. The bundled SQLite source is 3.53.2. The opt-in cross-build still builds OpenSSL 3.6.3 from source and statically links it into the harness; that source predates upstream security fixes in 3.6.5, and no compatible published `openssl-src` 3.6.5 package is available in the checked crates.io index. The cross-build is compile evidence only, not OpenSSL security clearance. OpenSSL 3.0 and later use Apache-2.0 ([OpenSSL license](https://openssl-library.org/source/license/index.html)); any future distributed binary that enables this feature must include the corresponding third-party license notice and dependency inventory.

Vendoring avoids a machine-wide OpenSSL installation or target-specific `pkg-config` setup, at the cost of compiling and carrying a pinned native OpenSSL copy. C compiler, Perl, Make, and the target SDK remain build prerequisites; OpenSSL security updates require a reviewed lockfile update and rebuild. This evaluation does not change the desktop app's Cargo manifest or lockfile, choose the product's project license, or constitute a complete third-party license audit.

## Native security dependency follow-up (2026-10-27)

The SQLite upgrade to `rusqlite` 0.40.1 / `libsqlite3-sys` 0.38.1 is the smallest published compatible pair checked here that bundles SQLite 3.53.2. The exact downloaded `sqlite3.h`/`sqlite3.c` report source ID `2026-06-03 19:12:13 d6e03d8c777cfa2d35e3b60d8ec3e0187f3e9f99d8e2ee9cac695fd6fcdf1a24`; SQLite's upstream CVE list says 3.53.2 fixes the FTS5 issue tracked as CVE-2026-11822/CVE-2026-11824, and 3.50.3 fixed CVE-2025-7709. The previous compatible `rusqlite`/`libsqlite3-sys` pair 0.40.0/0.38.0 bundles 3.53.1, so it does not include the 3.53.2 fix. The source still builds FTS5 and enables extension loading; the harness does not execute attacker-controlled SQL or open attacker-controlled database files, and no product-level defensive-mode check is claimed.

The exact `libssh2-sys` 0.3.3 source embeds libssh2 `1.11.1_DEV` and still computes `username_len + 40` in `userauth_password()` without the bounds check from upstream commit `256d04b`. Upstream later added a `MAX_INPUT_LEN` cap for usernames/passwords in follow-up `2fedc0b`; this crate source contains neither fix. The checked crates.io index has no newer `libssh2-sys` release. The overflow is reachable through an oversized locally supplied username reaching password authentication; this harness has no imported-profile path, and no remote exploit path was demonstrated. Password authentication must remain blocked from release until a fixed published source is available or a Rust-boundary limit is reviewed and verified before the FFI call.

OpenSSL 3.6.3 remains pinned because the checked crates.io index has no compatible `openssl-src` package for upstream's fixed 3.6.5 release. OpenSSL's advisory lists 3.6.0 before 3.6.5 as affected by CVE-2026-54872; whether libssh2's SSH path reaches the affected generic ECDSA/SM2 signing operation was not established. Do not treat the vendored x86_64 build as cleared for distribution until a compatible fixed source is published and verified.

The arm64 `ssh_sftp` test executable linked `/opt/homebrew/opt/openssl@4/lib/libcrypto.4.dylib` and `libssl.4.dylib` (`otool -L`); the matching CLI reports OpenSSL 4.1.0 (2026-10-23). This is the local build host's system crypto, not a Cargo pin. The x86_64 cross-build uses the bundled OpenSSL 3.6.3 source above.

With the final lockfile, `cargo test --manifest-path tests/feasibility/Cargo.toml --locked --target aarch64-apple-darwin --no-run` passed, `cargo test --manifest-path tests/feasibility/Cargo.toml --locked --target aarch64-apple-darwin --test trust_policy` passed 4/4 tests, and `tests/feasibility/cross-build-x86_64.sh` passed. `file` and `lipo -info` confirm the SSH/SFTP and trust-policy test executables are x86_64 Mach-O. The SSH/SFTP fixture was not started during this pass; no fixture runtime result is claimed.

## Recorded result (2026-10-27)

On an arm64 Mac with Rust 1.99.0 and Xcode 27.1, the original command failed in `openssl-sys` because no x86_64 OpenSSL SDK/sysroot was configured. With `vendored-openssl`, the locked `--no-run` build produced the `ssh_sftp` and `trust_policy` test executables. `file` and `lipo -info` identified both as non-fat x86_64 Mach-O executables. The default arm64 `cargo test --locked --no-run` also passed without vendoring. No test binary was run; Intel runtime, signing, notarization, and clean-Mac compatibility remain unverified.
