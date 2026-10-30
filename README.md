# Mac Remote Workspace

A macOS-first, local-first desktop SSH/SFTP manager. The active application is the native Swift package in `apps/macos/`.

## Start here

- [Project instructions](AGENTS.md)
- [Design document index](docs/README.md)
- [Implementation playbook](docs/implementation/IMPLEMENTATION_PLAYBOOK.md)
- [Active native implementation task](docs/implementation/TASK-01-NATIVE-CREDENTIALS.md)
- [Original design source files](docs/reference/)

## Active implementation target

The sole product implementation target is the native Swift app in [`apps/macos/`](apps/macos/README.md): SwiftUI/AppKit, Swift `AppCore`, SQLite, Apple Keychain, and macOS system services. The React/Tauri/Rust tree under `apps/desktop/` is a superseded prototype kept for historical evidence; do not use it for new product work. See [ADR-010](docs/13-adr-risks.md) and the [implementation playbook](docs/implementation/IMPLEMENTATION_PLAYBOOK.md).

The repository contains reconstructed baseline files `specs/schema.sql`, `specs/ipc.types.ts`, and `checklists/requirements-traceability.csv`; they are not recovered originals, and the TypeScript IPC contract is only for the superseded prototype. The referenced `checklists/release-gates.md` annex was not supplied. Mermaid diagrams remain embedded in the design sources.

## Build and test the native app

From `apps/macos/`:

```sh
swift build
swift test
./build-native.sh
```

Use `./run-ssh-fixture.sh` for local SSH trust/session work. Root pnpm, Cargo, and Tauri scripts belong to the superseded prototype, not the active app.
