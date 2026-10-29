# AGENTS.md — Mac Remote Workspace

## Mission
Build a macOS-first local-first SSH/SFTP desktop application based on the Design Kit v1.0. Prioritize safe, working vertical slices over simulated UI. React 19 + TypeScript + Tauri 2 + Rust + SQLite + macOS Keychain.

## Required reading (in order)
1. `README.md`, `docs/README.md`, and `docs/00-document-guide.md`
2. `docs/01-vision-prd.md`, `docs/02-srs.md`
3. `docs/05-architecture.md`, `docs/06-data-model.md`
4. `docs/07-protocols-sessions.md`, `docs/08-ipc-contracts.md`
5. `docs/09-security.md`, `docs/10-test-plan.md`
6. `docs/12-roadmap-backlog.md`, `docs/13-adr-risks.md`, `docs/16-implementation-blueprint.md`
7. Read `docs/implementation/IMPLEMENTATION_PLAYBOOK.md` and the scoped task under `docs/implementation/` before implementation.

The design references `specs/schema.sql`, `specs/ipc.types.ts`, `checklists/release-gates.md`, and `checklists/requirements-traceability.csv`, but those annex files were not included in the supplied source. See `README.md`; do not assume they exist.

## Project boundaries
- **MVP P0**: host/group/workspace inventory, SQLite, Keychain, strict host-key verification, SSH PTY terminal, SFTP browser/transfers, session lifecycle, tests, macOS beta.
- **P1**: external RDP launcher, SSH tunnel, import/export metadata, diagnostics. These are not MVP blockers.
- **P2**: embedded RDP, multi-monitor, metrics, plugin ecosystem. Do not implement until requested.
- No cloud backend, login, telemetry, server-installed agent, AI auto-execution, or arbitrary remote shell command APIs in MVP.

## Architectural rules
- UI React components never access SQLite/Keychain/SSH directly. Call a typed Tauri IPC facade.
- Rust commands validate all inputs and enforce host/operation policy independently of UI checks.
- Domain services behind traits for SSH transport, SFTP transport, secret store and host repository.
- All DB schema modifications through versioned migrations; foreign keys enabled on each connection.
- Use bounded queues, cancellation and explicit session lifecycle. Do not run blocking libssh2 on the UI thread.
- Any spec artifacts created from the design are baseline, not necessarily drop-in production implementation. Reconcile mismatch through small ADRs and contract tests.

## Never do
- Never put passwords, private keys, passphrases, auth tokens or terminal transcripts into SQLite, logs, exports, crash reports, git or process argv.
- Never use `StrictHostKeyChecking=no`, silently trust unknown SSH hosts, or permit auth on host-key mismatch.
- Never turn SFTP remote paths into shell commands. Never silently overwrite remote/local files.
- Never add broad shell/FS permissions to bypass Tauri capability checks.
- Never invent passing tests, signed builds, performance numbers or screenshots.
- Never run against production servers during development or testing unless expressly authorized and scoped.
- Never modify another agent's file ownership area or merge a failed PR without review.

## Ownership during parallel work
- Coordinator: architecture, ADR, package setup, IPC contract, lockfiles, integration, release branch.
- Rust engineer: `apps/desktop/src-tauri/src/**`, Rust integration tests, migrations (unless coordinator assigns specific migration).
- Frontend engineer: `apps/desktop/src/**`, packages UI, renderer tests.
- QA engineer: `tests/**`, fixture test server, security test cases, CI test pipelines, reports.
- Shared files (`package.json`, `pnpm-lock.yaml`, Cargo manifests, Tauri configuration, IPC contracts) must have a single assigned owner per PR.

## Definition of Done for every task
1. Links to US/FR/TC or SEC IDs and declares exact in-scope/out-of-scope paths.
2. Real behavior and required error/empty/loading states exist; no silent fake data.
3. Appropriate tests updated, including negative/security cases.
4. `pnpm typecheck`, lint, tests, production frontend build; Rust `cargo fmt --check`, `cargo clippy`, `cargo test` executed where applicable (document any unavailable command).
5. Screenshots for UX changes and evidence from a real test SSH/SFTP server for protocol changes.
6. PR summary includes paths changed, commands, results, risks, and known limitations.
7. No new credentials in repos or logs. Host-key failure rejects authentication.

## Local macOS install after the final task
- At the end of the final task in a work session, build the native app with `apps/macos/build-native.sh -c release`, assemble a runnable `.app` bundle from the release executable and required resources, and install it to `/Applications/Mac Remote Workspace.app` (use the current user's Applications folder only if `/Applications` is not writable).
- Launch the installed app and confirm it opens; report the build/install path and any validation limitation. Do not claim signing or notarization unless verified.
- Keep this local workflow local: do not commit or push personal install artifacts or agent workflow changes unless explicitly requested.

## Work method
- Deliver ONE vertical slice/PR at a time. Run needed feasibility spikes BEFORE depending on a library.
- For architectural conflicts, stop the affected change only and propose an ADR; do not arbitrarily ignore requirements.
- For each task, return: `Summary`, `Requirement IDs`, `Files`, `Validation`, `Evidence`, `Risks`, `Next task`.

## Squad Collaboration

This project uses squad for multi-agent collaboration. Run `squad help` for all commands and usage guide.
