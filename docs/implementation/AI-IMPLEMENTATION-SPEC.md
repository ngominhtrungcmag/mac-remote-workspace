# AI Implementation Specification

Date: 2026-12-20

This is the execution specification for coding agents working on the reference-adoption plan. The active product is the Rust workspace at the repository root.

## Global constraints

- Product code changes are limited to `crates/workspace-core/**` and `crates/workspace-desktop/**`.
- Add integration tests under the owning crate's `tests/**` directory. Keep unit tests beside the implementation when the API is private.
- Core owns validation, trust, persistence and transport policy. GPUI modules render state and send typed actions.
- Never store or log passwords, private-key bytes, tokens, terminal transcripts or full command lines.
- Never use `StrictHostKeyChecking=no`. Host-key mismatch blocks authentication.
- Never silently overwrite files. Every destructive transfer requires an explicit policy and UI confirmation.
- Preserve all existing dirty and untracked files. Do not reset, stash, commit or push.

## Current ownership map

| Area | Files to inspect first | Agent-owned files for implementation |
|---|---|---|
| Core public API | `crates/workspace-core/src/lib.rs` | `lib.rs` only for module exports and shared types |
| SSH trust and sessions | `ssh.rs`, `terminal.rs`, `trust.rs` | `ssh.rs`, `terminal.rs`, `tests/ssh_sessions.rs` |
| SFTP and transfers | `sftp.rs` | `sftp.rs`, `tests/sftp_transfers.rs` |
| RDP | `rdp.rs`, `rdp-helper/**` | `rdp.rs`, `workspace-desktop/src/rdp_launch.rs`, `rdp-helper/tests/**` |
| Diagnostics and tunnels | `diagnostics.rs`, `tunnel.rs` | those files and focused tests |
| Workspace shell | `workspace-desktop/src/main.rs`, `library.rs`, `components.rs`, `theme.rs` | `library.rs`, `components.rs`, `theme.rs` |
| Host and SSH UI | `home/**`, `network.rs`, `ssh_ui.rs`, `trust_ui.rs` | `home/**`, `network.rs`, `ssh_ui.rs`, `trust_ui.rs` |
| Terminal UI | `terminal_ui.rs`, `accessibility.rs` | those files and UI tests |
| File UI | `files.rs`, `files/local.rs` | those files and UI tests |

Do not edit `main.rs` for feature work unless a new screen, action, or route must be registered. Keep route wiring small and delegate behavior to the owning module.

## Slice 0 — Baseline and contracts

**Goal** establish stable typed state before visual changes.

1. In `workspace-core/src/lib.rs`, export shared `HostId`, `SessionId`, `WorkspaceId`, and redacted display helpers only if equivalent types do not already exist.
2. In `workspace-desktop/src/main.rs`, document the existing `Tab`, `Screen`, and session routing without moving code.
3. Add a focused state test proving that a host profile can select terminal, files and RDP launcher without duplicating credentials.

**Done when** `cargo fmt --all -- --check` and focused workspace-core tests pass.

## Slice 1 — Host context and workspace shell

**Goal** one host selection drives terminal, file browser and diagnostics.

### Files

- `workspace-core/src/lib.rs`
- `workspace-desktop/src/home/metadata.rs`
- `workspace-desktop/src/home/store.rs`
- `workspace-desktop/src/home/metadata_ui.rs`
- `workspace-desktop/src/library.rs`
- `workspace-desktop/src/main.rs`

### Implementation

1. Add a typed `HostContext` containing host identifier, display name, endpoint, username, environment label and selected identity reference. It must not contain secrets.
2. Add `WorkspaceSelection` with `selected_host`, `active_tab`, and optional `active_remote_path`.
3. Make `library.rs` render the connection library with search, groups/tags, environment badge and last-known connection state.
4. Make selection dispatch one typed action consumed by `main.rs`. Do not let child views mutate storage directly.
5. Add explicit loading, empty, disconnected and error states.

### Tests

- host context redaction
- search and group filtering
- selecting a host preserves the active remote path
- missing host produces a visible error state

## Slice 2 — SSH tabs and lifecycle

**Goal** improve the SSH workspace using rulogman and shell-rs interaction patterns.

### Files

- `workspace-core/src/ssh.rs`
- `workspace-core/src/terminal.rs`
- `workspace-desktop/src/ssh_ui.rs`
- `workspace-desktop/src/terminal_ui.rs`
- `workspace-desktop/src/accessibility.rs`

### Implementation

1. Add typed `SessionState` transitions for connecting, awaiting trust, authenticated, disconnected, failed and closing.
2. Keep host-key decision in `ssh.rs`. The UI may display the candidate fingerprint and call accept/reject, but cannot authenticate directly.
3. Add tab model with title, host, state, dirty marker and close confirmation when a PTY is active.
4. Add reconnect action that reuses the host profile but requires a fresh trust check.
5. Add accessible labels and keyboard shortcuts for new tab, close tab, next tab and reconnect.

### Tests

- mismatch rejects authentication
- unknown host pauses before authentication
- reconnect does not bypass trust
- closing an active session terminates the child process

## Slice 3 — SFTP file workspace

**Goal** implement a robust dual-pane file workflow based on R-Shell, Siftlane and Cyberduck patterns.

### Files

- `workspace-core/src/sftp.rs`
- `workspace-desktop/src/files.rs`
- `workspace-desktop/src/files/local.rs`
- `workspace-desktop/src/main.rs` only for route registration

### Implementation

1. Extend `RemoteEntry`, `TransferSnapshot` and `TransferStatus` with stable IDs and timestamps if needed for rendering. Do not include secrets.
2. Add a `FilePaneState` with location, entries, selection, loading flag, error and refresh generation.
3. Add breadcrumbs and parent navigation using `sanitize_remote_path`.
4. Keep transfer execution in `TransferQueue`. The UI submits typed jobs and observes snapshots.
5. Require `ConflictPolicy::Ask` for normal UI transfers. The confirmation dialog must show source, destination, size and direction.
6. Keep `.part` staging, cancellation and cleanup. A canceled or failed transfer must never be displayed as successful.
7. Add keyboard navigation, multi-select and drag/drop only after single-file operations are stable.

### Tests

- path traversal rejection
- malformed listing rejection
- overwrite denied without explicit policy
- cancellation removes or marks the staging file safely
- interrupted transfer is resumable only when the destination policy permits it
- local and remote pane empty/loading/error rendering states

## Slice 4 — Diagnostics, snippets and command palette

**Goal add workflow acceleration without unattended execution.

### Files

- `workspace-core/src/diagnostics.rs`
- `workspace-core/src/ssh.rs`
- `workspace-desktop/src/network.rs`
- `workspace-desktop/src/settings.rs`
- `workspace-desktop/src/main.rs`
- Add `workspace-desktop/src/command_palette.rs`

### Implementation

1. Expose redacted `DiagnosticsReport` stages for DNS, TCP, host-key probe, authentication readiness and SFTP readiness.
2. Add a command palette with navigation commands, connection commands and user-authored snippets.
3. Every snippet requires preview and confirmation. No broadcast command, shell interpolation or AI auto-execution.
4. Redact usernames only where required by existing policy, and always redact secrets and private paths that may contain credentials.

### Tests

- diagnostic report contains no secret-bearing values
- failed stage does not run later authentication
- snippet preview is required before execution
- unknown command is rejected

## Slice 5 — RDP launcher and embedded RDP spike

**Goal maintain safe external RDP while measuring whether embedded RDP is feasible.

### Files

- `workspace-core/src/rdp.rs`
- `workspace-desktop/src/rdp_launch.rs`
- `crates/rdp-helper/**`
- Add `crates/workspace-core/tests/rdp_policy.rs`

### Implementation

1. Keep external launch as the supported product behavior. Pass only typed endpoint and non-secret options.
2. Add launch status distinct from connection status.
3. Implement the helper spike behind a feature flag or separate binary. It must use bounded messages and terminate cleanly.
4. Measure Windows RDP interoperability, NLA/TLS, keyboard, clipboard, resize, HiDPI, multi-display, reconnect and process cleanup.
5. Do not expose embedded RDP in the main UI until the measured gate passes.

### Tests

- invalid endpoint and port rejection
- password never appears in argv or URI
- certificate mismatch blocks connection
- reconnect obeys bounded retry policy
- helper rejects malformed or oversized messages

## Slice 6 — Visual polish and accessibility

**Goal consolidate the UI patterns after behavior is stable.

### Files

- `workspace-desktop/src/components.rs`
- `workspace-desktop/src/theme.rs`
- `workspace-desktop/src/accessibility.rs`
- `workspace-desktop/src/library.rs`
- `workspace-desktop/src/files.rs`
- `workspace-desktop/src/terminal_ui.rs`

### Implementation

1. Standardize panel headers, tabs, badges, progress rows, empty states and destructive confirmations.
2. Use one spacing, typography and color token set in `theme.rs`.
3. Add focus rings, keyboard traversal, accessible labels and announcements for transfer/session state changes.
4. Keep screenshots and visual evidence for UX changes. Do not claim pixel parity with a reference product.

## Agent execution protocol

Each agent must receive one slice and its owned files. The agent must first inspect current code and dirty state, then implement the smallest vertical change. Before handing off, it must report changed paths, tests, security cases, and unverified runtime evidence. It must not modify another slice's owned files or run destructive Git commands.

## Verification matrix

- Every code slice: `cargo fmt --all -- --check` and focused tests.
- Core/session/SFTP changes: `cargo test --locked -p workspace-core`.
- Desktop UI changes: `cargo check --locked -p workspace-desktop` plus focused unit tests.
- SSH trust/session changes: `./run-ssh-fixture.sh`.
- Release-affecting changes: `./build-native.sh`, `./bundle-app.sh`, then copy the verified bundle to `/Applications/Mac Remote Workspace.app` as required by the project instructions.
- Never report GUI, RDP interoperability, signing, notarization or clean-Mac evidence unless it was actually produced.
