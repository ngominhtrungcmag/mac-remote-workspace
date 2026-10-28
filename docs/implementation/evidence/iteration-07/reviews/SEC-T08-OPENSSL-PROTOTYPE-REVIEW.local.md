# SEC-T08 OpenSSL prototype review

Date: 2026-10-28  
Review target: `/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-openssl-fix`  
Scope: SEC-T08 source integrity, repeatability, Cargo feature/lock semantics, app linkage/package evidence, macOS portability, and the libssh2 boundary relevant to integration. Review only; no target files changed.

**Prototype paths reviewed:** `tests/feasibility/Cargo.toml`, `tests/feasibility/cross-build-x86_64.sh`, `tests/feasibility/cross-build.md`, `tests/feasibility/build-fixed-openssl.sh`, `tests/feasibility/tests/openssl_source.rs`, and `docs/implementation/evidence/iteration-08/OPENSSL-FEASIBILITY.local.md`. **Supporting read-only paths:** the app Cargo manifest/lockfile, Tauri config, SSH adapter/domain validation, existing integration assertion, and the locked `openssl-sys` / `libssh2-sys` registry source. **Out of scope:** product implementation, UI, other platform packaging, and changing the target worktree.

## What this change does

The prototype downloads OpenSSL 3.5.9 from the official OpenSSL GitHub release, checks a pinned SHA-256, builds static libraries for arm64 or x86_64, then compiles the feasibility harness and the app's Rust crate. It establishes source/build feasibility, but it does not integrate that OpenSSL into the normal Tauri packaging path.

## Must fix before product integration or release

1. **The pinned source can be bypassed by build environment variables** (`tests/feasibility/build-fixed-openssl.sh:51-58`).
   - **What this is:** The script sets `OPENSSL_DIR` and `OPENSSL_STATIC=1` before invoking Cargo.
   - **Problem:** `openssl-sys 0.9.117` prefers `OPENSSL_LIB_DIR` and `OPENSSL_INCLUDE_DIR` when both are set, even if `OPENSSL_DIR` points at the pinned prefix. With those variables pointed at other target-compatible static libraries, x86_64 compilation and the app `otool` check can pass while linking a different OpenSSL; the x86_64 runtime version test is not run and the app has no version assertion.
   - **Fix:** Clear the two override variables before the builds and fail unless `openssl-sys` reports its link search path under the just-built prefix. Run the version assertion on x86_64 in native Intel CI as well as arm64.
   - **If we skip it:** A machine with OpenSSL overrides can produce an apparently successful build that does not contain the pinned release.

2. **The product build still has no pinned OpenSSL route** (`tests/feasibility/Cargo.toml:10-12`, `apps/desktop/src-tauri/Cargo.toml:24-25`, `apps/desktop/src-tauri/Cargo.lock:2163-2173`).
   - **What this is:** `fixed-openssl-source` is an empty feature used only to compile the feasibility test; the app's `vendored-openssl` still selects `openssl-src 300.6.1+3.6.3`.
   - **Problem:** The builder exports the pinned prefix only to its child Cargo commands and never invokes `tauri build`. A normal app build does not run this script, and enabling the old app feature still selects 3.6.3. Cargo's `--locked` therefore proves the Rust graph is locked, not that the product consumes 3.5.9.
   - **Fix:** Make one product build entrypoint build or obtain the hash-pinned target prefix and pass it through the actual Tauri package build. Remove or replace the stale feature route, refresh the app lockfile if its graph changes, and add the externally built OpenSSL source, version, checksum, and Apache-2.0 notice to release inventory/SBOM.
   - **If we skip it:** Developers or release CI can still package a system-selected OpenSSL or the old 3.6.3 vendored source.

3. **The evidence stops before the packaged app and SSH behavior** (`tests/feasibility/build-fixed-openssl.sh:54-75`, `apps/desktop/src-tauri/tauri.conf.json:25-27`).
   - **What this is:** The script runs `cargo build`, checks only `libmrw_desktop_lib.dylib` with `otool -L`, and runs the OpenSSL version assertion only for arm64.
   - **Problem:** I confirmed the arm64 and x86_64 cdylibs are single-architecture Mach-O files with no `libssl`/`libcrypto` load command, but no `.app` bundle exists in the build output. A cdylib inspection does not prove the final Tauri executable, bundle resources, provider/config behavior, or runtime SSH/SFTP use the intended static library. The new OpenSSL build was not run against the local SSH/SFTP fixture.
   - **Fix:** After integration, build actual arm64 and x86_64 `.app` artifacts, inspect every packaged Mach-O for OpenSSL dylib/Homebrew references, and run startup plus the loopback SSH/SFTP fixture with version assertions. Run the x86_64 app on Intel hardware; complete signing, notarization, and clean-Mac Gatekeeper checks before release.
   - **If we skip it:** The source build may be correct while the shipped app fails to start, loads an unintended library, or breaks SSH/SFTP crypto at runtime.

## Should fix

4. **A partial download poisons retries** (`tests/feasibility/build-fixed-openssl.sh:24-30`).
   - **What this is:** The archive is downloaded directly to its final cache path and later fetched only when that path does not exist.
   - **Problem:** If `curl` is interrupted, it can leave a partial file; the next run skips the download and exits at the hash check until a person removes the file.
   - **Fix:** Download to a temporary path, verify the hash, then rename it into the cache; remove the temporary file on failure.
   - **If we skip it:** A transient network failure turns into a persistent manual-recovery failure.

5. **The documented macOS prerequisites omit `rg`** (`tests/feasibility/build-fixed-openssl.sh:65-70`, `tests/feasibility/cross-build.md:26`).
   - **What this is:** The final linkage check invokes ripgrep after all builds complete.
   - **Problem:** The reproduction instructions list Xcode, Rust, Perl, Make, `curl`, and `shasum`, but not ripgrep; a clean macOS toolchain can reach the last check and fail with `rg: command not found`.
   - **Fix:** Use macOS's `grep -E` for this fixed expression or document/install the additional tool.
   - **If we skip it:** The advertised reproduction command fails on otherwise supported developer machines.

6. **Keep the libssh2 password-auth guard covered during integration** (`libssh2-sys 0.3.3` source `libssh2/src/userauth.c:306-318`; app `domain/mod.rs:956-970`, `adapters/ssh.rs:804-808`, `tests/app_core_integration.rs:457-458`).
   - **What this is:** The pinned libssh2 source still computes `username_len + 40` in a 32-bit field without an overflow check; the app currently rejects usernames above 256 bytes before password-auth FFI.
   - **Problem:** That Rust guard mitigates this password-auth path, but the existing test only checks that 300 bytes are rejected by the validator. It does not prove the call site keeps rejecting the boundary value before invoking libssh2.
   - **Fix:** Keep the 256-byte pre-FFI guard and add 256/257-byte boundary tests plus an adapter test proving rejected input never reaches authentication. Treat a libssh2 source patch or upgrade as a separate dependency change and rerun the same tests with the pinned OpenSSL build.
   - **If we skip it:** A later refactor can remove or widen the only app-side guard while the locked C dependency still has the unchecked addition.

## Evidence and limits

- Independently fetched the official OpenSSL 3.5.9 SHA-256 asset and hashed the cached archive; both were `603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a`. The [official source page](https://openssl-library.org/source/) lists 3.5.9 as LTS through 2030-04-08, and the [3.5 release notes](https://openssl-library.org/news/openssl-3.5-notes/) identify it as a security patch release.
- `cargo tree --locked --features fixed-openssl-source` for the feasibility crate showed no active `openssl-src`; the app `vendored-openssl` feature showed `openssl-src 300.6.1+3.6.3` through `ssh2 0.9.6` / `libssh2-sys 0.3.3` / `openssl-sys 0.9.117`.
- Existing evidence records arm64 runtime OpenSSL version test 1/1 and x86_64 compile/link only. I inspected both app cdylibs: `file`/`lipo` identify arm64 and x86_64 respectively; `otool -L` shows no OpenSSL dynamic dependency. There was no `.app` artifact to inspect.
- Source hash checking passed, but the prototype does not verify OpenSSL's detached PGP signature. The official source page publishes the signature and the signing certificate fingerprint; record signature verification as release provenance if adopted.
- I did not rerun the builder, Rust tests, Tauri packaging, signing/notarization, or hardware runtime checks. Those scripts write into the target worktree; this task was review-only. The build results above are the checked-in local evidence plus read-only artifact inspection.

## Summary

**Requirement IDs:** SEC-T08, R-09, NFR-008, NFR-011, TC-020; related libssh2 FFI safeguard SEC-T01.  
**Files:** Reviewed the OpenSSL builder, feasibility manifest/lockfile/tests, Tauri manifest/lockfile/config, existing SSH adapter/domain guard, and local evidence in `mrw-openssl-fix`; changed only this local review report.  
**Validation:** No tests or builds run by reviewer. Official checksum independently matched; Cargo feature trees, generated Mach-O linkage, architecture, and absence of a packaged `.app` inspected read-only.  
**Evidence:** See bullets above and target paths/line references in findings.  
**Risks:** The pin is sound at source-hash level, but the build can be redirected by environment overrides, normal app builds are not wired to it, and runtime/package acceptance is outstanding.  
**Next task:** Integrate the pinned source into the single product Tauri build path, clear and assert native OpenSSL selection, then add target-specific packaged-app and SSH/SFTP validation before SEC-T08 release clearance.

Verdict: keep as feasibility evidence; fix 1-3 before product integration or release.

Not checked: exact binary reproducibility across Xcode/Rust toolchains, PGP signature verification, signed builds, Intel hardware runtime, and clean-Mac Gatekeeper behavior.
