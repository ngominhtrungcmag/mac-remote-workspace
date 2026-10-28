# OpenSSL 3.5.9 product integration and verification

Date: 2026-10-28  
Status: Local unsigned build evidence; not release clearance.

## Requirements and scope

Requirements: SEC-T08, R-09, NFR-008, NFR-011, TC-020. Related guard retained: SEC-T01.

In-scope paths: `scripts/build-fixed-openssl.sh`, `package.json`, `apps/desktop/src-tauri/Cargo.toml`, `Cargo.lock`, `build.rs`, `tauri.conf.json`, `tests/openssl_source.rs`, bundled OpenSSL license/inventory resources, `tests/feasibility/Cargo.toml`, `Cargo.lock`, `tests/openssl_source.rs`, `build-fixed-openssl.sh`, `cross-build-x86_64.sh`, `cross-build.md`, and this local evidence file. Out of scope: SSH/SFTP implementation changes, UI, the native Swift prototype, libssh2 source changes, signing, notarization, commits, and pushes.

## Implemented

- `pnpm build:desktop` now uses `scripts/build-fixed-openssl.sh`. It fetches the official OpenSSL 3.5.9 archive through a temporary file, validates SHA-256 `603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a`, repairs an invalid cached archive, builds static libraries per target, then runs the real Tauri bundle build.
- The builder pins the target and deployment target, SDK clang, and records SDK/clang/Rust/Cargo versions beside the generated prefix. It clears generic and target-specific `OPENSSL_*` overrides, sets `OPENSSL_DIR`/`OPENSSL_STATIC=1`, and requires verbose `openssl-sys` output to report the just-built include and library paths.
- The app build script fails closed on macOS unless the fixed-source feature, expected target-specific prefix, metadata/hash/version header, static libraries, and clean override state match. The app and harness no longer expose the stale Cargo `vendored-openssl` route, and both lockfiles dropped the old `openssl-src` entry. Both Cargo manifests and lockfiles now include an exact `openssl-sys` dev-dependency for runtime version assertions.
- The normal product build bundles the OpenSSL Apache-2.0 license and a notice containing the source URL, version, checksum, and license. The verification wrapper also runs the OpenSSL runtime assertions and disposable SSH/SFTP fixture on the native target; cross-verification compiles assertions without running x86_64 executables.
- The cross-build procedure now packages and inspects the actual Tauri `.app`, not only the Rust library.

## Validation

Environment: arm64 Mac; Rust/Cargo 1.99.0; Xcode 27.1; aarch64 and x86_64 Apple Rust targets installed.

- `tests/feasibility/build-fixed-openssl.sh aarch64-apple-darwin`, with generic and target-scoped `OPENSSL_DIR`, `OPENSSL_LIB_DIR`, `OPENSSL_INCLUDE_DIR`, `OPENSSL_LIBS`, `OPENSSL_STATIC`, and `OPENSSL_NO_VENDOR` deliberately pointing to Homebrew OpenSSL 4, plus generic `OPENSSL_CONFIG_DIR` set to a foreign path: passed. The linked runtime assertions still required OpenSSL 3.5.9, and `openssl-sys` reported the fresh prefix for both manifests.
- A direct app `cargo build` with a Homebrew `OPENSSL_LIB_DIR`/`OPENSSL_INCLUDE_DIR` override and the expected prefix set was rejected by `build.rs` (exit 101) before producing an app artifact.
- Native verification: OpenSSL assertion passed 1/1 in the harness and 1/1 in the app crate. The disposable loopback SSH/SFTP run passed `ssh_sftp` 12/12, `trust_policy` 6/6, app integration 7/7, and RDP integration 3 passed/1 intentionally ignored. This used only the local fixture; no production server was contacted.
- `pnpm build:desktop`: passed and built an arm64 Tauri `.app` (16.45 MiB). `otool -L` was checked for every packaged Mach-O (1); no OpenSSL or Homebrew OpenSSL dynamic dependency was found. `lipo` identified the app executable as arm64, and both license resources were present.
- `tests/feasibility/cross-build-x86_64.sh`: passed. It compiled every harness and app test target, including the version assertions, without executing them, and built an x86_64 Tauri `.app` (17.16 MiB). `otool -L` found no OpenSSL or Homebrew OpenSSL dynamic dependency; `lipo` identified x86_64. This is cross-build evidence only, not Intel runtime evidence.
- `cargo tree --locked` for both manifests showed no active `openssl-src` or `vendored-openssl` feature. App and harness Cargo commands ran with `--locked`.
- App and harness `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`, shell syntax checks, and `git diff --check` passed.

## Evidence paths

- Arm64 bundle: `target/openssl-cargo-aarch64-apple-darwin/aarch64-apple-darwin/release/bundle/macos/Mac Remote Workspace.app`
- x86_64 bundle: `target/openssl-cargo-x86_64-apple-darwin/x86_64-apple-darwin/release/bundle/macos/Mac Remote Workspace.app`
- Target prefixes and source metadata: `target/openssl-source-3.5.9/<target>/prefix/`
- Verbose Cargo selection logs: `target/openssl-source-3.5.9/<target>/*-openssl-test.log` and `app-release-build.log`

## Limits and remaining release gates

The signed archive hash is checked on every build and the package notice is included, but the detached PGP signature was not verified and a full application SBOM was not generated. Builds record the active Xcode SDK/compiler and Rust/Cargo versions; byte-for-byte reproducibility across toolchain versions is not claimed. The packaged app was not launched as a GUI, and this host did not run the x86_64 binary. Intel hardware execution, clean-Mac startup/SSH/SFTP smoke, Developer ID signing, hardened runtime, notarization/stapling, Gatekeeper validation, and reviewed release SBOM remain release gates. This task intentionally did not sign, notarize, commit, or push.

The separate `libssh2-sys` 0.3.3 username arithmetic finding remains under SEC-T01; MRW's existing 256-byte Rust boundary guard and tests were preserved, not changed or cleared here.

## Historical pre-integration snapshot

The preceding feasibility-only iteration built the official OpenSSL 3.5.9 source for both macOS architectures and checked the arm64 runtime version, but it had no product build entrypoint, could be redirected by ambient OpenSSL environment variables, and did not package the app. Those findings have been addressed above. Earlier SQLite/libssh2 findings, native test evidence, and release-gate history remain recorded in [`cross-build.md`](../../../../tests/feasibility/cross-build.md).

## Sources

- [OpenSSL 3.5.9 release notes](https://www.openssl-library.org/news/openssl-3.5-notes/)
- [OpenSSL source downloads and release checksums](https://www.openssl-library.org/source/)
- [OpenSSL release strategy](https://www.openssl-library.org/policies/releasestrat/)
- [openssl-sys 0.9.117](https://crates.io/crates/openssl-sys/0.9.117)
