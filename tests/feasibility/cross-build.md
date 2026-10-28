# Fixed OpenSSL macOS builds

Requirements: SEC-T08, R-09, NFR-008, NFR-011, TC-020. The supported product build entrypoint is `pnpm build:desktop`; it builds OpenSSL 3.5.9 from the official source archive, verifies its SHA-256, compiles the app against the static prefix, and creates an unsigned Tauri `.app` bundle. Use the feasibility wrapper for source/runtime assertions and the SSH/SFTP fixture. The detailed local evidence is in [OPENSSL-FEASIBILITY.local.md](../../docs/implementation/evidence/iteration-08/OPENSSL-FEASIBILITY.local.md).

## Reproduce

Prerequisites: macOS, Xcode command-line tools, Rust targets for the architectures being built, Node.js and pnpm from the repository setup, Perl, Make, `curl`, and `shasum`. The verification wrapper also needs the OpenSSH fixture tools (`sshd`, `ssh`, `ssh-keygen`, `ssh-agent`, `ssh-add`, `nc`, and Python 3).

```sh
# Product bundle for the native architecture.
pnpm build:desktop

# Verify and cross-build a Tauri app for Intel; x86_64 tests are compile-only on Apple Silicon.
tests/feasibility/cross-build-x86_64.sh

# Run runtime OpenSSL assertions and the loopback fixture, then bundle arm64.
tests/feasibility/build-fixed-openssl.sh aarch64-apple-darwin

# Or build a product bundle for an explicit architecture.
scripts/build-fixed-openssl.sh aarch64-apple-darwin
scripts/build-fixed-openssl.sh x86_64-apple-darwin
```

The script downloads the official OpenSSL 3.5.9 archive to a temporary file, checks SHA-256 `603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a`, then atomically caches it. It builds a clean target prefix with `no-shared no-module no-tests no-comp no-zlib no-zlib-dynamic`, `MACOSX_DEPLOYMENT_TARGET=13.0`, the matching Apple SDK, and the SDK's clang. Non-empty Configure compiler, preprocessor, linker, archiver, Perl, cross-compile, debug, Make, and Clang include/library search-path overrides (`CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`, `OBJC_INCLUDE_PATH`, `OBJCPLUS_INCLUDE_PATH`, `LIBRARY_PATH`) are rejected before download; metadata records the selected tools, effective flag values, and empty search paths. `scripts/with-fixed-openssl.sh` builds or reuses the matching prefix and exports its static-link environment for `pnpm dev`, CI Cargo checks/tests, and the SSH/SFTP fixture. Product `bundle` and `verify` runs rebuild the prefix. The wrapper clears generic and target-scoped `OPENSSL_*` overrides, sets `OPENSSL_DIR` and `OPENSSL_STATIC=1`, and requires verbose `openssl-sys` output to report the prefix's include and library paths. The app build script also fails closed if the prefix, source metadata, feature, static libraries, or build environment do not match.

OpenSSL's `OPENSSL_LOCAL_CONFIG_DIR`, `BUILDFILE`, and `CONFIGURE_CHECKER_WARN` controls are also rejected, along with `RM`, `NM`, and `KERNEL_BITS`; this prevents local config/template injection, warning-only platform checks, and alternate tool or architecture settings.

The app bundle is written under `target/openssl-cargo-<target>/<target>/release/bundle/macos/`. `cargo fmt` can run directly because it does not invoke native build scripts; macOS Cargo commands that compile code must use the environment wrapper.

Product builds check the link path reported by `openssl-sys`; the app build script validates the source metadata, target, version header, static libraries, and environment. The feasibility wrapper additionally runs version assertions from both the harness and app crate; native verification runs `tests/integration/ssh-sftp/run-local.sh` against its disposable loopback OpenSSH fixture. Cross-verification compiles every harness and app test target, including those assertions, and builds the actual `.app`, but does not execute x86_64 binaries. Every packaged Mach-O is inspected with `otool -L`, the app architecture is checked, and the bundle must include the OpenSSL license notice. The x86_64 bundle is not evidence of Intel runtime behavior.

## Source and package inventory

- Source: OpenSSL 3.5.9 LTS, official archive URL and SHA-256 above.
- License: Apache-2.0; the app bundle includes `THIRD-PARTY-NOTICES.txt` and `OpenSSL-LICENSE.txt`.
- Cargo dependencies: `ssh2` 0.9.6, `libssh2-sys` 0.3.3, and `openssl-sys` 0.9.117 remain locked. The old application/harness Cargo vendored feature route and its `openssl-src` lock entries were removed.
- OpenSSL updates require changing the source version and checksum together, rebuilding both targets, rerunning the version assertion and SSH/SFTP fixture, and reviewing the included license/inventory.

## Remaining native dependency finding

The separate libssh2 password-authentication boundary finding from the 2026-10-27 review remains: locked `libssh2-sys` 0.3.3 contains unchecked `username_len + 40` arithmetic, while MRW's existing 256-byte username guard is the mitigation. Keep that guard and its boundary coverage in place; this OpenSSL task does not change or clear SEC-T01.

## Preserved historical findings and evidence (2026-10-27)

The following is the prior cross-build record preserved because it captures findings and test evidence from the earlier Cargo-vendored OpenSSL 3.6.3 path. Its OpenSSL-specific build statements are superseded by the current fixed-source process above; the SQLite and libssh2 findings remain separate follow-up items.

### Prior locked native dependencies

`tests/feasibility/Cargo.lock` pinned `ssh2` 0.9.6, `libssh2-sys` 0.3.3, `openssl-sys` 0.9.117, `openssl-src` 300.6.1+3.6.3, `rusqlite` 0.40.1, and `libsqlite3-sys` 0.38.1. The bundled SQLite source was 3.53.2. At that time the opt-in cross-build used Cargo-vendored OpenSSL 3.6.3; OpenSSL 3.6.5 was not yet available through a compatible published `openssl-src` wrapper. That evaluation did not change the desktop app's manifest or lockfile and was not release clearance.

Vendoring avoided a machine-wide OpenSSL installation or target-specific `pkg-config` setup, at the cost of compiling and carrying a pinned native OpenSSL copy. C compiler, Perl, Make, and the target SDK remained build prerequisites; security updates required a reviewed source/lockfile update and rebuild. OpenSSL 3.x licensing was identified as Apache-2.0, with a notice and dependency inventory required for distribution. The current product bundle now includes the OpenSSL notice and license text; release provenance and the full release SBOM still require review.

### Prior native security dependency findings (2026-10-27)

- The SQLite upgrade to `rusqlite` 0.40.1 / `libsqlite3-sys` 0.38.1 was the smallest published compatible pair checked that bundled SQLite 3.53.2. The checked `sqlite3.h` / `sqlite3.c` reported source ID `2026-06-03 19:12:13 d6e03d8c777cfa2d35e3b60d8ec3e0187f3e9f99d8e2ee9cac695fd6fcdf1a24`. The historical review associated 3.53.2 with FTS5 fixes tracked as CVE-2026-11822/CVE-2026-11824 and noted 3.50.3 fixed CVE-2025-7709. The source enabled FTS5 and extension loading; the harness did not execute attacker-controlled SQL or open attacker-controlled database files, and no product-level defensive-mode check was claimed.
- Locked `libssh2-sys` 0.3.3 embedded libssh2 `1.11.1_DEV` and computed `username_len + 40` in `userauth_password()` without the later upstream bounds checks (`256d04b`, followed by `2fedc0b`). No newer checked crates.io release existed. The historical concern was oversized locally supplied usernames reaching password authentication; no remote exploit path was demonstrated. Keep MRW's 256-byte Rust username guard and boundary coverage in place; password-auth safety remains SEC-T01 follow-up.
- The earlier OpenSSL 3.6.3 path was tied to the historical CVE-2026-54872 advisory state. That OpenSSL-specific note is superseded by the source pin above and is retained only as dated evidence.

### Prior environment and test evidence (2026-10-27)

The earlier arm64 `ssh_sftp` test executable linked `/opt/homebrew/opt/openssl@4/lib/libcrypto.4.dylib` and `libssl.4.dylib`; the matching CLI reported OpenSSL 4.1.0 on 2026-10-23. That was the local build host's system crypto, not a Cargo pin. At that time, `cargo test --locked --target aarch64-apple-darwin --no-run` and four trust-policy tests passed; the x86_64 cross-build produced compile-only `ssh_sftp` and `trust_policy` test executables. `file` and `lipo -info` identified them as x86_64 Mach-O. The loopback SSH/SFTP fixture was not run in that pass.

The prior recorded environment was an arm64 Mac with Rust 1.99.0 and Xcode 27.1. The original x86_64 command failed because no x86_64 OpenSSL SDK/sysroot was configured; enabling `vendored-openssl` then built the test executables. No Intel runtime, signing, notarization, or clean-Mac compatibility was established by that record.

### Release gates retained

An unsigned `.app` bundle and x86_64 cross-build are local evidence only. Still required before release are x86_64 execution on Intel hardware, a startup and SSH/SFTP smoke on a clean Mac, Developer ID signing, hardened runtime, notarization and stapling, Gatekeeper validation, and a reviewed release SBOM. This task does not sign or notarize artifacts.
