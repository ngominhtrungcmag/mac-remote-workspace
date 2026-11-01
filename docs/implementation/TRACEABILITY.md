# P0 Traceability and Security Acceptance (US-016, N4)

Review date: 2026-11-02. Basis: source and test names in `apps/macos/` read directly; "docs claims" were not trusted. Tests were **not re-run** for this review. Status: **verified** = implemented and covered by an automated test that exercises the behavior; **partial** = implemented but test or behavior is incomplete; **missing** = no implementation or no evidence. Abbreviations: SQLRepo = `SQLiteHostRepository.swift`; Trust = `NativeSSHHostTrustService.swift`; SSHT = `NativeSSHTransport.swift`; SFTP = `NativeSFTPTransport.swift`. All source under `apps/macos/Sources/{AppCore,MacRemoteWorkspace}`, tests under `apps/macos/Tests/AppCoreTests`.

## 1. Requirement matrix

| ID | Implementing source | Tests | Status | Note |
|---|---|---|---|---|
| FR-001 / US-001 / TC-001 | SQLRepo, `HostInventoryView`, `HostDetailInspectorView` | SQLiteHostRepositoryTests (create/update/delete, invalid input) | verified | Constraints and invalid input covered |
| FR-002 / US-002 | SQLRepo, `WorkspaceStore`, `OrganizationNameSheet` | SQLiteHostRepositoryTests (workspace/group CRUD, stale versions), WorkspaceStoreTests | verified | |
| FR-003 / US-003 / TC-002 | `NativeInventoryView.visibleHosts` (in-memory filter on name/address/env/workspace/group) | none | partial | Filter lives in the view, untested; no tag or protocol filter; no 1k/10k benchmark (TC-002) |
| FR-004 / US-005 / TC-003 | `KeychainCredentialStore`, SQLRepo credential refs, `CredentialVaultView` | KeychainCredentialStoreTests, CredentialRefMetadataTests (SQLite canary scan) | verified | |
| FR-005 / US-008 / TC-006 | SSHT, `SSHPasswordAuthenticationService`, Keychain askpass helper | SSHPasswordAuthenticationTests, NativeSSHKeychainAskpassTests, NativeSSHTransportTests | partial | Password, key passphrase and agent argv/askpass paths covered; real login only against optional fixture (skips when absent); distinct error codes not asserted end-to-end |
| FR-006 / US-006 / TC-004 / TC-005 | Trust, `KnownHostsViewModel` | NativeSSHHostTrustTests (fail-closed, mismatch recheck, cancel), fixture test if available | verified | "Hard block, no auth" proven at service level; no UI-tampering test (gate 2) |
| FR-007 / US-009 / TC-007 | SSHT, `SSHTerminalView` (SwiftTerm), `SSHSessionViewModel`, `SSHOutputBuffer` | SSHOutputBufferTests, NativeSSHTransportTests (lifecycle, concurrent start, close races) | partial | UTF-8 and bounded output verified; PTY resize and parallel shells not asserted in unit tests |
| FR-008 / US-010 | `SSHSessionLifecycle`, `SSHSessionViewModel` | SSHSessionLifecycleTests | verified | |
| FR-027 / TC-024 | `SSHSessionLifecycle` (exponential backoff, cap, reset) | SSHSessionLifecycleTests (grow/cap, block/allow, overflow) | partial | Backoff verified; jitter and "no retry on invalid credentials" not shown; no command replay test |
| FR-009 / US-011 / TC-008 | SFTP (`sanitizeRemotePath`, listing parser), `SFTPBrowserSheet`, `SFTPBrowserViewModel` | NativeSFTPTests | verified | Unicode/whitespace/control chars; symlink display not explicitly tested |
| FR-010 / US-012 / TC-009 / TC-010 | SFTP, `SFTPTransferQueue`, `TransfersQueueView` | NativeSFTPTests (collision, commit-race, cancel outcome, traversal) | partial | Safe overwrite and honest cancel verified; no 10MB/1GB byte-verification run (TC-009); `.part` verified only through commit tests |
| FR-011 / US-013 | SFTP `deleteFile/deleteDirectory/rename`, `SFTPBrowserViewModel`, confirmation dialog in `SFTPBrowserSheet` | none for delete/rename | partial | Implemented with confirm UI; zero automated tests (security-relevant) |
| FR-012 / US-014 / TC-011 | `SSHSessionRestoreStore` (tab count), `WorkspaceStore` | SSHSessionLifecycleTests (restore round-trip, corrupt file) | partial | Only tab count restored; layout restore minimal; no auto-login by default is by design, not tested |
| FR-013 / US-007 / TC-018 | `RedactedLogger`, diagnostics export (`MacRemoteWorkspaceApp`), `AuditRepository` | RedactedLoggerTests (PEM, passwords, bearer, URL, permissions, report) | partial | **Gap:** `RedactedLogger.shared.log/info/error` has no production call site; audit events are recorded only for `inventory.import`. Redaction logic is correct but the logger and audit trail are not wired to SSH, SFTP, trust or credential events |
| FR-014 / US-004 / TC-012 | `InventoryImportExportService`, `InventoryImportExportSheet` | InventoryImportExportTests (JSON/CSV round-trip, canary, conflict policies, schema, rollback) | verified | |
| TC-017 | SQLRepo migrations (backup before upgrade, future-version reject, ROLLBACK) | SQLiteHostRepositoryTests (v1/v2/v3 upgrade, backup, future schema); import rollback test | partial | No injected mid-migration failure test |
| FR-015 / US-015 / TC-013 | `AppDestination` shortcuts, 68 `accessibilityLabel` uses, `EnvironmentBadge` | AccessibilityTests, AppDestinationTests | partial | Metadata (shortcuts, titles) tested; no keyboard-only or VoiceOver run (manual evidence missing) |
| FR-025 / TC-023 | SQLRepo (usage count, delete blocked while shared), `CredentialVaultView` | CredentialRefMetadataTests | verified | Orphan secret cleanup UX not tested |
| FR-026 | `SSHTerminalView` (OSC 8 links and OSC 52 ignored) | none | implemented-local | `TerminalSecurityPolicy` (AppCore): OSC 52 clipboard denied; Cmd-click opens only validated http/https after confirmation of full URL; `TerminalSecurityPolicyTests` (TC-019) |
| FR-028 / TC-016 | `SSHSessionSheet` (willTerminate close), `SSHSessionViewModel` sync close | NativeSSHTransportTests (close races) | partial | SSH child cleanup covered; no quit prompt or cancel for running SFTP transfers found |
| US-016 / NFR-011 / TC-020 | `apps/macos/bundle-app.sh` (ad-hoc), `scripts/release-macos.sh` (this task) | none | missing | No Developer ID signature, notarization or clean-Mac evidence exists. Tooling is ready but was not executed (no credentials, no Apple contact) |
| TC-014 / TC-015 / TC-019 / TC-021 / TC-022 | P1 or cross-cut | RDP launcher, local tunnel, diagnostics and snippet tests exist | out of N4 | TC-019 missing (see FR-026) |

## 2. Security acceptance checklist (docs/09-security.md section 10 and STRIDE)

| Gate / ID | Result | Evidence or gap |
|---|---|---|
| Gate 1 SQLite secret scan | verified | `testSQLiteFileContainsReferenceButNotSecretCanary`; export canary test. Gate also lists "no private key blocks" and logs: logs not scanned |
| Gate 2 mismatch cannot reach auth | partial | Service-level fail-closed tests; SSH args force strict host checking (`testBuildSSHArgumentsEnforcesStrictIsolation`). No test tampering with UI state |
| Gate 3 RDP no secret in argv/profile/log | partial | RdpLauncher/RdpCredentialResolver/RdpHelperSecurity tests exist (P1/P2 scope, not re-reviewed here); no log scan |
| Gate 4 malformed remote filenames | verified | `testSanitizeRemotePath...`, `testDownloadRejectsPathTraversalFilenameBeforeConnecting`, listing whitespace test |
| Gate 5 OSC 52 cannot touch clipboard | partial | Implemented as ignored in `SSHTerminalView`; no automated test (view code, SwiftTerm delegate) |
| Gate 6 disconnect/quit clears handles; transfers have terminal status | partial | Close-race tests and honest transfer outcome tests; quit-with-active-transfer unhandled |
| Gate 7 Gatekeeper on clean Mac | missing | No signed/notarized artifact |
| SEC-T01 typed service boundary | partial | Input validation tests (host/port/username/endpoint); no tamper-style test |
| SEC-T02 Keychain, opaque refs | verified | KeychainCredentialStoreTests, askpass argv/env tests |
| SEC-T03 host-key strictness | verified | Trust tests (see FR-006). Note: tag is also used loosely on auth and import tests |
| SEC-T04 SFTP path traversal | verified | NativeSFTPTests |
| SEC-T05 transfer temp/rename | partial | Commit/collision tests; no interrupted large-transfer test; TOCTOU limitation not disclosed in UI |
| SEC-T06 RDP no secret argv | partial | See gate 3 |
| SEC-T07 local DB | partial | 0600 file permission test (`testDatabaseFilePermissionsAreRestricted`) plus canary scan; backup also 0600 in code |
| SEC-T08 supply chain | missing | No SBOM, license inventory, or advisory scan; `Package.resolved` untracked; FreeRDP xcframework vendored |
| SEC-T09 terminal escapes/links | partial | See gate 5 |
| SEC-T10 tunnel loopback | verified | `testLocalTunnelValidationAndArgumentsAreLoopbackOnly`, echo/teardown test |
| Section 8 privacy: no telemetry | verified by review | No network code outside SSH/RDP; not tested |
| Section 9 hardened runtime/notarization | missing | Script and entitlements added, not executed |

## 3. Top gaps (priority order)

1. TC-020 / gate 7: no Developer ID signed, notarized, clean-Mac-verified build (needs credentials and a clean Mac).
2. FR-013: RedactedLogger and audit trail not wired to operational events (only `inventory.import`); host-key rotation audit (docs/09 section 4) absent.
3. FR-011: SFTP delete/rename have no automated tests.
4. FR-028 / TC-016: no quit prompt or cancellation for running SFTP transfers.
5. FR-003 / TC-002: search untested, no tag/protocol filter, no 1k/10k performance record.
6. TC-009 / TC-007 / TC-013: no large-file, PTY resize/parallel shell, or VoiceOver evidence.
7. FR-026 / TC-019 / gate 5: closed by `TerminalSecurityPolicy` + tests (SwiftTerm delegate wiring is not UI-tested).
8. SEC-T08: SBOM, license inventory, advisory scan, tracked `Package.resolved`.

## 4. Release tooling note

`scripts/release-macos.sh` signs nested code, `RdpSessionHelper`, the main executable and the bundle with Hardened Runtime and `scripts/MacRemoteWorkspace.entitlements` (empty), then runs `notarytool submit --wait`, `stapler`, and `spctl`. It is dry-run unless `DEVELOPER_ID` is set, and skips notarization unless `NOTARY_PROFILE` is set. It was only exercised in dry-run mode (`bash -n` plus a fake bundle); nothing was signed or submitted. `bundle-app.sh` still applies an ad-hoc `codesign --deep`, which the release script overrides with `--force`. Open item for the RDP owner: confirm all FreeRDP code is statically linked or placed under `Contents/Frameworks` so it is signed inside-out; if a nested dylib is not signed with the same Team ID, hardened runtime will need `disable-library-validation`.
