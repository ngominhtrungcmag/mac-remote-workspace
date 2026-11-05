# Native macOS shell and workspace inventory — US-024 / US-001 / US-002

## Scope

The SwiftUI app provides a unified native macOS sidebar (Workspace with All Hosts and Transfers, Workspaces with nested Groups, and Security destinations), a window with a 1100×700 default size, the system sidebar menu command, a `Navigate` menu with `⌘1`–`⌘4`, and explicit states for features not implemented in this milestone.

Its Native Inventory view provides a searchable, selectable host table with native toolbar search, scope/filter titles and subtitles, and a right-hand host detail inspector exposing explicit connection actions (Connect SSH, Open in Windows App), host metadata, and management controls (Edit, Move, Delete). Host selection reconciles deterministically across search, scope, and deletion events. It follows the macOS appearance selected in System Settings and uses native controls for VoiceOver. Settings are exposed through the standard macOS Settings scene (`⌘,`).

`AppCore` owns host and workspace validation, SQLite persistence, and destination metadata. The SwiftUI target owns the window, navigation, menu, and inventory forms. Host deletion is confirmed and preserves saved credentials. Schema protection applies to persisted session/transfer rows; new native sessions are not registered in SQLite.

Requirements: **US-024**, **US-001**, **US-002**, **US-006**, **US-018**, **FR-001**, **FR-002**, **FR-006**, **FR-015**, and **FR-017**. Scope: `apps/macos/**`.

## Build and run

From `apps/macos`:

```sh
swift build
swift test
./build-native.sh
./bundle-app.sh           # Builds release .app bundle to .build/NativeApp/
./bundle-app.sh --install # Builds and installs/replaces /Applications/Mac Remote Workspace.app
```

The package targets macOS 14 or later and has no third-party dependencies.

## Native SSH, Safe Host Trust, and External RDP

Coverage: **US-006**, **US-008**, **US-009**, **US-010**, **US-017**, **FR-005**, **FR-006**, **FR-007**, **FR-008**, **FR-016**, **FR-026**, **FR-028**, **SEC-T03**, **TC-004**, and **TC-005**.

The SSH action opens a session window and starts its first tab using the host’s saved SSH agent or explicit Keychain credential configuration. Password-only hosts still request a password; restored additional tabs remain disconnected. Connection settings remain editable, and unknown host keys still require explicit approval before authentication. The inspector uses equal secondary styling for its connection actions. RDP starts using the mode selected in Settings and the saved host profile; missing embedded credentials or an unavailable external client leave the configuration and error guidance visible.

Host-trust workflow:
- **Strict Checking**: Host key verification is strictly enforced. Unknown or mismatched host keys reject authentication to that endpoint. For a downstream ProxyJump target, only an already verified jump host may authenticate while the target key is inspected; target credentials remain withheld until target trust is recorded.
- **Out-of-band Inspection (TC-004)**: Unknown endpoints display the algorithm, bit length, SHA256 fingerprint, and visual randomart for manual out-of-band verification.
- **Explicit Trust Decision**: Clicking "Trust & Connect" safely persists the exact endpoint/key into `known_hosts` (ensuring 0600 file permissions and 0700 parent directory) and proceeds with connection. Rejection or cancellation aborts without authenticating.
- **Hard Block on Mismatch (TC-005)**: If an endpoint presents a key differing from existing `known_hosts` entries, connection is strictly blocked. No automatic override or replacement is permitted.

The terminal is a SwiftTerm-based VT100/xterm-256color emulator (ANSI colors, full-screen apps such as `vim` and `top`, resize, scrollback) with bounded buffering, manual reconnect, and cleanup on close or quit. The sheet supports up to 8 independent session tabs per host, each with its own host-trust flow and PTY; closing a tab or the sheet disconnects it. Remote OSC 52 clipboard writes and OSC 8 link opens are ignored. Limitations: no terminal-title or cwd integration, no per-tab credentials sharing, and tabs are not restored across launches.

## SFTP File Browser and Safe Transfers (N3)

Coverage: **US-011**, **US-012**, **US-013**, **FR-009**, **FR-010**, **FR-011**, **TC-008**, **TC-009**, and **TC-010**.

The host detail inspector provides a "Browse Files (SFTP)" button launching a native SFTP file browser sheet:
- **Strict Host Verification & Authentication**: Uses `NativeSFTPClient` backed by `/usr/bin/sftp` in batch mode (`-b -`), strictly honoring the owner's `known_hosts` and supporting ssh-agent or Keychain askpass authentication.
- **Directory Browsing (FR-009 / US-011)**: Structured listing of files and directories with icons, permissions, byte sizes, modification dates, symlink resolution, and breadcrumb path navigation.
- **Safe Staged Transfers (FR-010 / TC-010)**: Uploads stream to a unique staging file (`.mrw-part-[uuid]`) on the remote server and atomically rename to the destination only on success. Interrupted or cancelled transfers automatically clean up the staging file without modifying or corrupting the destination. Downloads follow an identical staging pattern locally.
- **Collision Prevention (FR-010 / TC-010)**: Overwrites are blocked unless explicitly confirmed; silent overwrites are strictly rejected.
- **Transfer Queue (FR-010 / US-012)**: Background transfer queue (`SFTPTransferQueue`) with bounded concurrency (2 active operations), real-time byte progress, and per-transfer cancellation. All active and finished transfers are observable under the **Workspace → Transfers** destination.
- **Safe Deletion & Directory Operations (FR-011 / US-013)**: Creating folders, deleting files, and removing directories require explicit confirmation clearly displaying the exact target path.
- Verified in `./run-ssh-fixture.sh` through live round-trip directory creation, upload, listing validation, download byte comparison, and remote cleanup against disposable `sshd` with `sftp-server`.

## Keychain credentials and SSH authentication (N1)

Coverage: **US-005**, **US-008**, **FR-004**, **FR-005**, **FR-025**, **SEC-T03/T07**, **TC-003**, **TC-006**, and **TC-023**.

macOS Keychain generic passwords hold SSH passwords and key passphrases. SQLite stores only an opaque `service/account` reference; a secret canary never reaches the database file, logs, argv, or environment. The **Security → Credentials** destination creates, renames, and removes credential references through explicit user actions, with visible Keychain unavailable/locked/denied errors and no plaintext fallback.

The SSH sheet lets the user pick "Keychain credential" plus an optional private key file for passphrase authentication. Reads of the credential happen only after the host trust decision completes; rejection, cancellation, and mismatch all abort before any Keychain lookup or authentication. Delivery uses the fixed system executable `/usr/bin/security` through a short-lived 0600-in-0700 askpass helper generated per session; secret values travel through Keychain and a local pipe to ssh only. Password prompting is capped by `NumberOfPasswordPrompts=1`, and BatchMode stays on for agent/identity sessions.

Deleting a credential that is still referenced by a saved connection profile is blocked with an explicit explanation (shared reference cleanup, FR-025/TC-023). Host deletion keeps saved Keychain credentials.

`./run-ssh-fixture.sh` additionally verifies against the disposable loopback server: a passphrase-protected key stored in a fixture Keychain item authenticates successfully out-of-band via the askpass helper, and an unregistered credential fails through distinct authentication failure without a successful login.

External RDP hands off to Windows App without credentials and offers a copy-endpoint fallback. Launch does not mean connected; actual Windows App launch and connection remain unverified.

## Native RDP desktop window (P2)

Native RDP opens in a separate resizable macOS window with a toolbar for certificate trust, reconnect, disconnect, Ctrl+Alt+Delete, and native full screen. The Metal viewer receives helper frames, aspect-fits the remote image, and maps pointer positions to remote pixels; window resizing sends a debounced display-resolution update. It reports connection and first-frame states separately, and clears the displayed frame and callbacks when the session closes. Basic keyboard, pointer-button, and wheel input is forwarded only while connected.

Coverage: **US-021**, **FR-021**, **R-06**, and **SP-04**. A fake helper exercises frame delivery into Metal texture upload, while geometry, pointer mapping, input flags, and malformed frame bounds have unit coverage. Native RDP remains P2: no disposable Windows/NLA fixture or live keyboard, resize, or full-screen session was available during this validation; the UI has not been manually compared with Windows App.

## Managed local SSH tunnels (P1)

Coverage: **US-018**, **FR-017**, **SEC-T10**, and **TC-015**.

The connected SSH sheet can start up to four local forwards. Each OpenSSH child process binds only `127.0.0.1`, reuses the owner session's strict `known_hosts` and authentication configuration, disables agent/X11 forwarding, and uses `ExitOnForwardFailure=yes`. Tunnel processes are stopped when the user stops a tunnel, the owning SSH session disconnects, or the sheet closes. The user supplies an explicit local port and remote target host/port; port `0`, wildcard binds, dynamic forwarding, and remote forwarding are unsupported.

`./run-ssh-fixture.sh` starts a disposable loopback echo service and verifies TCP echo through a tunnel, occupied-port failure, explicit stop, owner-session teardown, and host-key mismatch rejection before tunnel authentication.

Run the disposable loopback SSH and host-trust fixture without `sudo`:

```sh
./run-ssh-fixture.sh
```

### SSH ProxyJump — US-027 / FR-022 / SEC-T03

The native SSH sheet accepts one optional jump host. Its host key is independently checked first; if it is unknown, the user must approve its fingerprint before the app authenticates to that jump. The target key is then scanned through a short-lived `127.0.0.1` forward established over that trusted jump, and the challenge is stored against the target host and port. The target SSH credentials are sent only after the target key is trusted. The final PTY session uses OpenSSH `ProxyJump` with strict checking enabled for both hops.

The disposable two-server fixture verifies successful terminal access and checks that a changed jump or target key is rejected before authentication to that endpoint:

```sh
./run-proxyjump-fixture.sh
```

This slice supports one hop and the active SSH agent; jump settings are session-only and are not saved to the host inventory. The local forwarding listener is restricted to loopback and removed immediately after the target key probe.

## Safe Metadata Export & Import (N4)

Coverage: **US-003**, **US-004**, **US-007**, **US-015**, **FR-003**, **FR-013**, **FR-014**, **FR-015**, **FR-026**, **TC-001**, **TC-002**, **TC-012**, **TC-013**, and **TC-018**.

- **Versioned Metadata Schema (FR-014 / US-004)**: Supports both JSON (`schema_version: 1`) and RFC 4180 CSV exports of Workspaces, Groups, and Hosts.
- **Strict Secret Exclusion (TC-012 / SEC-T03 / BR-08)**: All passwords, private key bytes, Keychain item identifiers, tokens, and SSH trust decisions are strictly excluded from exported documents. `known_hosts` trust decisions are never imported or overwritten; hosts must be verified at the local endpoint.
- **Dry-Run Import Preview (FR-014 / TC-012)**: Before mutating the database, imports run a non-destructive dry-run analysis that checks syntax, detects duplicate hosts (by address or display name in the target workspace), and surfaces validation errors.
- **Conflict Resolution Policies**: User selects between `Skip existing` (preserves original), `Update existing` (updates address/environment), and `Import as copy` (renames with `(Imported)` suffix).
- **Atomic Database Transactions (NFR-010 / TC-017)**: Bulk imports run within an immediate SQLite transaction with automatic rollback on any failure.
- **Redacted Logging & Diagnostics Export (US-007 / FR-013 / FR-026 / TC-018)**:
  - `RedactedLogger` automatically sanitizes PEM private keys, passwords, passphrases, tokens, and basic auth credentials before writing to memory or disk.
  - Audit events are recorded in SQLite (`audit_events` table) with action, entity type, outcome (`success`, `failure`, `denied`), and error code.
  - "Help → Export Diagnostics Report..." exports a sanitized markdown bundle with macOS version, system architecture, database health counts, and redacted recent logs without secrets.
- **Accessibility & VoiceOver (US-015 / FR-015 / TC-013)**:
  - Keyboard shortcuts (`⌘1`–`⌘4`, `⌘K`, `⌘,`, `⌘N`, `⌘E`, `⌘T`) validated for uniqueness and conflict avoidance.
  - Meaningful VoiceOver labels and empty-state descriptions for all primary navigation destinations.

### RDP keyboard shortcuts (US-021, FR-021, TC-013)

While the embedded RDP canvas has keyboard focus, Command+C/X/V/A/Z/F/W
send Ctrl+C/X/V/A/Z/F/W to Windows (copy, cut, paste, select all, undo,
find, close), matching Windows App for macOS. Shift is preserved, including
Command+Shift+Z for redo. These shortcuts take precedence over local menus
only while the canvas is focused. Other Command combinations use the Windows
key; Command alone opens Start on release. Right Option remains AltGr.
Held remote keys are released on focus loss. Clipboard sharing still follows
the existing session clipboard policy.

Reference: https://learn.microsoft.com/en-us/windows-app/input-keyboard-mouse-touch-pen
Keyboard mapping has automated coverage in `RdpKeyboardInputTests`; actual
Windows-host behavior and non-US keyboard layouts require manual verification.

### RDP file copy/paste (US-021, FR-021, TC-013; SEC-T04/SEC-T05 safety patterns)

Embedded sessions support `FileGroupDescriptorW` and streamed `cliprdr` file
contents in both directions, including directories and Unicode names:

- Mac → Windows: copy files in Finder with Command+C, focus the RDP canvas,
  then paste in Windows Explorer with Ctrl+V or Command+V.
- Windows → Mac: copy files in Windows Explorer, wait for “Files ready”,
  then paste into the destination in Finder with Command+V. The download may
  finish after switching to Finder. Files must be pasted before disconnecting.
- The session displays progress/errors and offers **Cancel Transfer**. Recopy
  the selection after cancellation; reconnect after a clipboard-format timeout.

Only the focused RDP canvas starts new clipboard exchanges. Files from Windows
are downloaded on copy into a private per-session temporary directory, then
published as file URLs only after the whole selection completes. Finder handles
conflicts at the final paste destination. The transfer always copies: it never
moves/deletes source files, opens them, or executes their contents. Drive and
folder redirection remain disabled.

Limits: 256 entries (including directories), 1 GiB total per selection, 64 KiB
stream chunks, 30-second response timeout. Symbolic links, special files, unsafe
or colliding names, and remote files without declared sizes are rejected. File
contents/names and directory structure are copied; permissions, extended
attributes and resource forks are not preserved. Staging is removed on clipboard
replacement, cancellation, disconnect or helper failure. Forced termination of
the entire app may leave private staging files in the macOS temporary directory.

Automated evidence: isolated pasteboards and simulated channel callbacks cover
format negotiation, file streaming, stale responses, clipboard replacement,
focus gating, unsafe names, limits, partial-file isolation, errors, timeout and
cancellation. A disposable helper process covers progress IPC and staging cleanup
when killed. Tests never use production servers. Actual Windows interoperability,
server clipboard policy, Finder collision dialogs and large-file throughput still
require a disposable Windows host; these have not been validated.

Protocol reference: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpeclip/

#### Native clipboard channel lifecycle

`FreeRdpClient` installs `drdynvc` and `cliprdr` through FreeRDP's `LoadChannels`
callback. Loading them in `PreConnect` loses them when FreeRDP 3.10 replaces its
channel manager before connecting. Built-in addin registration also lets drdynvc
resolve the bundled display channel. Channel handlers run on the RDP thread so
clipboard callbacks do not race clipboard polling. A missing/broken clipboard
addin fails connection instead of silently omitting clipboard support.
`RdpChannelLifecycleTests` exercises the real FreeRDP connect/reset/loader flow
against a reserved non-listening loopback socket (no trust or authentication).
After replacing the installed app, close/reopen it and reconnect existing RDP
sessions: an already-running helper retains the previous code.


## Native Liquid Glass interface

Coverage: **US-015 / US-024, FR-015, TC-013**. The inventory offers a persistent
Grid/List choice, accessible host cards, shared connection/management menus,
and the system inspector. Cards show saved metadata rather than remote screen
previews. Host selection remains scoped to the visible search/filter results.

On macOS 26 and later, primary and secondary action buttons use native Liquid
Glass styles; floating RDP controls and SFTP navigation use a regular glass
surface. Tables, credential forms, terminal output and remote pixels retain
readable content surfaces. Reduce Transparency and Increase Contrast select
standard bordered buttons and an opaque custom control surface. Native controls
handle system motion preferences; no custom motion is introduced. macOS 14/15
retain the existing system control fallback and the deployment target is unchanged.

Use `./build-native.sh` for the modern interface: it records the selected SDK in
the executable's platform version. Plain `swift build` alone can link a legacy
SDK version and show compatibility styling. The UI tests cover narrow host-card
layout, long names and light/dark appearance. Complete VoiceOver navigation,
accessibility system settings, and every OS version still require manual QA.

## Localization (T1)

UI keys live in `Sources/MacRemoteWorkspace/Resources/en.lproj/Localizable.strings` and
`Sources/MacRemoteWorkspace/Resources/vi.lproj/Localizable.strings`; English is
the source and missing or unsupported translations fall back to English.
General Settings lets users choose System default, Tiếng Việt, or English. The
choice is stored as `appLanguage` in this app's `UserDefaults`; changes apply
live to SwiftUI and AppCore localization without changing macOS language
preferences or interrupting sessions. `AppLocalization.string(_:locale:)` uses
that choice by default and accepts an explicit `Locale` for previews and tests.
SwiftPM processes these `.strings` resources into
`MacRemoteWorkspace_MacRemoteWorkspace.bundle`; `bundle-app.sh` copies that
bundle into `Contents/Resources` alongside the existing AppCore bundle.
