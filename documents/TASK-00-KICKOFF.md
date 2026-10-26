# TASK-00 — Kickoff for AI coding agent

You are the lead engineer for **Mac Remote Workspace**, an open-source, macOS-first, local-first desktop SSH/SFTP manager. Our approved baseline documents are present in `README.md`, `docs/`, `specs/`, `diagrams/`, `checklists/` and `AGENTS.md`.

## One-task-only instruction
Implement **Iteration 00: feasibility + reproducible bootstrap**. Do NOT implement inventory/SSH UI/SFTP/RDP/cloud or describe them as completed.

## Work to perform
1. Read README, D01/D02/D05/D06/D07/D08/D09/D12/D13/D16 and the `AGENTS.md` policies. Produce a concise file `docs/implementation/00-feasibility.md` mapping technical risks to test results.
2. On the host Mac, collect environment versions (macOS, CPU architecture, Xcode CLI, Node, pnpm, Rust, Cargo); never print secrets or personally identifying environment variables.
3. Create reproducible minimal monorepo scaffold with `apps/desktop` (Tauri 2 + React 19 + TypeScript), root scripts, dependency lockfile and minimal GitHub Actions lint/test jobs. Prefer the official create-tauri-app template and pin versions after compatibility checks.
4. Verify `pnpm tauri dev`, frontend build, `cargo test` and package/bundle build **actually** run on the Mac. Record exact commands and output summary.
5. Build a disposable SSH/SFTP test fixture (local VM/container/OpenSSH). Investigate Rust `ssh2`/libssh2 and at least one alternative, with host-key fingerprint inspection, auth, PTY and SFTP feasibility. Do not connect to real/production servers.
6. Demonstrate a macOS Keychain proof through a small Rust adapter or test harness that stores/retrieves/deletes a unique canary; verify canary is not in SQLite or log. Preserve OS access prompts; never bypass them.
7. Document requirements and blockers for macOS Developer ID signing/notarization. If credentials are unavailable, do NOT falsely report notarization success.
8. Record ADRs for chosen Rust SSH implementation, secret store API, dependency version pins and release target. Scope all nontrivial risks for later work.

## Acceptance
- A working Tauri React app window on macOS, with reproducible build/install commands.
- Offline-safe fixture for later SSH/SFTP integration tests.
- Feasibility evidence of Keychain, SSH host identity, build compatibility and packaging prerequisites.
- Unit/integration tests for any introduced adapter.
- No broad Tauri shell/file permissions; no secrets in git/log/export; no disabled SSH host verification.
- Return `Summary`, `Files changed`, `Commands`, `Results`, `Screenshots`, `Blockers`, `ADR decisions`, `Next proposed issue`.

## Explicit out of scope
RDP, SFTP product UI, embedded terminal, cloud sync, automatic remote commands, AI features, full application implementation.
