# Native macOS shell and workspace inventory — US-024 / US-001 / US-002

## Scope

The SwiftUI app provides a unified native macOS sidebar (Workspace with All Hosts and Transfers, Workspaces with nested Groups, and Security destinations), a window with a 1100×700 default size, the system sidebar menu command, a `Navigate` menu with `⌘1`–`⌘4`, and explicit states for features not implemented in this milestone.

Its Native Inventory view provides a searchable, selectable host table with native toolbar search, scope/filter titles and subtitles, and a right-hand host detail inspector exposing explicit connection actions (Connect SSH, Open in Windows App), host metadata, and management controls (Edit, Move, Delete). Host selection reconciles deterministically across search, scope, and deletion events. It follows the macOS appearance selected in System Settings and uses native controls for VoiceOver. Settings are exposed through the standard macOS Settings scene (`⌘,`).

`AppCore` owns host and workspace validation, SQLite persistence, and destination metadata. The SwiftUI target owns the window, navigation, menu, and inventory forms. Host deletion is confirmed and preserves saved credentials. Schema protection applies to persisted session/transfer rows; new native sessions are not registered in SQLite.

Requirements: **US-024**, **US-001**, **US-002**, **US-006**, **FR-001**, **FR-002**, **FR-006**, and **FR-015**. Scope: `apps/macos/**`.

## Build and run

From `apps/macos`:

```sh
swift build
swift test
./build-native.sh
```

The package targets macOS 14 or later and has no third-party dependencies.

## Native SSH, Safe Host Trust, and External RDP

Coverage: **US-006**, **US-008**, **US-009**, **US-010**, **US-017**, **FR-005**, **FR-006**, **FR-007**, **FR-008**, **FR-016**, **FR-026**, **FR-028**, **SEC-T03**, **TC-004**, and **TC-005**.

The SSH action opens an interactive sheet. Username defaults to the macOS user and port to 22; both are editable before explicit connection. Authentication requires `SSH_AUTH_SOCK` with a loaded key and an approved known_hosts entry.

Host-trust workflow:
- **Strict Checking**: Host key verification is strictly enforced. Unknown or mismatched host keys reject SSH connection before any authentication request or secret transmission.
- **Out-of-band Inspection (TC-004)**: Unknown endpoints display the algorithm, bit length, SHA256 fingerprint, and visual randomart for manual out-of-band verification.
- **Explicit Trust Decision**: Clicking "Trust & Connect" safely persists the exact endpoint/key into `known_hosts` (ensuring 0600 file permissions and 0700 parent directory) and proceeds with connection. Rejection or cancellation aborts without authenticating.
- **Hard Block on Mismatch (TC-005)**: If an endpoint presents a key differing from existing `known_hosts` entries, connection is strictly blocked. No automatic override or replacement is permitted.

The terminal supports plain-text PTY input/output, bounded Unicode output, manual reconnect, and cleanup on close or quit. ANSI/full-screen applications such as `vim` and `top`, tabs, password UI, and SFTP are not implemented.

External RDP hands off to Windows App without credentials and offers a copy-endpoint fallback. Launch does not mean connected; actual Windows App launch and connection remain unverified.

## SSH connection diagnostics

Coverage: **US-019**, **FR-018**, and **TC-021**. Choose **Diagnose Connection** in the SSH setup sheet to see DNS, TCP, and SSH key-exchange timings and the failure layer. The report stays in the sheet; the probe does not read credentials, authenticate, verify or change host trust, or write endpoint details to disk. **Connect SSH** still runs the normal strict host-key verification flow.

The TCP probe has a five-second total timeout. The SSH key scan has a five-second OpenSSH timeout and opens its own TCP connection, so its timing includes process and connection setup. DNS resolution runs off the UI thread but uses blocking `getaddrinfo`, which macOS does not let this probe cancel.

Run the disposable loopback SSH and host-trust fixture without `sudo`:

```sh
./run-ssh-fixture.sh
```
