# Mac Remote Workspace — Implementation Playbook

Date: 2026-12-19. Active product target: the Rust/GPUI Cargo workspace in the repository root. The former SwiftPM/Xcode implementation has been removed from the product tree. The original Design Kit and React/Tauri implementation are historical records only.

## Delivery strategy

Ship one tested Rust/GPUI vertical slice at a time. Treat `README.md` and the active task document as the implementation baseline. Do not report a feature complete based on the historical Tauri or Swift implementation, a mock, or a plan. Requirements and test IDs remain traceable to D01–D16, while Rust services and macOS behavior define the implementation.

## Current baseline

The Rust workspace currently contains GPUI navigation and host inventory, SQLite metadata persistence, strict OpenSSH host-key trust handling, a PTY session surface, SFTP browsing/transfers, and an external RDP launcher. This is a partial implementation baseline, not P0 completion. See `README.md` and the current Rust source/tests for exact behavior.

## Native delivery sequence

| Slice | Requirement IDs | Deliverable | Acceptance gate | Status |
|---|---|---|---|---|
| N0 — Rust baseline | US-024, US-001/002, FR-001/002/015 | GPUI shell, host/workspace metadata, SQLite migrations, macOS build/test path | Cargo workspace tests and Rust app build; no claim beyond observed app behavior | Current partial baseline; continue from `crates/**` |
| N1 — Credentials and SSH authentication | US-005/008, FR-004/005/025, SEC-T03, TC-003/006/023 | Keychain references, explicit credential form and supported authentication, cleanup/rebind behavior | Secret canary absent from SQLite/logs/argv; auth only after strict host trust; denied/locked Keychain handled | Implemented 2026-10-30: Keychain store, credential-ref CRUD, Security → Credentials UI, askpass password/passphrase auth; fixture evidence in run-ssh-fixture.sh. Updated 2026-11-02: OSStatus mapping (errSecAuthFailed/InteractionNotAllowed/UserCanceled/ItemNotFound), distinct user messages, save aborts before any SQLite write, Vault delete keeps metadata when Keychain delete is denied, askpass missing item exits non-zero with empty stdout (no empty-password fallback) are unit-tested. Updated 2026-11-02 (post-N4 fixes): the ephemeral-password path now goes through the injected `CredentialSecretStore` (`create(reference:secret:)` is a protocol member) and `testEphemeralPathAbortsOnDeniedLockedCancelledWithoutLeak` covers denied/locked/cancelled with no leak. Manual-only: real Keychain ACL prompt Deny/Cancel/locked-keychain flows |
| N2 — Session and terminal lifecycle | US-009/010/014, FR-007/008/012/027/028, TC-007/011/016/024 | Multiple managed SSH sessions, terminal surface, resize, cancellation, restoration placeholders | Disposable OpenSSH fixture; bounded output; no command replay or orphan subprocess | Implemented; automated + loopback-fixture evidence (PTY/resize/UTF-8/cleanup, backoff, placeholder restore). 2026-11-02: 4 parallel sessions isolation + resize (SSHPTYParallelSessionTests), backoff jitter and throttle on every failure incl. invalid credentials, no-replay tests (SSHReconnectPolicyTests). Not yet verified: interactive GUI tab/restore flow and real reconnect-storm UI |
| N3 — SFTP and safe transfers | US-011/012/013, FR-009/010/011, TC-008/009/010 | Native SFTP browse, queue, cancellation, collision and overwrite flow | Disposable SFTP fixture; interrupted transfer never appears successful or silently overwrites | Implemented 2026-10-30: NativeSFTPClient over /usr/bin/sftp batch mode, breadcrumb navigation, directory listing parser, atomic staging .part transfers, collision prevention on overwrite=false, SFTPTransferQueue (max 2 concurrency), Transfers view, live loopback fixture round-trip verified in run-ssh-fixture.sh. 2026-11-02: 10 MB/1 GB SHA-256 round-trip and mid-transfer cancel safety (SFTPLargeTransferTests, fixture) |
| N4 — P0 completion and release hardening | US-003/004/007/015/016, FR-003/013/014/015, TC-001/002/012/013/017/018/020 | Import/export, accessibility, redacted diagnostics, migration recovery, signed beta | Traceability review, security acceptance, clean-Mac signing/notarization evidence | Rust implementation is active. Open: signed/notarized clean-Mac evidence (TC-020), runtime accessibility evidence, Windows RDP interoperability and advisory/license review |
| P1 — Workflow additions | US-017–020, US-026–029, FR-016–020 | External RDP, local tunnel, ProxyJump, diagnostics, confirmed snippets and command palette | Feature-specific security and disposable-server evidence; ProxyJump host trust per hop | Implemented: external RDP launcher, loopback local tunnel, ProxyJump with per-hop trust, diagnostics, snippets (merged to dev) |
| P2 — Feasibility-gated extensions | US-021–023, US-030–032, FR-021–024 | Embedded remote desktop, serial, metrics, optional data sources/plugins | Separate compatibility/security gate and explicit go/no-go | Rust `rdp-helper` provides the bounded offline helper protocol. Real Windows RDP interoperability, clipboard, resize, HiDPI and reconnect remain open gates |

This plan does not claim that every old roadmap item is in the native application. ProxyJump is P1 per the current user instruction; each hop requires independent host-key verification.

## Dependencies and ownership

- The sole active product code path is `crates/**`. Do not extend React/TypeScript packages, Tauri configuration, or the old TypeScript IPC contract.
- Keep GPUI presentation separate from typed `workspace-core` service boundaries. Core owns validation, persistence, trust decisions, and transport policy.
- Coordinate before changing shared app-shell files, SQLite migrations, the session coordinator, SSH session UI, or service contracts. Use isolated worktrees for parallel tasks; do not overlap a shared-file owner.
- The design-kit source and older prototype ADRs are provenance only. They may support historical claims but do not establish native behavior or test status.

## Native validation baseline

From the repository root:

```sh
cargo fmt --all -- --check
cargo test --locked --workspace
./build-native.sh
./bundle-app.sh
```

For SSH host-trust/session work, use the disposable loopback fixture:

```sh
./run-ssh-fixture.sh
```

Run the applicable commands for each slice and report unavailable checks. Do not run against production hosts. Protocol changes need real disposable-server evidence; UX changes need native screenshots and accessibility review. Do not invent test results or signing evidence.

## Definition of Done

Each task must cite US/FR/TC/SEC IDs and exact in-scope/out-of-scope paths; implement real behavior and error/empty/loading states; add relevant Rust tests including negative/security cases; run applicable Cargo build, tests, bundle and fixture; update docs/traceability; review the diff; and report `Summary`, `Requirement IDs`, `Files`, `Validation`, `Evidence`, `Risks`, and `Next task`. Host-key failure must reject authentication.
