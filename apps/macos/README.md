# Native macOS shell and host inventory — US-024 / US-001

## Scope

The SwiftUI app provides native sidebar navigation, a window with a 1100×700 default size, the system sidebar menu command, a `Navigate` menu with `⌘1`–`⌘5`, and explicit states for features not implemented in this milestone. Its Hosts view creates, edits, lists, and deletes host metadata in SQLite. It follows the macOS appearance selected in System Settings and uses native controls for VoiceOver.

`AppCore` owns host validation, SQLite persistence, and destination metadata. The SwiftUI target owns the window, navigation, menu, and host forms. A new database gets a `Local` workspace on first host creation; existing workspaces are retained and selectable. Host deletion is confirmed, preserves saved credentials, and remains blocked by the schema while a session or transfer is active. No sample hosts are inserted and this slice does not attempt network connections.

Requirements: **US-024**, **US-001**, **FR-001**, and **FR-002**. Scope: `apps/macos/**`. Out of scope: group/tag CRUD, search, connection profiles, Keychain, SSH/SFTP, terminal, transfers, signing, and notarization.

The app uses `~/Library/Application Support/org.macremoteworkspace.desktop/metadata.sqlite`, matching the existing Tauri app-data identifier and filename. It bundles the existing migrations 0001 and 0002 and migrates in place; an older database is backed up before migration. The database file is restricted to owner read/write (`0600`). Host address checks match the existing app's allowed-character and length rules; DNS/IP syntax is not resolved or fully parsed before the transport slice. The installed app-data location was not inspected during this task.

Disposable-home screenshot: [`evidence/host-inventory-empty.png`](evidence/host-inventory-empty.png).

## Build and run

From this directory:

```sh
swift build
swift test
swift run
```

The package targets macOS 13 or later and has no third-party dependencies.

## Verification

- `swift build` succeeds on the current arm64 Mac.
- `swift test` covers CRUD/reopen and stale updates, field validation, default/selected workspaces, migration parity, v1→v2 row preservation and backup, v2 in-place open, safe deletion, active-session/transfer protection, file permissions, and rejection of a future schema version. All database tests use temporary directories.
- `swift run` opened the native window with a temporary `CFFIXED_USER_HOME`; its database and backup were removed afterward, and no user database was opened.
- Menu shortcut mappings and repository behavior are covered by tests. The host form rendered, but GUI automation could not focus the window for keyboard input, so form submission, GUI key dispatch, and VoiceOver remain unverified.

## Limitations

- `swift run` launches the executable, but this package does not produce a distributable `.app` bundle. App bundling, signing, and notarization remain release work.
- Credentials, host-key review, and transfers still show explicit unavailable states.
- The native migrations are copied from the Tauri migration history and tested against disposable v1/v2 fixtures. Keep the copies in sync when adding future schema versions.
- VoiceOver behavior follows SwiftUI's semantic controls and heading traits; a manual VoiceOver pass remains outstanding.
- `⌘1`–`⌘5` select shell sections. Revisit these shortcuts if session tabs later use the same key equivalents.
