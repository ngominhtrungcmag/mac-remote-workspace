# OpenSSL final integration fixes: read-only review

**Target:** `/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-openssl-fix`  
**Compared with:** `docs/implementation/SEC-T08-OPENSSL-FINAL-INTEGRATION-REVIEW.local.md`  
**Verdict:** Request changes before local integration. The original developer/CI/fixture entrypoint blocker is fixed, but the cross-build path now omits an earlier compile check and the compiler still inherits include-search overrides that are absent from recorded provenance.

## Findings

### 1. Cross-build no longer compiles the SSH/SFTP and app test targets — P2

**Location:** `tests/feasibility/cross-build-x86_64.sh:5`; `scripts/build-fixed-openssl.sh:6`, `scripts/build-fixed-openssl.sh:264-285`; `tests/feasibility/cross-build.md:13-14,30`.

The x86_64 wrapper passes only the target, while the builder defaults to `bundle`. That path compiles the app and creates a Tauri bundle but skips the `verify` branch that compiles every harness and app test target with `--no-run`. The previous wrapper did compile the feasibility test target, and the current documentation still says the x86_64 tests are compile-only and that cross-verification compiles all test targets.

**Fix:** Have the x86_64 verification entrypoint request `verify` mode (which also bundles), or keep a separate explicit cross-test command and describe the bundle command as bundle-only. Without this, Intel cross-build evidence no longer establishes that the SSH/SFTP harness test code compiles for x86_64.

### 2. Clang still accepts ambient include-search paths — P2

**Location:** `scripts/build-fixed-openssl.sh:25-35,80-99`; `apps/desktop/src-tauri/build.rs:75-143`; `tests/baseline/test_fixed_openssl_environment.py:7-35`.

The builder rejects the listed Configure flags and tool overrides, but it does not clear or reject `CPATH` or `C_INCLUDE_PATH` (and likewise does not cover the other Clang include-search environment variables). Apple clang consumes these as include paths: I confirmed with `xcrun clang -E -v` that `CPATH=/tmp/...` is passed as `-I` and `C_INCLUDE_PATH=/tmp/...` as `-c-isystem`. A developer with either set can therefore change the headers used while compiling the pinned source, while the metadata still records empty C/CPP flags and the app guard does not detect the changed include paths.

**Fix:** Reject or clear the Clang include/library search-path variables before OpenSSL and Cargo compilation, include their effective values in the metadata and app guard, and add hostile-environment cases to the regression test. Otherwise the source hash is pinned but the effective compile inputs are not.

## Original findings reconciled

- **P1 developer/CI/fixture routing: addressed.** Root `pnpm dev` routes through root `pnpm tauri`, which invokes `scripts/with-fixed-openssl.sh`; CI Rust clippy/test calls use that wrapper; and both Cargo invocations inside the SSH/SFTP fixture use it. The README/runbook commands and bundle path were updated.
- **P2 direct Configure overrides: addressed for the enumerated inputs.** The source builder rejects non-empty `CC`, `CFLAGS`, `CXXFLAGS`, `CPPFLAGS`, `LDFLAGS`, `LDLIBS`, `AR`, `RANLIB`, `CROSS_COMPILE`, `PERL`, and the listed OpenSSL Configure/local-config/Make controls before downloading. It records the selected tools and empty flags; the app build script checks those values.
- Prior SEC-T01 username boundary remains separate, as the source memo states.

## Verification performed

- `PYTHONDONTWRITEBYTECODE=1 pnpm test:baseline`: **10/10 passed**, including the new hostile Configure environment cases.
- `bash -n` for the source and feasibility shell scripts; `sh -n` for the wrappers and fixture: **passed**.
- `cargo fmt --manifest-path apps/desktop/src-tauri/Cargo.toml -- --check`, feasibility format check, and `git diff --check`: **passed**.
- Independently hashed the cached OpenSSL archive: **matches** `603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a`.
- Read-only inspection of the existing arm64 and x86_64 app executables confirmed their respective architectures, no direct OpenSSL dynamic dependency, and both OpenSSL notice resources in each bundle.
- I did not rerun Cargo clippy/tests, the SSH/SFTP fixture, or bundle builds: those commands write ignored target artifacts (and the fixture starts local services), contrary to the read-only review scope. The follow-up evidence file reports those runs passed locally; they remain author-provided evidence in this review.

## Integration recommendation

Hold local integration until the x86_64 test-target compile check is restored and the compiler include-search environment is constrained and tested. The cached archive and existing bundles support the source/license/linkage claims, but the above gaps prevent the patch from fully closing the test-coverage and environment-provenance risks.
