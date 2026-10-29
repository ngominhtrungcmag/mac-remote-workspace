# Native macOS shell and workspace inventory — US-024 / US-001 / US-002

## Scope

The SwiftUI app provides a unified native macOS sidebar (Workspace with All Hosts and Transfers, Workspaces with nested Groups, and Security destinations), a window with a 1100×700 default size, the system sidebar menu command, a `Navigate` menu with `⌘1`–`⌘4`, and explicit states for features not implemented in this milestone.

Its Native Inventory view provides a searchable, selectable host table with native toolbar search, scope/filter titles and subtitles, and a right-hand host detail inspector exposing explicit connection actions (Connect SSH, Open in Windows App), host metadata, and management controls (Edit, Move, Delete). Host selection reconciles deterministically across search, scope, and deletion events. It follows the macOS appearance selected in System Settings and uses native controls for VoiceOver. Settings are exposed through the standard macOS Settings scene (`⌘,`).

`AppCore` owns host and workspace validation, SQLite persistence, and destination metadata. The SwiftUI target owns the window, navigation, menu, and inventory forms. Host deletion is confirmed and preserves saved credentials. Schema protection applies to persisted session/transfer rows; new native sessions are not registered in SQLite.

Requirements: **US-024**, **US-001**, **US-002**, **FR-001**, **FR-002**, and **FR-015**. Scope: `apps/macos/**`.

## Build and run

From `apps/macos`:

```sh
swift build
swift test
./build-native.sh
```

The package targets macOS 14 or later and has no third-party dependencies.

## Native SSH and external RDP (partial)

Partial coverage: **US-008**, **US-009**, **US-010**, **US-017**, **FR-005**, **FR-006**, **FR-007**, **FR-008**, **FR-016**, **FR-026**, and **FR-028**.

The SSH action opens an idle sheet. Username defaults to the macOS user and port to 22; both are editable before explicit connection. Authentication requires `SSH_AUTH_SOCK` with a loaded key and a preverified entry in `~/.ssh/known_hosts`. Strict checking blocks unknown or mismatched host keys before authentication. A running process does not prove an authenticated session.

The terminal supports plain-text PTY input/output, bounded Unicode output, manual reconnect, and cleanup on close or quit. ANSI/full-screen applications such as `vim` and `top`, tabs, password UI, host-trust review UI, and SFTP are not implemented.

External RDP hands off to Windows App without credentials and offers a copy-endpoint fallback. Launch does not mean connected; actual Windows App launch and connection remain unverified.

Run the disposable loopback SSH fixture without `sudo`:

```sh
./run-ssh-fixture.sh
```
