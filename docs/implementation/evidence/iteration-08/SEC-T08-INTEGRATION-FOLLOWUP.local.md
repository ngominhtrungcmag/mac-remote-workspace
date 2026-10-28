# SEC-T08 OpenSSL integration follow-up

Date: 2026-10-28
Status: Integration regressions fixed and validated locally; not release clearance.

## Requirements and scope

Requirements: SEC-T08, R-09, NFR-008, NFR-011, TC-020. Related SEC-T01 SSH username boundary remains out of scope and unchanged.

This follow-up fixes the macOS developer, CI, and SSH/SFTP fixture entrypoints that compiled Rust without the fixed OpenSSL environment, and constrains OpenSSL Configure build inputs. Historical feasibility evidence in `OPENSSL-FEASIBILITY.local.md` was left unchanged.

Paths changed for this follow-up:

- `.github/workflows/ci.yml`
- `apps/desktop/README.md`
- `apps/desktop/src-tauri/build.rs`
- `apps/desktop/src-tauri/tauri.conf.json` (minimum macOS version is set to 13.0 so Tauri's release build target matches the pinned OpenSSL target)
- `docs/11-build-release-runbook.md`
- `docs/implementation/IMPLEMENTATION_PLAYBOOK.md`
- `docs/implementation/TASK-00-KICKOFF.md`
- `package.json`
- `scripts/build-fixed-openssl.sh`
- `scripts/with-fixed-openssl.sh`
- `tests/baseline/test_fixed_openssl_environment.py`
- `tests/feasibility/cross-build.md`
- `tests/integration/ssh-sftp/run-local.sh`
- This follow-up evidence file.

Out of scope: SSH/SFTP implementation, the separate SEC-T01 username-boundary follow-up, signing/notarization, commits, pushes, and production-host testing.

## Changes

- Routed root `pnpm dev` / `pnpm tauri ...`, CI Rust checks/tests, documented Cargo commands, and both fixture test invocations through the fixed OpenSSL environment wrapper.
- Kept the strict macOS build guard. It checks the expected target prefix, static archives, version/source metadata, target, selected compiler/SDK/deployment settings, flags, and absence of generic or target-scoped override variables.
- Made the source builder reject non-empty Configure compiler, preprocessor, linker, archiver, Perl, cross-compile, local-config, buildfile, warning-mode, debug, architecture, and Make overrides before downloading/building. It clears target-scoped overrides, records the effective selected tools and flags in prefix metadata, and pins SDK clang, ar, ranlib, Perl, Make, and macOS deployment target 13.0.
- Source inspection of OpenSSL 3.5.9's Configure code also identified and blocked `OPENSSL_LOCAL_CONFIG_DIR`, `BUILDFILE`, and `CONFIGURE_CHECKER_WARN`, which could select external configuration/templates or downgrade a configuration failure to a warning, plus `RM`, `NM`, and `KERNEL_BITS` overrides.
- Updated the developer and release instructions to show the supported commands and actual bundle path. The earlier historical cross-build record remains in the file as dated evidence, with current procedure and status documented separately.

## Validation

Environment: arm64 Mac, Rust/Cargo 1.99.0, Xcode 27.1.

- `scripts/with-fixed-openssl.sh cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --locked --all-targets -- -D warnings`: passed after rebuilding the arm64 prefix with the final metadata fields.
- `scripts/with-fixed-openssl.sh cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --locked`: passed; app integration 7/7, OpenSSL source assertion 1/1, RDP 3 passed and 1 intentionally ignored.
- `scripts/with-fixed-openssl.sh cargo clippy --manifest-path tests/feasibility/Cargo.toml --locked --all-targets -- -D warnings`: passed.
- `tests/integration/ssh-sftp/run-local.sh`: passed using the disposable loopback fixture; SSH/SFTP 12/12, trust policy 6/6, OpenSSL source assertion 1/1 per crate, app integration 7/7, and RDP 3 passed/1 intentionally ignored.
- `pnpm test:baseline`: passed all 10 discovered tests. Hostile compiler/flag/archiver/Perl/Configure debug values, including generic and target-scoped cases, were rejected with exit 2 before build work; the sentinel value was not echoed.
- `pnpm dev`: Vite became ready and Cargo compiled and launched the arm64 desktop binary through the wrapper. I stopped the interactive app with Ctrl-C; the resulting SIGTERM/exit 1 is the expected manual stop, not a compile or launch failure.
- `tests/feasibility/cross-build-x86_64.sh`: passed; built an x86_64 Tauri `.app`, verified the executable architecture, static OpenSSL 3.5.9 source hash, and no dynamic OpenSSL dependency. This is cross-build evidence only. Vite emitted its existing large-chunk warning during the production frontend build.
- `bash -n scripts/build-fixed-openssl.sh`, `sh -n scripts/with-fixed-openssl.sh tests/integration/ssh-sftp/run-local.sh`, `cargo fmt --manifest-path apps/desktop/src-tauri/Cargo.toml -- --check`, and `git diff --check`: passed.
- The stopped dev run left no `mrw-desktop`, Vite, or SSH fixture processes running.

## Limits and remaining gates

No production server was contacted, and no commit, push, signing, or notarization was performed. The x86_64 app was cross-built but not run on Intel hardware. Clean-Mac startup/SSH/SFTP, Developer ID signing, hardened runtime, notarization/stapling, Gatekeeper, PGP verification of the OpenSSL archive, and reviewed full release SBOM remain release gates. The prior SEC-T01 SSH username boundary concern remains separate and unresolved by this task.
