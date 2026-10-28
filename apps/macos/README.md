# Native macOS shell and workspace inventory — US-024 / US-001 / US-002

## Scope

The SwiftUI app provides native sidebar navigation, a window with a 1100×700 default size, the system sidebar menu command, a `Navigate` menu with `⌘1`–`⌘4`, and explicit states for features not implemented in this milestone. Its Native Inventory view manages Workspaces, Host Groups, and Hosts in SQLite. It follows the macOS appearance selected in System Settings and uses native controls for VoiceOver. Settings are exposed through the standard macOS Settings scene (`⌘,`).

`AppCore` owns host and workspace validation, SQLite persistence, and destination metadata. The SwiftUI target owns the window, navigation, menu, and inventory forms. Host deletion is confirmed, preserves saved credentials, and remains blocked by the schema while a session or transfer is active.

Requirements: **US-024**, **US-001**, **US-002**, **FR-001**, **FR-002**, and **FR-015**. Scope: `apps/macos/**`.

## Build and run

From `apps/macos`:

```sh
swift build
swift test
./build-native.sh
```

The package targets macOS 14 or later and has no third-party dependencies.
