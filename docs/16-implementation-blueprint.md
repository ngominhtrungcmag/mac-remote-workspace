# D16 — Implementation Blueprint and Repository Layout

## 1. Monorepo proposed tree

```text
mac-remote-workspace/
├── apps/
│   └── desktop/
│       ├── src/
│       │   ├── app/                   # bootstrap, routes, shell
│       │   ├── features/
│       │   │   ├── inventory/
│       │   │   ├── workspaces/
│       │   │   ├── credentials/
│       │   │   ├── terminal/
│       │   │   ├── sftp/
│       │   │   ├── transfers/
│       │   │   ├── rdp-launcher/      # P1
│       │   │   └── settings/
│       │   ├── shared/ui/
│       │   ├── shared/validation/
│       │   └── shared/ipc/
│       └── src-tauri/
│           ├── capabilities/
│           ├── migrations/
│           ├── src/
│           │   ├── commands/
│           │   ├── domain/
│           │   ├── repository/
│           │   ├── services/
│           │   ├── adapters/ssh/
│           │   ├── adapters/sftp/
│           │   ├── adapters/keychain/
│           │   ├── adapters/rdp/      # P1
│           │   ├── runtime/
│           │   └── security/
│           └── tauri.conf.json
├── packages/
│   ├── ipc-contract/                 # TypeScript contract + schemas
│   └── design-tokens/
├── docs/                              # this design set, ADRs
├── tests/
│   ├── fixtures/
│   ├── integration/ssh-sftp/
│   ├── e2e/macos/
│   └── security/
├── .github/workflows/
└── scripts/
```

## 2. Implementation conventions

**Frontend:** React 19 + TypeScript strict. Data-fetching and IPC commands in hooks/services, view components presentation-focused, no secrets in global state/devtools. Prefer React Compiler compatibility, avoid unnecessary manual memoization; component tests + accessibility.

**Rust:** module isolation, traits for SecretStore/SSH/SFTP/HostRepository, typed errors, no panic on untrusted input, careful cancellation/Drop. Avoid generic shell command executor in app core.

**IPC:** `packages/ipc-contract` defines request/response/event TS interfaces; Rust serde types need contract parity tests. All `invoke` calls via typed facade with explicit command map, no direct invocation scattered across UI components.

**Migrations:** SQL versioned migrations + transactional tests, before/after fixture snapshots; DB foreign keys on per connection.

**Error semantics:** stable `AppErrorCode` enum and mapping to localized user messages; error wrapping in Rust preserves internal cause for redacted logs without leaking data.

## 3. Suggested technology decisions

| Layer | Candidate | Why / caveat |
|---|---|---|
| Desktop shell | Tauri 2 | macOS packaging, Rust backend; IPC policy review necessary |
| UI | React 19, TS, Vite | Developer productivity, maintainable components |
| Terminal emulator | xterm.js | PTY browser rendering; OSC/security tests necessary |
| Local DB | SQLite, sqlx/rusqlite candidate | Mature local storage; choose based on Rust async/blocking model |
| SSH/SFTP | ssh2/libssh2 initially | SSH agent, known_hosts, SFTP; worker thread discipline |
| Secrets | macOS Security.framework Keychain adapter | OS-level protection, access-control prompts |
| RDP P1 | Approved external RDP client | Don't store secrets in process args |
| RDP P2 | FreeRDP prototype | Native rendering/signing/input risks, spike-gated |
| Testing | Rust tests, Vitest, Playwright/macOS native smoke | Multiple levels; Playwright alone cannot validate RDP/Keychain |

Versions intentionally not pinned in a planning document. Pin in lockfile after compatibility spike; do not assume latest version will build on minimum macOS target.

## 4. Setup prerequisites

Xcode command line tools, Rust toolchain (rustup), Node supported LTS, pnpm, Tauri build prerequisites, optional Homebrew for libssh2/OpenSSL build testing. Provide `.tool-versions`/Volta/engines and reproducible bootstrap script after selecting exact versions.

## 5. Incremental first-implementation slices

- **Slice A:** UI shell + Host CRUD + SQLite + tests. Demonstrate no SSH yet.
- **Slice B:** Keychain wrapper + HostKeyPolicy + SSH handshake with local OpenSSH integration test.
- **Slice C:** PTY streaming + resize + cancellation + 10 concurrent sessions.
- **Slice D:** SFTP remote listing + transfer engine + collision tests.
- **Slice E:** import/export, UX accessibility, signed release and Gatekeeper smoke.

## 6. GitHub agent-ready task contract

A coding agent may implement a task only with: `requirement IDs`, path ownership, test/acceptance expectations, security constraints, out-of-scope and review checklist. Avoid prompts such as “implement the full app” and avoid hidden auto-execution privileges.

Example:

```text
Implement US-006 / FR-006 in Rust app core.
Scope: host key verification BEFORE credential retrieval/authentication.
Constraints: unknown requires UI trust challenge; mismatch is hard stop;
never auto-trust, never log secrets; create tests TC-004 and TC-005.
Do not modify RDP, transfer or telemetry modules. Return exact files changed,
commands executed, test results, unresolved risks and screenshots if UX changed.
```

## 7. Implementation readiness checklist

- [ ] ADR-001–009 reviewed by maintainer.
- [ ] SP-01–03 POC reports attached.
- [ ] Requirement IDs assigned to tracked GitHub issues.
- [ ] Test infrastructure creates real SSH/SFTP test server.
- [ ] CI contains secret scanner, package audit and code sign plan.
- [ ] Project license/third-party notices approved before publishing.
