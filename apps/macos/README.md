# Native macOS shell — M0 / US-024

## Scope

This SwiftUI shell provides native sidebar navigation, a window with a 1100×700 default size, the system sidebar menu command, a `Navigate` menu with `⌘1`–`⌘5`, and explicit states for features not implemented in this milestone. It follows the macOS appearance selected in System Settings and uses native text and navigation controls for VoiceOver.

`AppCore` owns destination and empty-state metadata. The SwiftUI target owns the window, navigation, and menu. The shell has no sample hosts and does not attempt network connections.

Requirement: **US-024** (native shell); **FR-015** (keyboard and accessibility baseline). Scope: `apps/macos/**`. Out of scope: inventory persistence, Keychain, SSH/SFTP, terminal, transfers, signing, and notarization.

Runtime screenshot: [`evidence/shell-empty-state.png`](evidence/shell-empty-state.png).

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
- `swift test` passes all three AppCore tests.
- `swift run` opens the native window; see [`evidence/shell-empty-state.png`](evidence/shell-empty-state.png).
- The menu shortcut mappings are covered by unit tests, but GUI key dispatch and VoiceOver were not manually exercised in this run.

## Limitations

- `swift run` launches the executable, but this package does not produce a distributable `.app` bundle. App bundling, signing, and notarization remain release work.
- Host inventory, credentials, host-key review, and transfers show explicit unavailable states. They do not read or persist data.
- VoiceOver behavior follows SwiftUI's semantic controls and heading traits; a manual VoiceOver pass remains outstanding.
- `⌘1`–`⌘5` select shell sections. Revisit these shortcuts if session tabs later use the same key equivalents.
