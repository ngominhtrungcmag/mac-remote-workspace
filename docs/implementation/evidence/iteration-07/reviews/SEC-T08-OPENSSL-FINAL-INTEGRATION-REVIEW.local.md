# SEC-T08 OpenSSL final integration review

Date: 2026-10-28  
Target: `/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-openssl-fix`  
Review type: Independent read-only review of the final uncommitted OpenSSL product integration.

## Verdict

**Request changes before integrating the current patch.** The product build route now builds the actual Tauri bundle with a hash-pinned OpenSSL source and rejects the known `OPENSSL_*` path/link-mode overrides, but existing macOS developer, CI, and test entrypoints still invoke Cargo without the environment this route requires. Also sanitize the native build environment before treating the OpenSSL output as a fixed, reproducible product dependency.

**Recommended integration:** Keep the new `pnpm build:desktop` source-build-and-bundle route and strict product guard; add a single bootstrap/environment wrapper for every supported macOS Tauri/Cargo entrypoint, including `pnpm dev`, CI Rust checks/tests, and the SSH/SFTP fixture, then update the README/runbook commands and output path. Have that bootstrap pin or clear the OpenSSL `Configure` compiler/linker overrides before configuring the source. Do not restore the old Cargo `vendored-openssl` feature path.

## Findings

### High (P1): Existing macOS build entrypoints now fail without the wrapper environment

`apps/desktop/src-tauri/build.rs:20-31` requires `OPENSSL_DIR` to equal the generated target prefix and requires `OPENSSL_STATIC=1` on every `*-apple-darwin` build. The new environment is established only inside `scripts/build-fixed-openssl.sh:91-99`.

The unchanged root `dev` command is still `pnpm tauri dev` (`package.json:10`); the CI workflow runs direct `cargo clippy`, `cargo test`, and `tests/integration/ssh-sftp/run-local.sh` (`.github/workflows/ci.yml:27-31`); and the desktop README still documents direct Cargo and fixture commands (`apps/desktop/README.md:13,19-31`). On a clean macOS environment these hit the build-script `expect` before compiling, so CI is expected to fail at the first Rust build and `pnpm dev` cannot launch the native app. The README also documents the old `apps/desktop/src-tauri/target/...` output location, while the new script uses `target/openssl-cargo-<target>/...`.

**Action:** Route all supported app and Rust test/check commands through an entrypoint that builds/reuses the pinned target prefix and exports the required environment for the child process. Update CI and developer docs to use that entrypoint. If ordinary development is meant to use host OpenSSL instead, scope the strict guard to product packaging and make that alternate mode explicit; do not leave an undocumented environment requirement on `pnpm dev` and CI.

### Medium (P2): OpenSSL `Configure` still inherits build-affecting environment overrides

`scripts/build-fixed-openssl.sh:59-65` sets the SDK, clang, and deployment target, but leaves variables such as `CFLAGS`, `CXXFLAGS`, `CPPFLAGS`, `LDFLAGS`, `LDLIBS`, `AR`, `RANLIB`, `CROSS_COMPILE`, and `PERL` inherited. The exact OpenSSL 3.5.9 `Configure` source extracted under the ignored target directory reads these variables (`Configure:760-783`), so a developer or CI environment can alter the code, flags, archiver, or linker inputs while the archive hash and generated metadata still report the same source/version/SDK/clang. The evidence correctly does not claim byte-for-byte reproducibility across toolchains, but it does not record or constrain these additional build inputs either.

**Action:** Clear or explicitly set the supported `Configure` build variables before running it, and record the effective values in source metadata. At minimum reject non-empty user compiler/preprocessor/linker flags and archiver overrides for the product build.

## Prior-review reconciliation

The earlier prototype review's OpenSSL findings #1-5 are addressed in this diff:

- The builder downloads to a temporary file, verifies the pinned SHA-256, then renames it into the cache (`scripts/build-fixed-openssl.sh:40-53`). I independently hashed the cached archive; it matches `603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a`.
- The old Cargo `vendored-openssl`/`openssl-src` route is removed, and `pnpm build:desktop` invokes the product build wrapper. The wrapper clears generic and target-scoped recognized `OPENSSL_*` overrides, sets the target prefix and static mode, checks the `openssl-sys` output, and `build.rs` rejects foreign directories/link-mode settings.
- The actual `.app` is bundled and inspected, with OpenSSL license and notice resources. I inspected both existing local app executables read-only: `lipo` reports arm64 and x86_64 as expected, and `otool -L` shows no OpenSSL/Homebrew OpenSSL dynamic dependency.
- The fixed `grep` check removes the prototype's undocumented `rg` prerequisite.

Prior-review finding #6 remains separate and unaddressed: the 256-byte SSH username guard remains before `userauth_password` (`apps/desktop/src-tauri/src/adapters/ssh.rs:804-808`), but the existing integration assertion only rejects a 300-byte username (`apps/desktop/src-tauri/tests/app_core_integration.rs:458`). Keep this under SEC-T01 and add the 256/257 boundary plus pre-FFI call-site coverage in its own follow-up; it is not an OpenSSL regression.

## Evidence and limits

- The official OpenSSL download page currently lists 3.5.9 as the 3.5 LTS release through 2030-04-08 and says OpenSSL 3.0+ is Apache-2.0: [OpenSSL downloads](https://openssl-library.org/source/). The [3.5 release notes](https://openssl-library.org/news/openssl-3.5-notes/) identify 3.5.9 as a security patch release.
- Existing local evidence records native OpenSSL runtime assertions, the disposable SSH/SFTP fixture, a target override rejection check, and unsigned arm64/x86_64 bundle builds. I did not rerun tests, the build wrapper, or the fixture because the target worktree was review-only.
- PGP signature verification remains absent even though the source page publishes the canonical signing-key fingerprint; the checked-in evidence calls this out. The release still needs Intel hardware execution, a clean-Mac startup/SSH/SFTP smoke, signing/notarization/Gatekeeper checks, and a reviewed full SBOM. No release clearance is implied.
- The reviewed OpenSSL source archive, target prefixes, app bundles, and logs are ignored build artifacts under `target/`; no target files were modified by this review.
