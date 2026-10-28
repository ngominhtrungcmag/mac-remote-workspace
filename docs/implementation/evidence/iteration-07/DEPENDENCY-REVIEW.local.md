# Iteration 07 — SBOM, license, and dependency review (local evidence)

| Review date | 2026-10-28 |
|---|---|
| Repository commit reviewed | `d6b3d4f38848f45db667c1b6303f4658dedfbb8c` |
| Status | Preparatory lockfile inventory and dependency findings only. |

This is not a release sign-off or a claim that G1-Release is satisfied.

## Requirements and scope

- **Requirements:** `SEC-T08`, `R-09`, `US-016`, `NFR-008`, `NFR-011`, `TC-020`; Iteration 07 / G1-Release per the local task-status file.
- The checkout does not contain `docs/implementation/task-status/TASK-STATUS.local.md`; progress was read from the user-provided fallback path `/Users/ngominhtrung/sources/github/mac-remote-workspace/docs/implementation/task-status/TASK-STATUS.local.md`.
- **Files in scope:** this evidence document and [`third-party-inventory.local.csv`](third-party-inventory.local.csv).
- No manifests, lockfiles, application source, build configuration, or task-status files were changed.

## Lockfile inventory and provenance

| Root | Lock source | Locked third-party identities | Provenance |
|---|---|---:|---|
| Desktop JS workspace | `pnpm-lock.yaml` | 338 | npm registry `https://registry.npmjs.org/`; package integrity hashes in lockfile |
| Desktop Rust app | `apps/desktop/src-tauri/Cargo.lock` | 421 | crates.io registry packages with Cargo checksums; no git-sourced Cargo packages found |
| Feasibility harness | `tests/feasibility/Cargo.lock` | 55 | crates.io registry packages with Cargo checksums; no git-sourced Cargo packages found |
| Native transport spike | `spikes/native-transport/Package.resolved` | 4 | SwiftPM remote pins at exact Git revisions; spike only, not selected by the desktop app |

Cargo metadata resolved 420 app packages and 54 feasibility packages for default features, then 421 and 55 with `vendored-openssl`; the remaining locked identity is that opt-in dependency. The six extra CSV rows represent nested vendored source components (`libssh2`, SQLite, and OpenSSL for each Rust root), not extra lockfile packages.

SHA-256 of the reviewed lockfiles:

| File | SHA-256 |
|---|---|
| `pnpm-lock.yaml` | `a618c82cf9fe7a6540fd303d9a1624f064522e22caf7e4eeb823fbb81a141f96` |
| `apps/desktop/src-tauri/Cargo.lock` | `0ca6908f507e5c44b9f0c3a1be55d26f4fb85b643f83941123f4c8bacfe2a062` |
| `tests/feasibility/Cargo.lock` | `f7df74249e7fce7ee8b9f308adb93db5abb6fcb7f42626707371460e4bca64dd` |
| `spikes/native-transport/Package.resolved` | `05d81bccac07f6abb1e4124949b917e82759fa2739a5caee6c0df7e1fea558d8` |

The CSV has 824 rows: 338 npm/pnpm identities, 421 app Cargo identities, 55 feasibility Cargo identities, four Swift spike pins, and six nested-source records. Registry and Cargo lock checksums were retained. Swift pins are revision-pinned, but no signature verification was performed.

## License inventory

The CSV captures the package license declarations from pnpm metadata / registry metadata and Cargo package manifests. For the four Swift pins, the license was identified from the `LICENSE` file at the exact resolved Git revision: EXIFKit and PathWorks are MIT; Swift Log and SwiftSFTP are Apache-2.0. These Swift dependencies belong to an experiment only.

Nested native source is separately recorded because the wrapper crate declaration does not fully describe the code that may be compiled:

- `libssh2-sys 0.3.3` declares `MIT OR Apache-2.0`; its vendored libssh2 C source has a BSD-3-Clause `COPYING` file.
- `libsqlite3-sys 0.38.1` declares MIT; the app enables `rusqlite/bundled`, which compiles SQLite 3.53.2, dedicated to the public domain.
- `openssl-src 300.6.1+3.6.3` is included by the `vendored-openssl` feature; its vendored OpenSSL 3.6.3 source has an Apache-2.0 license file. The feature is opt-in and is used by `tests/feasibility/cross-build-x86_64.sh` for compile verification.

There are 29 inventory entries declaring MPL-2.0 (24 npm/pnpm entries, including platform variants, and five Cargo records). Cargo license strings are preserved as provided by package metadata; they have not been normalized or legally reviewed. The CSV is a local license list, not a complete attribution notice for a distributable binary. The OpenSSL source archive also contains build-time and auxiliary files that were not individually license-audited.

## Dependency security review

### JavaScript dependencies

- `pnpm audit --json`: **0 advisories** across 338 dependencies at review time.
- `pnpm audit signatures`: **338/338 registry signatures verified**.
- Signature verification supports registry provenance checks; it does not establish that package code is benign. The audit result is specific to JavaScript and does not cover Rust crates or native system libraries.

### Native Rust dependencies

Both Cargo lockfiles resolve `ssh2 0.9.6` to `libssh2-sys 0.3.3`. The locked crate archive checksum is `sha256:0f5eb74291e8691cab524a01274a1b1e7742b1a94f29d8b101d8aadc8372c1cd`; its bundled C source identifies itself as `LIBSSH2_VERSION "1.11.1_DEV"`. Review of that exact cached source found the following upstream fixes absent:

| Finding | Evidence in the locked source | Security context |
|---|---|---|
| CVE-2026-66032 | `libssh2/src/sftp.c`, `sftp_open()` frees `data` before a later response/error path but lacks the upstream `data = NULL` guard. | A malicious SSH/SFTP server can trigger a client crash or potentially code execution. The upstream fix is [commit 5e47761](https://github.com/libssh2/libssh2/commit/5e4776146552d898b9c0e1b313cd093fa8dc92d0). |
| CVE-2026-66033 | `libssh2/src/openssl.c` still computes `cryptlen` from block size, AAD length, and authentication tag without the upstream bounds checks. | AES-GCM negotiation can cause a pre-authentication client crash / denial of service. The upstream fix is [commit a2ed82d](https://github.com/libssh2/libssh2/commit/a2ed82d40964bbc0d64cd717aa0a5a892117d2e6). |
| CVE-2026-66035 | `libssh2/src/transport.c` still computes `decrypt_size = p->total_num - mac_len - 4` without the upstream minimum-length guard. | A malicious server can trigger a pre-authentication heap overflow during Encrypt-then-MAC negotiation. The upstream fix is [commit 42e33d8](https://github.com/libssh2/libssh2/commit/42e33d81577ed4b95d4b4f6f845e5ee8efe5eeb4). |

Ubuntu's advisory describes all three impacts and the affected SSH client behavior ([USN-8722-1](https://ubuntu.com/security/notices/USN-8722-1)); the GitHub advisory for CVE-2026-66035 likewise identifies versions through libssh2 1.11.1 and the upstream fix ([GHSA-v6rf-8q4r-r495](https://github.com/advisories/GHSA-v6rf-8q4r-r495)). The crate source does contain packet-length boundary checks associated with [commit 97acf3d](https://github.com/libssh2/libssh2/commit/97acf3dfda80c91c3a8c9f2372546301d4a1a7a8); that does not address the three findings above.

The application validates SSH usernames to 256 bytes and passwords to 1024 bytes before FFI, mitigating a separate oversized-username issue recorded in ADR-G1. It does not repair these SFTP / cipher-negotiation defects. The two pre-authentication findings are not mitigated by host-key checking or credential validation. The local review did not attempt exploitation or prove exploitability against a built app.

The app and feasibility locks also contain `openssl-src 300.6.1+3.6.3` / OpenSSL 3.6.3. `cargo tree` shows it absent from the default feature graph and present with `--features vendored-openssl`; the cross-build script explicitly enables that feature. OpenSSL published 3.6.5 as a security patch release on 2026-09-29 ([3.6 release notes](https://mirror.openssl-library.org/news/openssl-3.6-notes/), [3.6 vulnerabilities](https://www.openssl-library.org/news/vulnerabilities-3.6/)). This establishes that the locked vendored version predates a security release; individual advisory reachability in the app's OpenSSL API use was not assessed. The default macOS binary's exact dynamic/system crypto linkage was not inspected.

No `cargo-audit`, `cargo-deny`, or `cargo-about` executable is installed, so no RustSec database scan or automated Cargo license policy scan was run. `.github/workflows/ci.yml` currently has no dependency advisory or license scan step. This inventory must not be read as “all dependencies are clear.”

## Validation and limits

Executed successfully:

- `pnpm audit --json` — zero JS advisories reported.
- `pnpm audit signatures` — 338 of 338 registry signatures verified.
- `cargo metadata --locked --format-version 1` for both Rust roots, plus each root with `--features vendored-openssl` — resolved metadata; all resolved registry package records contained a license field.
- `cargo tree --locked -i libssh2-sys` and OpenSSL default/opt-in feature graph inspection.
- `shasum -a 256` on all four lockfiles; CSV structural check found 824 unique rows and no `NOASSERTION` values after pinned-source license identification.

No app build, test suite, RustSec scan, binary link inspection, package signing, notarization, clean-Mac/Gatekeeper test, Intel hardware run, VoiceOver check, or release benchmark was run for this evidence-only task. `pnpm licenses` reported only the current host's 283 package identities; 55 platform-specific optional entries were filled from npm registry license metadata, which still needs confirmation against the exact locked tarballs. This is a lockfile-based inventory and not a CycloneDX/SPDX document or a binary-derived SBOM. Platform frameworks, dynamically linked libraries, build toolchain contents, and the exact set of compiled objects are outside its coverage.

## Risks and next task

The locked libssh2 source has three unresolved security findings; the opted-in vendored OpenSSL build uses 3.6.3, older than the security-patched 3.6.5 release; and Rust advisory/license scanners are absent from the current local toolchain and CI workflow. Preserve the existing lockfiles for this evidence task. The next dependency task is to select or prepare an upstream-compatible `ssh2`/`libssh2-sys` remediation and a reviewed OpenSSL strategy, then rerun Rust advisory/license checks and verify the exact binary-derived SBOM and notices for the release artifacts. The remaining G1-Release signing, notarization, clean-Mac/Intel, VoiceOver, and benchmark gates remain outside this evidence task.
