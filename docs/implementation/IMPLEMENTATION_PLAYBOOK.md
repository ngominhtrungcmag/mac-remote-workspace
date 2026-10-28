# Mac Remote Workspace — Implementation Playbook

Date: 2026-10-26. Source of truth: the extracted D01–D16 documents in `../` and the original Markdown/Word/PDF source in `../reference/`. The design references SQL, IPC-type, and checklist annexes that were not included in the supplied source; see the repository `README.md`. This file operationalizes the original D12/D16 plan; the Design Kit takes precedence for detailed requirements.

## Core delivery strategy
Vertical slices + GitHub issues + one PR per slice. The MVP is complete only when an actual signed/macOS beta has passed local SSH/SFTP integration, host trust, Keychain and file transfer safety tests. Screenshots/mocks are not proof of protocol support.

## Priorities / estimated effort
| Iteration | US / FR | Deliverable | Gate | Current Status (2026-10-27) |
|---|---|---|---|---|
| 00 — Feasibility | SP-01/SP-02/SP-03 | Tauri React app builds on macOS; libssh2/alternative connects to disposable server; Keychain proof; document signing risks | Go/no-go ADR (`G1-Local` / `G1-Release`) | **G1-Local: GO** (`docs/adr/g1-gate-split-and-dependency-mitigation.md`); `G1-Release` deferred to Iteration 07 |
| 01 — Foundation | US-001/002/003, FR-001/002/003 | UI shell; persistent host/group/workspace CRUD; versioned SQLite migrations; typed IPC | CRUD persisted across restart + tests | **Implemented & Verified Locally** (`apps/desktop/src-tauri/src/repository/`, `tests/app_core_integration.rs`) |
| 02 — Secrets & identity | US-005/006, FR-004/006/025 | Keychain secret refs, host key challenge, rejection and mismatch blocking | Auth never attempted on unknown/rejected/mismatch until explicitly approved verified fingerprint | **Implemented & Verified Locally** (`apps/desktop/src-tauri/src/adapters/keychain.rs`, `ssh.rs`) |
| 03 — SSH | US-008/009/010, FR-005/007/008/027/028 | SSH login, PTY terminal, streams, tab lifecycle, resize, interruption and manual reconnect | Real ephemeral SSH integration; no hang or leaked worker on disconnect | **Implemented & Verified Locally** (`apps/desktop/src-tauri/src/adapters/ssh.rs`, `tests/app_core_integration.rs`) |
| 04 — SFTP | US-011/012/013, FR-009/010/011 | File listing, navigation, safe upload/download queue, cancel, transfer progress and overwrite confirmation | Real SFTP server tests including interrupted upload, symlink and conflict | **Implemented & Verified Locally** (`apps/desktop/src-tauri/src/adapters/sftp.rs`, `tests/app_core_integration.rs`) |
| 05 — Workspace UX | US-014/015, FR-012/015 | Tabs, session restoration without secret auto-connect, shortcuts, error/empty states, accessibility | Human keyboard UX review + renderer tests | **Implemented & Verified in Vitest** (`apps/desktop/src/App.tsx`, `App.test.tsx`); manual VoiceOver in Iteration 07 |
| 06 — Hardening | US-007/016, SEC-* | Secrets scanning, capabilities audit, perf, integration, usability, metadata import/export if scope allows | Release checklist + smoke test | **Implemented & Verified Locally** (`apps/desktop/src-tauri/src/security/`, `capabilities/default.json`) |
| 07 — Release | US-016, NFR-011 | arm64/x86_64 macOS beta, codesign/notarization when Apple credentials available, release notes | Gatekeeper on clean Mac, published checksums + licenses | **Pending External Gate (`G1-Release`)** (Apple Developer ID signing, notarization, physical Intel/clean Mac) |

Post-MVP: external RDP first (P1), SSH local tunnel, diagnostics; embedded FreeRDP is a separate P2 spike with explicit go/no-go.

## Dependency flow
00 -> 01 -> 02 -> 03 -> 04 -> 05 -> 06 -> 07. Frontend UI mock/design can work alongside protocol spikes, but do not merge integration claiming real behavior until Rust adapter tests pass. Split SSH channel and SFTP worker responsibilities only after shared session contract is stable.

## Suggested project layout
```
mac-remote-workspace/
  AGENTS.md
  docs/                       # Copy Design Kit docs unchanged initially
  specs/                      # Baseline schema/types; integrate through migrations/generated contracts
  apps/desktop/src/           # React presentation/features
  apps/desktop/src-tauri/     # Rust runtime/security/commands/adapters
  packages/ipc-contract/     # Shared TS request/response/event contract
  packages/design-tokens/    # Optional reusable design tokens
  tests/integration/ssh-sftp/ # Disposable fixtures only
  tests/e2e/macos/            # Native macOS tests
  .github/workflows/
```

## Dependency and ownership rules
- Agent concurrency: 1 coordinator + up to 2 implementation agents + 1 QA/reviewer; never have two agents modify Rust session registry, `Cargo.toml`, lockfiles or contract definitions simultaneously.
- Branch per task: `feat/host-inventory`, `feat/keychain-host-trust`, `feat/ssh-terminal`, `feat/sftp-transfer`; integrate sequentially by dependency.
- For shared changes, require coordinator-owned PR; frontend uses interface/mocks until contract lands.
- Run CI on PR and local macOS native verification for core native features.

## Example acceptance scenarios
1. Adding Ubuntu host persists after quitting/reopening app without network access.
2. Saving credential writes only opaque reference to SQLite; canary plaintext absent in DB/log/export.
3. First SSH connection displays server fingerprint and blocks authentication pending explicit decision.
4. Unexpected host-key change refuses the connection; never silently offers “connect anyway”.
5. SSH terminal handles Unicode input/output, resizing, 10-session bounded-load prototype, disconnect/reconnect failures.
6. SFTP uploads to temporary target and renames where server semantics permit; overwrite requires explicit confirmation; failed/cancelled job is never marked successful.
7. Restored tabs are disconnected placeholders until user reconnects.
8. Packaging and installation on a clean Mac pass available Gatekeeper/signing checks.

## CI/verification baseline
- `pnpm lint`, `pnpm typecheck`, `pnpm test`, `pnpm build` (scripts created by bootstrap task)
- `cargo fmt --manifest-path apps/desktop/src-tauri/Cargo.toml -- --check`; run macOS Cargo builds/checks/tests through `scripts/with-fixed-openssl.sh`
- React/UI: Vitest and Playwright with IPC mocks.
- Tauri desktop: WebdriverIO `@wdio/tauri-service` smoke and Rust integration against a disposable OpenSSH/SFTP fixture. Never treat browser-only Playwright tests as end-to-end verification of Keychain/SSH.
- macOS release: signed + notarized app when credentials available, verify on clean machine. Inability to notarize is a release blocker, not reason to disable Gatekeeper.

## Definition of Done
An issue is done only if tested behavior matches its FR/TC, tests run with evidence, PR diff reviewed, security constraints met, documentation updated, and no unrelated code change. A phase gate must be explicitly recorded with link(s) to accepted PR(s).
