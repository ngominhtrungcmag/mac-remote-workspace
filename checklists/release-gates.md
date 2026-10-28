# Release gates

Derived from D10–D12, `AGENTS.md`, and `docs/adr/g1-gate-split-and-dependency-mitigation.md`. Gate `G1` is split into **`G1-Local`** (local technical & security feasibility + Iterations 01–06 product implementation verified on Apple Silicon `arm64` + `x86_64` cross-compilation) and **`G1-Release`** (Iteration 07 external signing, notarization, physical Intel Mac runtime, and clean-Mac Gatekeeper verification).

## Gate G1-Local & Iterations 01–06 Local Acceptance (Verified on arm64 + x86_64 cross-compile)

- [x] Link every in-scope FR/NFR/SEC requirement to a story and acceptance evidence in `checklists/requirements-traceability.csv` (`python3 -m unittest discover -s tests/baseline -v`).
- [x] Run versioned SQLite migrations transactionally; enable foreign keys on every connection; verify rollback and `0600` pre-upgrade backup recovery (`FR-001`, `FR-002`, `NFR-010`, `TC-001`, `TC-017` in `apps/desktop/src-tauri/tests/app_core_integration.rs`).
- [x] Persist host/group/tag/profile inventory and search with required validation and no secrets in SQLite (`FR-001`–`FR-004`, `FR-025`, `US-001`–`US-005`, `TC-001`–`TC-003`, `TC-023`, `SEC-T02`, `SEC-T07`).
- [x] Store secret values only in macOS Keychain (`org.macremoteworkspace.vault`); verify `OSStatus` locked/denied classification and sentinel absence from database, logs, exports, and argv (`FR-004`, `NFR-004`, `NFR-012`, `TC-003`, `TC-018`, `SEC-T02`).
- [x] Verify unknown SSH host identity before authentication; reject mismatches with no auth attempt; enforce challenge nonce/expiry and single-use confirmation tokens (`FR-005`, `FR-006`, `US-006`, `TC-004`–`TC-006`, `SEC-T01`, `SEC-T03`).
- [x] Exercise SSH PTY, UTF-8, resize, interruption, manual reconnect, bounded streams, cancellation, and teardown without replay or worker leaks (`FR-007`, `FR-008`, `FR-027`, `FR-028`, `TC-007`, `TC-016`, `TC-024`, `SEC-T09`).
- [x] Test SFTP listing and mutations with Unicode/control names, symlinks, permissions, conflicts, interruption, cancel, unrecovered outage cleanup, and safe target handling (`FR-009`–`FR-011`, `US-011`–`US-013`, `TC-008`–`TC-010`, `SEC-T04`, `SEC-T05`).
- [x] Restore layout as disconnected placeholders; never auto-connect or replay terminal input (`FR-012`, `US-014`, `TC-011`).
- [x] Verify structured redacted audit/error metadata, allowlisted `https:`/`mailto:` URL policy, OSC-52 terminal escape stripping, narrowed Tauri capabilities (`core:event:default`), and no terminal recording by default (`FR-013`, `FR-026`, `TC-018`, `TC-019`, `SEC-T01`, `SEC-T07`, `SEC-T09`).
- [x] Run macOS `arm64` build/test and `x86_64-apple-darwin` cross-compilation (`tests/feasibility/cross-build-x86_64.sh`) plus local disposable OpenSSH/SFTP fixture integration (`tests/integration/ssh-sftp/run-local.sh`).

## Gate G1-Release & Iteration 07 Distributable Beta Gates (Pending External Credentials / Hardware)

- [ ] Pass manual human keyboard-only and VoiceOver assistive-technology audit across all primary journeys (`FR-015`, `NFR-007`, `US-015`, `TC-013`).
- [ ] Build `.app` and `.dmg` artifacts for each release architecture; verify executable architecture, bundle ID/version, and minimum macOS version, then record SHA-256 checksums for the final notarized artifacts in the release manifest (`US-016`, `NFR-008`, `NFR-011`, `TC-020`).
- [ ] Execute physical Intel (`x86_64`) runtime verification and minimum supported macOS version matrix (`NFR-008`, `TC-020`), plus full cold-start/p95/soak/10k-host benchmarks (`NFR-001`–`NFR-003`, `NFR-013`).
- [ ] Sign with Apple Developer ID Application certificate, enable Hardened Runtime, notarize with `xcrun notarytool`, staple with `xcrun stapler`, and verify `spctl --assess` Gatekeeper acceptance on a clean Mac (`US-016`, `NFR-011`, `TC-020`, `SEC-T08`).
- [ ] Complete final release SBOM, third-party license bundle, and upstream `libssh2-sys` / `openssl-src` advisory clearance before public binary distribution (`NFR-004`, `SEC-T08`).

## Deferred scope and exclusions

- FR-014 / US-004: metadata import/export is P1 implementation scope under the project boundary, although D02 labels FR-014 MUST and D12 labels US-004 P0. Preserve those source labels in traceability; do not treat the feature as a P0 beta blocker.
- FR-016 / US-017: external RDP launcher is P1 and excluded from P0 acceptance. FR-021 / US-021: embedded RDP is P2 and excluded from P0 acceptance. No RDP behavior is claimed by these gates.
- FR-017–FR-020 remain P1; FR-022–FR-024 remain P2. They require separately approved scope and their source acceptance evidence before release claims.

## Evidence rule

Only check a gate after attaching reproducible command output, test evidence, or a reviewed manual acceptance record. Do not infer protocol, signing, notarization, performance, or accessibility success from a build or mock UI alone.
